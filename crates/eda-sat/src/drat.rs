//! Independent forward DRAT checker.
//!
//! Replays a proof over the input formula: every added clause must be a
//! *reverse unit propagation* (RUP) consequence of the current formula, or
//! — failing that — a *resolution asymmetric tautology* (RAT) on its first
//! literal (Järvisalo, Heule & Biere, IJCAR 2012). The proof is accepted
//! when the formula becomes inconsistent under unit propagation (normally
//! by adding the empty clause).
//!
//! The checker shares no code with the solver (separate propagation engine)
//! so that it can catch solver bugs; `drat-trim` is used in CI as a second,
//! external opinion. Like `drat-trim`, deletions of clauses that are
//! currently unit at the root are ignored (root units stay assigned).
//!
//! Complexity: one unit propagation per lemma, `O(F)` per RAT check.

use eda_core::hash::FxHashMap;

use crate::dimacs::Cnf;
use crate::proof::ProofStep;
use crate::types::{Lit, SatError};

/// Why a proof was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DratError {
    /// A lemma is neither RUP nor RAT.
    #[error("proof step {step}: lemma {clause:?} is neither RUP nor RAT")]
    NotImplied {
        /// 0-based step index.
        step: usize,
        /// The offending lemma.
        clause: Vec<Lit>,
    },
    /// A deletion names a clause not in the formula.
    #[error("proof step {step}: deleted clause {clause:?} is not in the formula")]
    UnknownDeletion {
        /// 0-based step index.
        step: usize,
        /// The clause.
        clause: Vec<Lit>,
    },
    /// The proof ended without deriving a contradiction.
    #[error("proof does not derive the empty clause")]
    NoRefutation,
}

struct Checker {
    clauses: Vec<Vec<Lit>>,
    alive: Vec<bool>,
    watches: Vec<Vec<u32>>,
    vals: Vec<i8>,
    trail: Vec<Lit>,
    qhead: usize,
    by_key: FxHashMap<Vec<Lit>, Vec<u32>>,
    inconsistent: bool,
}

fn key(c: &[Lit]) -> Vec<Lit> {
    let mut k = c.to_vec();
    k.sort_unstable();
    k.dedup();
    k
}

impl Checker {
    fn new(num_vars: usize) -> Self {
        Self {
            clauses: Vec::new(),
            alive: Vec::new(),
            watches: vec![Vec::new(); 2 * num_vars],
            vals: vec![0; 2 * num_vars],
            trail: Vec::new(),
            qhead: 0,
            by_key: FxHashMap::default(),
            inconsistent: false,
        }
    }

    fn grow(&mut self, c: &[Lit]) {
        if let Some(m) = c.iter().map(|l| l.var().index() + 1).max()
            && 2 * m > self.vals.len()
        {
            self.vals.resize(2 * m, 0);
            self.watches.resize(2 * m, Vec::new());
        }
    }

    #[inline]
    fn val(&self, l: Lit) -> i8 {
        self.vals[l.index()]
    }

    fn assign(&mut self, l: Lit) {
        self.vals[l.index()] = 1;
        self.vals[(!l).index()] = -1;
        self.trail.push(l);
    }

    fn backtrack(&mut self, len: usize) {
        for &l in &self.trail[len..] {
            self.vals[l.index()] = 0;
            self.vals[(!l).index()] = 0;
        }
        self.trail.truncate(len);
        self.qhead = self.qhead.min(len);
    }

    /// Unit propagation; `true` on conflict.
    fn propagate(&mut self) -> bool {
        while self.qhead < self.trail.len() {
            let p = self.trail[self.qhead];
            self.qhead += 1;
            let fl = !p;
            let mut ws = std::mem::take(&mut self.watches[p.index()]);
            let mut i = 0;
            let mut conflict = false;
            while i < ws.len() {
                let ci = ws[i] as usize;
                if !self.alive[ci] {
                    ws.swap_remove(i);
                    continue;
                }
                let c = &mut self.clauses[ci];
                if c[0] == fl {
                    c.swap(0, 1);
                }
                let first = c[0];
                if self.vals[first.index()] == 1 {
                    i += 1;
                    continue;
                }
                let mut moved = false;
                for k in 2..c.len() {
                    if self.vals[c[k].index()] != -1 {
                        c.swap(1, k);
                        let nw = (!c[1]).index();
                        self.watches[nw].push(ci as u32);
                        moved = true;
                        break;
                    }
                }
                if moved {
                    ws.swap_remove(i);
                    continue;
                }
                i += 1;
                if self.vals[first.index()] == -1 {
                    conflict = true;
                    break;
                }
                self.assign(first);
            }
            self.watches[p.index()].extend(ws);
            if conflict {
                return true;
            }
        }
        false
    }

    /// Adds a clause to the formula (no check).
    fn add(&mut self, lits: &[Lit]) {
        if self.inconsistent {
            return;
        }
        self.grow(lits);
        let mut c = key(lits);
        if c.windows(2).any(|w| w[0].var() == w[1].var()) {
            // Tautology: record for deletion bookkeeping only.
            let id = self.clauses.len() as u32;
            self.by_key.entry(c.clone()).or_default().push(id);
            self.clauses.push(c);
            self.alive.push(false);
            return;
        }
        // Non-false literals first (true before unassigned).
        c.sort_by_key(|&l| match self.val(l) {
            1 => 0,
            0 => 1,
            _ => 2,
        });
        let id = self.clauses.len() as u32;
        self.by_key.entry(key(&c)).or_default().push(id);
        let n_free = c.iter().filter(|&&l| self.val(l) != -1).count();
        let satisfied = c.first().is_some_and(|&l| self.val(l) == 1);
        if c.len() >= 2 {
            self.watches[(!c[0]).index()].push(id);
            self.watches[(!c[1]).index()].push(id);
        }
        let unit = (n_free == 1 && !satisfied).then(|| c[0]);
        self.clauses.push(c);
        self.alive.push(true);
        if n_free == 0 {
            self.inconsistent = true;
        } else if let Some(u) = unit {
            self.assign(u);
            if self.propagate() {
                self.inconsistent = true;
            }
        }
    }

    fn delete(&mut self, lits: &[Lit]) -> bool {
        let k = key(lits);
        let Some(ids) = self.by_key.get_mut(&k) else {
            return false;
        };
        let Some(id) = ids.pop() else {
            return false;
        };
        if ids.is_empty() {
            self.by_key.remove(&k);
        }
        let c = &self.clauses[id as usize];
        // Ignore deletions of clauses that are unit (reason-like) at root.
        let free: Vec<Lit> = c.iter().copied().filter(|&l| self.val(l) != -1).collect();
        if free.len() == 1 && self.val(free[0]) == 1 {
            return true;
        }
        self.alive[id as usize] = false;
        true
    }

    /// RUP check of `c` under the current root assignment.
    fn rup(&mut self, c: &[Lit]) -> bool {
        if self.inconsistent {
            return true;
        }
        let root = self.trail.len();
        let mut ok = false;
        for &l in c {
            match self.val(l) {
                1 => {
                    ok = true;
                    break;
                }
                -1 => {}
                _ => self.assign(!l),
            }
        }
        if !ok {
            ok = self.propagate();
        }
        self.backtrack(root);
        ok
    }

    /// RAT check on the first literal of `c`.
    fn rat(&mut self, c: &[Lit]) -> bool {
        let Some(&p) = c.first() else {
            return false;
        };
        let np = !p;
        let candidates: Vec<usize> = (0..self.clauses.len())
            .filter(|&i| self.alive[i] && self.clauses[i].contains(&np))
            .collect();
        for i in candidates {
            let mut r: Vec<Lit> = c.to_vec();
            r.extend(self.clauses[i].iter().copied().filter(|&l| l != np));
            let k = key(&r);
            if k.windows(2).any(|w| w[0].var() == w[1].var()) {
                continue; // tautological resolvent
            }
            if !self.rup(&k) {
                return false;
            }
        }
        true
    }
}

/// Checks a DRAT refutation of `cnf`.
///
/// # Errors
/// [`DratError`] describing the first invalid step, or
/// [`DratError::NoRefutation`] if no contradiction is derived.
pub fn check_drat(cnf: &Cnf, steps: &[ProofStep]) -> Result<(), DratError> {
    let mut ch = Checker::new(cnf.num_vars);
    for c in &cnf.clauses {
        ch.add(c);
    }
    if !ch.inconsistent && ch.propagate() {
        ch.inconsistent = true;
    }
    for (step, s) in steps.iter().enumerate() {
        if ch.inconsistent {
            return Ok(());
        }
        match s {
            ProofStep::Add(c) => {
                ch.grow(c);
                if !ch.rup(c) && !ch.rat(c) {
                    return Err(DratError::NotImplied {
                        step,
                        clause: c.clone(),
                    });
                }
                ch.add(c);
            }
            ProofStep::Delete(c) => {
                if !ch.delete(c) {
                    return Err(DratError::UnknownDeletion {
                        step,
                        clause: c.clone(),
                    });
                }
            }
        }
    }
    if ch.inconsistent {
        Ok(())
    } else {
        Err(DratError::NoRefutation)
    }
}

/// Parses a DRAT proof in text or binary format (auto-detected as in
/// `drat-trim`: binary if any of the first bytes is outside the text
/// alphabet).
///
/// # Errors
/// [`SatError::Parse`] on malformed input.
pub fn parse_drat(bytes: &[u8]) -> Result<Vec<ProofStep>, SatError> {
    let binary = bytes.iter().take(16).any(|&b| {
        !(b.is_ascii_digit()
            || b == b'-'
            || b == b'd'
            || b == b' '
            || b == b'\n'
            || b == b'\r'
            || b == b'\t'
            || b == b'c')
    });
    let mut steps = Vec::new();
    if binary {
        let mut i = 0;
        while i < bytes.len() {
            let del = match bytes[i] {
                b'a' => false,
                b'd' => true,
                b => {
                    return Err(SatError::Parse {
                        line: i,
                        message: format!("bad binary DRAT tag {b:#x}"),
                    });
                }
            };
            i += 1;
            let mut c = Vec::new();
            loop {
                let mut x: u64 = 0;
                let mut shift = 0;
                loop {
                    let Some(&b) = bytes.get(i) else {
                        return Err(SatError::Parse {
                            line: i,
                            message: "truncated binary DRAT".into(),
                        });
                    };
                    i += 1;
                    if shift > 56 {
                        return Err(SatError::Parse {
                            line: i,
                            message: "varint overflow".into(),
                        });
                    }
                    x |= u64::from(b & 0x7f) << shift;
                    shift += 7;
                    if b & 0x80 == 0 {
                        break;
                    }
                }
                if x == 0 {
                    break;
                }
                let v = i64::try_from(x >> 1).map_err(|_| SatError::Parse {
                    line: i,
                    message: "literal overflow".into(),
                })?;
                let d = if x & 1 == 1 { -v } else { v };
                c.push(Lit::from_dimacs(d).ok_or_else(|| SatError::Parse {
                    line: i,
                    message: "literal out of range".into(),
                })?);
            }
            steps.push(if del {
                ProofStep::Delete(c)
            } else {
                ProofStep::Add(c)
            });
        }
    } else {
        let text = std::str::from_utf8(bytes).map_err(|e| SatError::Parse {
            line: 0,
            message: e.to_string(),
        })?;
        let mut cur = Vec::new();
        let mut del = false;
        for (ln, line) in text.lines().enumerate() {
            let t = line.trim();
            if t.starts_with('c') || t.is_empty() {
                continue;
            }
            for tok in t.split_whitespace() {
                if tok == "d" {
                    del = true;
                    continue;
                }
                let d: i64 = tok.parse().map_err(|_| SatError::Parse {
                    line: ln + 1,
                    message: format!("bad token `{tok}`"),
                })?;
                if d == 0 {
                    let c = std::mem::take(&mut cur);
                    steps.push(if del {
                        ProofStep::Delete(c)
                    } else {
                        ProofStep::Add(c)
                    });
                    del = false;
                } else {
                    cur.push(Lit::from_dimacs(d).ok_or_else(|| SatError::Parse {
                        line: ln + 1,
                        message: "literal out of range".into(),
                    })?);
                }
            }
        }
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dimacs::parse_dimacs;

    fn l(d: i64) -> Lit {
        Lit::from_dimacs(d).unwrap()
    }

    #[test]
    fn accepts_rup_and_rat_rejects_bogus() {
        // (1∨2)(¬1∨2)(1∨¬2)(¬1∨¬2) is UNSAT.
        let cnf = parse_dimacs("p cnf 2 4\n1 2 0\n-1 2 0\n1 -2 0\n-1 -2 0\n", true).unwrap();
        let proof = vec![ProofStep::Add(vec![l(2)]), ProofStep::Add(vec![])];
        assert_eq!(check_drat(&cnf, &proof), Ok(()));
        // (1∨2)(¬1∨2)(1∨¬2) only has the model {1, 2}: ¬2 is neither RUP nor
        // RAT (its resolvent with ¬1∨2 is ¬1, which is not RUP).
        let sat3 = parse_dimacs("p cnf 2 3\n1 2 0\n-1 2 0\n1 -2 0\n", true).unwrap();
        let bogus = vec![ProofStep::Add(vec![l(-2)])];
        assert!(matches!(
            check_drat(&sat3, &bogus),
            Err(DratError::NotImplied { step: 0, .. })
        ));
        let fine = vec![ProofStep::Add(vec![l(1)]), ProofStep::Add(vec![l(2)])];
        assert_eq!(check_drat(&sat3, &fine), Err(DratError::NoRefutation));
        assert_eq!(check_drat(&cnf, &[]), Err(DratError::NoRefutation));

        // RAT: a fresh variable definition x3 ↔ x1 is RAT on x3.
        let sat = parse_dimacs("p cnf 3 1\n1 2 0\n", true).unwrap();
        let def = vec![
            ProofStep::Add(vec![l(3), l(-1)]),
            ProofStep::Add(vec![l(-3), l(1)]),
        ];
        assert_eq!(check_drat(&sat, &def), Err(DratError::NoRefutation));
        let del = vec![ProofStep::Delete(vec![l(2), l(1)])];
        assert_eq!(check_drat(&sat, &del), Err(DratError::NoRefutation));
        let bad_del = vec![ProofStep::Delete(vec![l(2)])];
        assert!(matches!(
            check_drat(&sat, &bad_del),
            Err(DratError::UnknownDeletion { .. })
        ));
    }

    #[test]
    fn parses_text_and_binary() {
        let t = parse_drat(b"1 -2 0\nd 1 -2 0\n0\n").unwrap();
        assert_eq!(
            t,
            vec![
                ProofStep::Add(vec![l(1), l(-2)]),
                ProofStep::Delete(vec![l(1), l(-2)]),
                ProofStep::Add(vec![])
            ]
        );
        let b = parse_drat(&[b'a', 2, 0xc9, 0x01, 0, b'd', 2, 0]).unwrap();
        assert_eq!(
            b,
            vec![
                ProofStep::Add(vec![l(1), l(-100)]),
                ProofStep::Delete(vec![l(1)])
            ]
        );
        assert!(parse_drat(&[b'a', 2]).is_err());
        assert!(parse_drat(&[b'x', 0]).is_err());
    }
}
