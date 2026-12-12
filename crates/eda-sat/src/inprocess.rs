//! Inprocessing: root-level strengthening, subsumption and self-subsuming
//! resolution (Eén & Biere, SAT 2005), bounded variable elimination (Eén &
//! Biere 2005; Järvisalo, Heule & Biere, "Inprocessing rules", IJCAR 2012)
//! and learnt-clause vivification (Piette, Hamadi & Saïs, ECAI 2008; Luo et
//! al., IJCAI 2017).
//!
//! Subsumption and elimination run with all watches detached (clauses may
//! be shortened in place); vivification runs with watches attached and uses
//! ordinary propagation. Every change is logged to the DRAT proof: shortened
//! clauses and resolvents are RUP, eliminated clauses are deleted, and
//! clauses re-added on reactivation are RAT on their pivot.
//!
//! Effort is bounded by literal-visit budgets proportional to the formula
//! size, so one round costs `O(|F|)` amortised.

use crate::clause::{CRef, Tier};
use crate::solver::{ElimGroup, FALSE, Solver, TRUE};
use crate::types::{Lit, Var};

impl Solver {
    /// One inprocessing round at decision level 0. Returns `false` if the
    /// formula was found unsatisfiable.
    pub(crate) fn inprocess(&mut self) -> bool {
        debug_assert_eq!(self.decision_level(), 0);
        if !self.ok || !self.root_propagate() {
            return false;
        }
        self.stats.inprocessings += 1;
        self.simplify_root();
        for ws in &mut self.watches {
            ws.clear();
        }
        let mut ok = self.strengthen_root();
        if ok && self.cfg.subsumption {
            ok = self.subsume();
        }
        if ok && self.cfg.elimination {
            ok = self.eliminate();
        }
        self.purge_deleted();
        for i in 0..self.clauses.len() + self.learnts.len() {
            let cr = if i < self.clauses.len() {
                self.clauses[i]
            } else {
                self.learnts[i - self.clauses.len()]
            };
            self.attach(cr);
        }
        if !ok {
            self.mark_unsat();
            return false;
        }
        if !self.root_propagate() {
            return false;
        }
        self.simplify_root();
        if self.cfg.vivification && !self.vivify() {
            return false;
        }
        tracing::debug!(
            clauses = self.clauses.len(),
            learnts = self.learnts.len(),
            eliminated = self.stats.eliminated,
            subsumed = self.stats.subsumed,
            "inprocessing round"
        );
        true
    }

    fn mark_unsat(&mut self) {
        if self.ok {
            self.ok = false;
            if let Some(p) = &mut self.proof {
                p.add(&[]);
            }
        }
    }

    fn root_propagate(&mut self) -> bool {
        if self.propagate().is_none() {
            true
        } else {
            self.mark_unsat();
            false
        }
    }

    /// Records a derived root unit (already logged by the caller). Returns
    /// `false` on contradiction.
    fn root_unit(&mut self, l: Lit) -> bool {
        match self.lit_value(l) {
            TRUE => true,
            FALSE => false,
            _ => {
                self.assign(l, CRef::NONE);
                true
            }
        }
    }

    /// Replaces the literals of `cr` by `new` (a subset), logging the
    /// change. Units are moved to the trail and the clause is freed.
    /// Requires detached watches. Returns `false` on contradiction.
    fn shrink_clause(&mut self, cr: CRef, new: &[Lit]) -> bool {
        if let Some(p) = &mut self.proof {
            p.add(new);
            p.delete(self.db.lits(cr));
        }
        match new.len() {
            0 => {
                self.db.free(cr);
                false
            }
            1 => {
                self.db.free(cr);
                self.root_unit(new[0])
            }
            n => {
                self.db.lits_mut(cr)[..n].copy_from_slice(new);
                self.db.shrink(cr, n);
                if self.db.is_learnt(cr) && self.db.lbd(cr) as usize > n {
                    self.db.set_lbd(cr, n as u32);
                }
                true
            }
        }
    }

    /// Removes root-false literals and root-satisfied clauses (detached).
    fn strengthen_root(&mut self) -> bool {
        for i in 0..self.clauses.len() + self.learnts.len() {
            let cr = if i < self.clauses.len() {
                self.clauses[i]
            } else {
                self.learnts[i - self.clauses.len()]
            };
            if self.db.is_deleted(cr) {
                continue;
            }
            let lits = self.db.lits(cr);
            if lits.iter().any(|&l| self.lit_value(l) == TRUE) {
                self.delete_clause(cr);
                continue;
            }
            if lits.iter().any(|&l| self.lit_value(l) == FALSE) {
                let new: Vec<Lit> = lits
                    .iter()
                    .copied()
                    .filter(|&l| self.lit_value(l) != FALSE)
                    .collect();
                if !self.shrink_clause(cr, &new) {
                    return false;
                }
            }
        }
        true
    }

    fn build_occ(&self) -> Vec<Vec<CRef>> {
        let mut occ = vec![Vec::new(); 2 * self.num_vars()];
        for &cr in &self.clauses {
            if !self.db.is_deleted(cr) {
                for &l in self.db.lits(cr) {
                    occ[l.index()].push(cr);
                }
            }
        }
        occ
    }

    fn total_literals(&self) -> usize {
        self.clauses.iter().map(|&c| self.db.len(c)).sum()
    }

    /// Backward subsumption and self-subsuming resolution over irredundant
    /// clauses, smallest first (detached).
    fn subsume(&mut self) -> bool {
        let occ = self.build_occ();
        let mut order: Vec<CRef> = self
            .clauses
            .iter()
            .copied()
            .filter(|&c| !self.db.is_deleted(c))
            .collect();
        order.sort_by_key(|&c| (self.db.len(c), c));
        let mut mark = vec![false; 2 * self.num_vars()];
        let mut budget = 20 * self.total_literals() + 1_000_000;
        let mut cl: Vec<Lit> = Vec::new();
        for &c in &order {
            if budget == 0 {
                break;
            }
            if self.db.is_deleted(c) {
                continue;
            }
            cl.clear();
            cl.extend_from_slice(self.db.lits(c));
            for &l in &cl {
                mark[l.index()] = true;
            }
            // Subsumption: candidates share the rarest literal.
            let best = cl
                .iter()
                .copied()
                .min_by_key(|l| occ[l.index()].len())
                .unwrap_or(cl[0]);
            for &d in &occ[best.index()] {
                if d == c || self.db.is_deleted(d) || self.db.len(d) < cl.len() {
                    continue;
                }
                let dl = self.db.lits(d);
                budget = budget.saturating_sub(dl.len());
                if dl.iter().filter(|l| mark[l.index()]).count() == cl.len() {
                    self.delete_clause(d);
                    self.stats.subsumed += 1;
                }
            }
            // Self-subsumption: (l ∨ R) and (¬l ∨ R ∨ S) give (R ∨ S).
            for &l in &cl {
                let nl = !l;
                for &d in &occ[nl.index()] {
                    if d == c || self.db.is_deleted(d) || self.db.len(d) < cl.len() {
                        continue;
                    }
                    let dl = self.db.lits(d);
                    budget = budget.saturating_sub(dl.len());
                    if !dl.contains(&nl)
                        || dl.iter().filter(|x| mark[x.index()]).count() != cl.len() - 1
                    {
                        continue;
                    }
                    let new: Vec<Lit> = dl.iter().copied().filter(|&x| x != nl).collect();
                    self.stats.strengthened += 1;
                    if !self.shrink_clause(d, &new) {
                        return false;
                    }
                }
            }
            for &l in &cl {
                mark[l.index()] = false;
            }
        }
        true
    }

    /// Resolvent of `p` (containing `v`) and `n` (containing `¬v`), without
    /// root-false literals; `None` if tautological or root-satisfied.
    fn resolvent(&self, p: CRef, n: CRef, v: Var, mark: &mut [bool], out: &mut Vec<Lit>) -> bool {
        out.clear();
        let mut ok = true;
        for &l in self.db.lits(p) {
            if l.var() == v || self.lit_value(l) == FALSE {
                continue;
            }
            if self.lit_value(l) == TRUE {
                ok = false;
                break;
            }
            mark[l.index()] = true;
            out.push(l);
        }
        if ok {
            for &l in self.db.lits(n) {
                if l.var() == v || self.lit_value(l) == FALSE || mark[l.index()] {
                    continue;
                }
                if self.lit_value(l) == TRUE || mark[(!l).index()] {
                    ok = false;
                    break;
                }
                out.push(l);
            }
        }
        for &l in self.db.lits(p) {
            mark[l.index()] = false;
        }
        ok
    }

    /// Bounded variable elimination (detached): eliminates `v` when the
    /// non-tautological resolvents are no more numerous than the clauses
    /// they replace.
    fn eliminate(&mut self) -> bool {
        let mut occ = self.build_occ();
        let n = self.num_vars();
        let limit = self.cfg.elim_occ_limit;
        let mut cands: Vec<(u64, u32)> = (0..n)
            .filter(|&v| self.frozen[v] == 0 && !self.eliminated[v] && self.vals[2 * v] == 0)
            .filter_map(|v| {
                let (p, q) = (occ[2 * v].len(), occ[2 * v + 1].len());
                (p + q > 0 && (p.min(q) == 0 || (p <= limit && q <= limit)))
                    .then_some(((p * q) as u64, v as u32))
            })
            .collect();
        cands.sort_unstable();
        let mut budget = 20 * self.total_literals() + 1_000_000;
        let mut mark = vec![false; 2 * n];
        let mut buf = Vec::new();
        let mut eliminated_any = false;
        for (_, vi) in cands {
            if budget == 0 {
                break;
            }
            let v = Var::new(vi);
            let vu = vi as usize;
            if self.vals[2 * vu] != 0 || self.eliminated[vu] || self.frozen[vu] != 0 {
                continue;
            }
            let live = |l: Lit, s: &Self, occ: &[Vec<CRef>]| -> Vec<CRef> {
                let mut v: Vec<CRef> = occ[l.index()]
                    .iter()
                    .copied()
                    .filter(|&c| !s.db.is_deleted(c) && s.db.lits(c).contains(&l))
                    .collect();
                v.sort_unstable();
                v.dedup();
                v
            };
            let pos = live(v.pos(), self, &occ);
            let neg = live(v.neg(), self, &occ);
            if pos.is_empty() && neg.is_empty() {
                continue;
            }
            if !pos.is_empty() && !neg.is_empty() && (pos.len() > limit || neg.len() > limit) {
                continue;
            }
            let bound = pos.len() + neg.len();
            let mut resolvents: Vec<Vec<Lit>> = Vec::new();
            let mut fail = false;
            'outer: for &p in &pos {
                for &q in &neg {
                    budget = budget.saturating_sub(self.db.len(p) + self.db.len(q));
                    if self.resolvent(p, q, v, &mut mark, &mut buf) {
                        if buf.len() > self.cfg.elim_resolvent_limit || resolvents.len() >= bound {
                            fail = true;
                            break 'outer;
                        }
                        resolvents.push(buf.clone());
                    }
                }
            }
            if fail {
                continue;
            }
            // Commit: add resolvents, store and delete the eliminated clauses.
            if let Some(pr) = &mut self.proof {
                for r in &resolvents {
                    pr.add(r);
                }
            }
            for r in resolvents {
                match r.len() {
                    0 => return false,
                    1 => {
                        if !self.root_unit(r[0]) {
                            return false;
                        }
                    }
                    _ => {
                        let cr = self.db.alloc(&r, false, 0);
                        self.clauses.push(cr);
                        for &l in &r {
                            occ[l.index()].push(cr);
                        }
                    }
                }
            }
            let mut stored = Vec::with_capacity(bound);
            for (pivot, list) in [(v.pos(), &pos), (v.neg(), &neg)] {
                for &c in list {
                    let mut lits = Vec::with_capacity(self.db.len(c));
                    lits.push(pivot);
                    lits.extend(self.db.lits(c).iter().copied().filter(|&l| l != pivot));
                    stored.push(lits);
                    self.delete_clause(c);
                }
            }
            self.push_elim_group(ElimGroup {
                var: v,
                clauses: stored,
                active: true,
            });
            self.stats.eliminated += 1;
            eliminated_any = true;
        }
        if eliminated_any {
            for i in 0..self.learnts.len() {
                let cr = self.learnts[i];
                if !self.db.is_deleted(cr)
                    && self
                        .db
                        .lits(cr)
                        .iter()
                        .any(|l| self.eliminated[l.var().index()])
                {
                    self.delete_clause(cr);
                }
            }
        }
        true
    }

    /// Vivifies core and tier-2 learnt clauses (attached, level 0).
    fn vivify(&mut self) -> bool {
        let since = self.stats.propagations.saturating_sub(self.vivify_props);
        let budget = (since / 10).max(20_000);
        let start = self.stats.propagations;
        let mut cands: Vec<CRef> = self
            .learnts
            .iter()
            .copied()
            .filter(|&c| {
                !self.db.is_deleted(c) && self.db.len(c) > 2 && self.db.tier(c) != Tier::Local
            })
            .collect();
        cands.sort_by(|&a, &b| {
            self.db
                .lbd(a)
                .cmp(&self.db.lbd(b))
                .then(self.db.activity(b).total_cmp(&self.db.activity(a)))
        });
        let mut keep: Vec<Lit> = Vec::new();
        for cr in cands {
            if self.stats.propagations - start > budget {
                break;
            }
            if self.db.is_deleted(cr) {
                continue;
            }
            let lits: Vec<Lit> = self.db.lits(cr).to_vec();
            if lits.iter().any(|&l| self.lit_value(l) == TRUE) {
                self.detach(cr);
                self.delete_clause(cr);
                continue;
            }
            self.detach(cr);
            keep.clear();
            for &l in &lits {
                match self.lit_value(l) {
                    TRUE => {
                        keep.push(l);
                        break;
                    }
                    FALSE => {}
                    _ => {
                        keep.push(l);
                        self.new_decision_level();
                        self.assign(!l, CRef::NONE);
                        if self.propagate().is_some() {
                            break;
                        }
                    }
                }
            }
            self.cancel_until(0);
            if keep.len() == lits.len() {
                self.attach(cr);
                continue;
            }
            self.stats.vivified_literals += (lits.len() - keep.len()) as u64;
            if let Some(p) = &mut self.proof {
                p.add(&keep);
                p.delete(&lits);
            }
            match keep.len() {
                0 => {
                    self.db.free(cr);
                    self.mark_unsat();
                    return false;
                }
                1 => {
                    self.db.free(cr);
                    if !self.root_unit(keep[0]) || !self.root_propagate() {
                        self.mark_unsat();
                        return false;
                    }
                }
                k => {
                    self.db.lits_mut(cr)[..k].copy_from_slice(&keep);
                    self.db.shrink(cr, k);
                    if self.db.lbd(cr) as usize > k {
                        self.db.set_lbd(cr, k as u32);
                    }
                    self.attach(cr);
                }
            }
        }
        self.vivify_props = self.stats.propagations;
        self.purge_deleted();
        true
    }
}
