//! DIMACS CNF reader and writer.

use std::fmt::Write as _;

use crate::types::{Lit, MAX_VARS, SatError};

/// A CNF formula.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cnf {
    /// Number of variables (at least the largest variable used).
    pub num_vars: usize,
    /// Clauses.
    pub clauses: Vec<Vec<Lit>>,
}

impl Cnf {
    /// Adds a clause, growing `num_vars` as needed.
    pub fn add_clause(&mut self, lits: &[Lit]) {
        for l in lits {
            self.num_vars = self.num_vars.max(l.var().index() + 1);
        }
        self.clauses.push(lits.to_vec());
    }

    /// Evaluates under a total assignment (`model[v]` = value of variable `v`).
    #[must_use]
    pub fn eval(&self, model: &[bool]) -> bool {
        self.clauses.iter().all(|c| {
            c.iter()
                .any(|l| model.get(l.var().index()).copied().unwrap_or(false) != l.is_negated())
        })
    }
}

/// Parses DIMACS CNF. The header is optional; when present, clause and
/// variable counts are checked (`strict`) or only used as hints.
///
/// # Errors
/// [`SatError::Parse`] with a 1-based line number on malformed input.
pub fn parse_dimacs(text: &str, strict: bool) -> Result<Cnf, SatError> {
    let mut cnf = Cnf::default();
    let mut header: Option<(usize, usize)> = None;
    let mut cur: Vec<Lit> = Vec::new();
    let err = |line: usize, message: String| SatError::Parse { line, message };
    for (i, line) in text.lines().enumerate() {
        let ln = i + 1;
        let t = line.trim();
        if t.is_empty() || t.starts_with('c') || t.starts_with('%') {
            if t.starts_with('%') {
                break; // SATLIB end marker
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix('p') {
            if header.is_some() {
                return Err(err(ln, "duplicate header".into()));
            }
            let f: Vec<&str> = rest.split_whitespace().collect();
            if f.len() != 3 || f[0] != "cnf" {
                return Err(err(
                    ln,
                    format!("expected `p cnf <vars> <clauses>`, found `{t}`"),
                ));
            }
            let v = f[1]
                .parse::<usize>()
                .map_err(|e| err(ln, format!("bad variable count: {e}")))?;
            let c = f[2]
                .parse::<usize>()
                .map_err(|e| err(ln, format!("bad clause count: {e}")))?;
            if v > MAX_VARS {
                return Err(err(ln, format!("too many variables (limit {MAX_VARS})")));
            }
            header = Some((v, c));
            cnf.num_vars = v;
            cnf.clauses.reserve(c.min(1 << 24));
            continue;
        }
        for tok in t.split_whitespace() {
            let d: i64 = tok
                .parse()
                .map_err(|_| err(ln, format!("invalid literal `{tok}`")))?;
            if d == 0 {
                cnf.clauses.push(std::mem::take(&mut cur));
                continue;
            }
            let l =
                Lit::from_dimacs(d).ok_or_else(|| err(ln, format!("literal {d} out of range")))?;
            if l.var().index() >= MAX_VARS {
                return Err(err(
                    ln,
                    format!("literal {d} exceeds the variable limit {MAX_VARS}"),
                ));
            }
            if strict
                && let Some((v, _)) = header
                && l.var().index() >= v
            {
                return Err(err(
                    ln,
                    format!("literal {d} exceeds declared {v} variables"),
                ));
            }
            cnf.num_vars = cnf.num_vars.max(l.var().index() + 1);
            cur.push(l);
        }
    }
    if !cur.is_empty() {
        if strict {
            return Err(err(
                text.lines().count(),
                "last clause not terminated by 0".into(),
            ));
        }
        cnf.clauses.push(cur);
    }
    if strict
        && let Some((_, c)) = header
        && c != cnf.clauses.len()
    {
        return Err(err(
            text.lines().count().max(1),
            format!("header declares {c} clauses, found {}", cnf.clauses.len()),
        ));
    }
    Ok(cnf)
}

/// Writes DIMACS CNF.
#[must_use]
pub fn write_dimacs(cnf: &Cnf) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "p cnf {} {}", cnf.num_vars, cnf.clauses.len());
    for c in &cnf.clauses {
        for l in c {
            let _ = write!(s, "{} ", l.to_dimacs());
        }
        s.push_str("0\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_errors() {
        let txt = "c hello\np cnf 3 2\n1 -2 0\n2 3\n -1 0\n";
        let cnf = parse_dimacs(txt, true).unwrap();
        assert_eq!(cnf.num_vars, 3);
        assert_eq!(cnf.clauses.len(), 2);
        assert_eq!(cnf.clauses[1].len(), 3);
        let again = parse_dimacs(&write_dimacs(&cnf), true).unwrap();
        assert_eq!(again, cnf);
        assert!(cnf.eval(&[false, false, true]));
        assert!(!cnf.eval(&[false, true, false]));

        let e = parse_dimacs("p cnf 2 1\n1 x 0\n", true).unwrap_err();
        assert!(matches!(e, SatError::Parse { line: 2, .. }), "{e}");
        assert!(parse_dimacs("p cnf 1 1\n2 0\n", true).is_err());
        assert!(parse_dimacs("p cnf 1 1\n2 0\n", false).is_ok());
        assert!(parse_dimacs("p cnf 2 2\n1 0\n", true).is_err());
        assert!(parse_dimacs("p dnf 2 2\n", true).is_err());
        assert!(parse_dimacs("p cnf 1 1\n1 0\np cnf 1 1\n", true).is_err());
        assert!(parse_dimacs("1 2", true).is_err());
        assert_eq!(parse_dimacs("1 2", false).unwrap().clauses.len(), 1);
        assert!(parse_dimacs("-9223372036854775808 0", false).is_err());
        assert!(parse_dimacs("1073741825 0", false).is_err());
        assert!(parse_dimacs("p cnf 1073741825 0", false).is_err());
    }
}
