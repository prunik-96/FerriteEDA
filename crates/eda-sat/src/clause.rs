//! Clause arena.
//!
//! Clauses live contiguously in one `Vec<Lit>`; a [`CRef`] is the offset of a
//! clause header. The header is three words (stored as literal codes so no
//! `unsafe` transmutation is ever needed):
//!
//! | word | content                                                     |
//! |------|-------------------------------------------------------------|
//! | 0    | size (number of literals)                                   |
//! | 1    | flags: bit 0 learnt, bit 1 deleted, bit 2 used, bits 3–4 tier, bits 8.. LBD |
//! | 2    | activity (`f32` bits) — or forwarding offset during GC      |
//!
//! Deleted clauses leave holes that [`ClauseDb::collect`] compacts once they
//! exceed a quarter of the arena (Eén & Sörensson, MiniSat 2003).

use crate::types::Lit;

/// Clause reference: offset of the clause header in the arena.
#[derive(Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub(crate) struct CRef(pub(crate) u32);

impl CRef {
    /// "No clause" (decisions, root-level units).
    pub(crate) const NONE: Self = Self(u32::MAX);

    #[inline]
    pub(crate) const fn is_none(self) -> bool {
        self.0 == u32::MAX
    }

    #[inline]
    pub(crate) const fn is_some(self) -> bool {
        self.0 != u32::MAX
    }
}

const HEADER: usize = 3;
const F_LEARNT: u32 = 1;
const F_DELETED: u32 = 2;
const F_USED: u32 = 4;
const TIER_SHIFT: u32 = 3;
const TIER_MASK: u32 = 0b11 << TIER_SHIFT;
const LBD_SHIFT: u32 = 8;

/// Learnt-clause tiers (Oh 2015; Kissat): `Core` is kept forever, `Tier2`
/// while it keeps being used, `Local` is reduced by activity.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) enum Tier {
    Core = 0,
    Tier2 = 1,
    Local = 2,
}

/// Arena of clauses.
#[derive(Debug, Default)]
pub(crate) struct ClauseDb {
    mem: Vec<Lit>,
    wasted: usize,
}

#[inline]
fn w(x: u32) -> Lit {
    Lit::from_code(x)
}

impl ClauseDb {
    /// Allocates a clause. `O(len)`.
    pub(crate) fn alloc(&mut self, lits: &[Lit], learnt: bool, lbd: u32) -> CRef {
        let cr = CRef(u32::try_from(self.mem.len()).unwrap_or(u32::MAX));
        assert!(
            self.mem.len() + HEADER + lits.len() < (1usize << 31),
            "clause arena exceeds 2^31 words"
        );
        let mut flags = lbd.min((1 << 24) - 1) << LBD_SHIFT;
        if learnt {
            flags |= F_LEARNT | ((Tier::Local as u32) << TIER_SHIFT);
        }
        self.mem.push(w(lits.len() as u32));
        self.mem.push(w(flags));
        self.mem.push(w(0f32.to_bits()));
        self.mem.extend_from_slice(lits);
        cr
    }

    #[inline]
    fn base(cr: CRef) -> usize {
        cr.0 as usize
    }

    /// Number of literals.
    #[inline]
    pub(crate) fn len(&self, cr: CRef) -> usize {
        self.mem[Self::base(cr)].code() as usize
    }

    /// Literals.
    #[inline]
    pub(crate) fn lits(&self, cr: CRef) -> &[Lit] {
        let b = Self::base(cr);
        let n = self.mem[b].code() as usize;
        &self.mem[b + HEADER..b + HEADER + n]
    }

    /// Mutable literals.
    #[inline]
    pub(crate) fn lits_mut(&mut self, cr: CRef) -> &mut [Lit] {
        let b = Self::base(cr);
        let n = self.mem[b].code() as usize;
        &mut self.mem[b + HEADER..b + HEADER + n]
    }

    #[inline]
    fn flags(&self, cr: CRef) -> u32 {
        self.mem[Self::base(cr) + 1].code()
    }

    #[inline]
    fn set_flags(&mut self, cr: CRef, f: u32) {
        self.mem[Self::base(cr) + 1] = w(f);
    }

    #[inline]
    pub(crate) fn is_learnt(&self, cr: CRef) -> bool {
        self.flags(cr) & F_LEARNT != 0
    }

    #[inline]
    pub(crate) fn is_deleted(&self, cr: CRef) -> bool {
        self.flags(cr) & F_DELETED != 0
    }

    #[inline]
    pub(crate) fn lbd(&self, cr: CRef) -> u32 {
        self.flags(cr) >> LBD_SHIFT
    }

    #[inline]
    pub(crate) fn set_lbd(&mut self, cr: CRef, lbd: u32) {
        let f = self.flags(cr) & ((1 << LBD_SHIFT) - 1);
        self.set_flags(cr, f | (lbd.min((1 << 24) - 1) << LBD_SHIFT));
    }

    #[inline]
    pub(crate) fn tier(&self, cr: CRef) -> Tier {
        match (self.flags(cr) & TIER_MASK) >> TIER_SHIFT {
            0 => Tier::Core,
            1 => Tier::Tier2,
            _ => Tier::Local,
        }
    }

    #[inline]
    pub(crate) fn set_tier(&mut self, cr: CRef, t: Tier) {
        let f = self.flags(cr) & !TIER_MASK;
        self.set_flags(cr, f | ((t as u32) << TIER_SHIFT));
    }

    #[inline]
    pub(crate) fn is_used(&self, cr: CRef) -> bool {
        self.flags(cr) & F_USED != 0
    }

    #[inline]
    pub(crate) fn set_used(&mut self, cr: CRef, used: bool) {
        let f = self.flags(cr);
        self.set_flags(cr, if used { f | F_USED } else { f & !F_USED });
    }

    #[inline]
    pub(crate) fn activity(&self, cr: CRef) -> f32 {
        f32::from_bits(self.mem[Self::base(cr) + 2].code())
    }

    #[inline]
    pub(crate) fn set_activity(&mut self, cr: CRef, a: f32) {
        self.mem[Self::base(cr) + 2] = w(a.to_bits());
    }

    /// Marks a clause deleted; its space is reclaimed by [`Self::collect`].
    pub(crate) fn free(&mut self, cr: CRef) {
        if !self.is_deleted(cr) {
            let f = self.flags(cr);
            self.set_flags(cr, f | F_DELETED);
            self.wasted += HEADER + self.len(cr);
        }
    }

    /// Shrinks a clause in place to its first `n` literals.
    pub(crate) fn shrink(&mut self, cr: CRef, n: usize) {
        let old = self.len(cr);
        debug_assert!(n <= old);
        self.mem[Self::base(cr)] = w(n as u32);
        self.wasted += old - n;
    }

    /// Words in use (including holes).
    pub(crate) fn size(&self) -> usize {
        self.mem.len()
    }

    /// Words in holes.
    pub(crate) fn wasted(&self) -> usize {
        self.wasted
    }

    /// Copies the live clauses listed in `roots` into a fresh arena and
    /// returns a forwarding function's table. Every reference held by the
    /// caller must be translated with [`Relocation::get`]. `O(arena)`.
    pub(crate) fn collect(&mut self, roots: impl Iterator<Item = CRef>) -> Relocation {
        let mut new_mem = Vec::with_capacity(self.mem.len() - self.wasted);
        let mut forward = eda_core::hash::FxHashMap::default();
        for cr in roots {
            if self.is_deleted(cr) || forward.contains_key(&cr.0) {
                continue;
            }
            let b = Self::base(cr);
            let n = self.len(cr);
            let nc = new_mem.len() as u32;
            new_mem.extend_from_slice(&self.mem[b..b + HEADER + n]);
            forward.insert(cr.0, nc);
        }
        self.mem = new_mem;
        self.wasted = 0;
        Relocation { forward }
    }
}

/// Old → new clause references after a garbage collection.
#[derive(Debug)]
pub(crate) struct Relocation {
    forward: eda_core::hash::FxHashMap<u32, u32>,
}

impl Relocation {
    /// New reference of a live clause; `None` if it was deleted.
    #[inline]
    pub(crate) fn get(&self, cr: CRef) -> Option<CRef> {
        if cr.is_none() {
            return Some(cr);
        }
        self.forward.get(&cr.0).map(|&x| CRef(x))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Var;

    #[test]
    fn alloc_flags_and_collect() {
        let mut db = ClauseDb::default();
        let a = [Var::new(0).pos(), Var::new(1).neg()];
        let b = [Var::new(2).pos(), Var::new(3).pos(), Var::new(4).neg()];
        let ca = db.alloc(&a, false, 0);
        let cb = db.alloc(&b, true, 3);
        assert_eq!(db.lits(ca), &a);
        assert_eq!(db.lits(cb), &b);
        assert!(db.is_learnt(cb) && !db.is_learnt(ca));
        assert_eq!(db.lbd(cb), 3);
        assert_eq!(db.tier(cb), Tier::Local);
        db.set_tier(cb, Tier::Core);
        db.set_used(cb, true);
        db.set_lbd(cb, 2);
        assert_eq!(db.tier(cb), Tier::Core);
        assert!(db.is_used(cb));
        assert_eq!(db.lbd(cb), 2);
        db.set_activity(cb, 1.5);
        assert!((db.activity(cb) - 1.5).abs() < f32::EPSILON);
        db.free(ca);
        assert!(db.is_deleted(ca));
        assert_eq!(db.wasted(), 5);
        let r = db.collect([ca, cb].into_iter());
        assert_eq!(r.get(ca), None);
        let nb = r.get(cb).unwrap();
        assert_eq!(db.lits(nb), &b);
        assert_eq!(db.size(), 6);
        db.shrink(nb, 2);
        assert_eq!(db.lits(nb), &b[..2]);
    }
}
