//! Choice classes (ADR-005, ADR-018): functionally equivalent nodes kept
//! side by side for a choice-aware mapper.
//!
//! A class is a ring headed by its *representative*: `choice_next` links
//! the representative to its first member and each member to the next;
//! `choice_repr[m]` is the representative literal a member is equivalent
//! to (its phase is the member's phase relative to the representative).
//! Members carry a virtual reference so that they stay alive.
//!
//! ## The class graph
//! Mapping treats a class as one node whose fanins are the fanins of all
//! its members. The *class graph* has the classes (a node outside any
//! class is a class of its own) as vertices and an edge from the class of
//! each fanin of every AND to the class of that AND. It must be acyclic;
//! [`Aig::add_choice`] keeps it so and [`Aig::check`] verifies it.
//!
//! ## Cost of keeping it acyclic
//! Adding member `m` to the class of `r` closes a cycle exactly when `r`'s
//! class lies in the *choice-closed* fanin cone of `m` (fanins followed
//! and every class entered as a whole) or `m` lies in that of `r`'s class.
//! Both are searches over such cones; [`ChoiceScratch`] gives them
//! epoch-stamped visit marks that are reused across calls, so a search
//! costs the size of the cone it visits and allocates nothing once the
//! marks have grown to the graph. The second search is skipped when `m`
//! has no references: nothing can reach a node that nothing points to.
//! This is the case ABC relies on in `Dch_DeriveChoiceAig`, which builds
//! the choice graph in topological order with every member created after
//! its representative and before any fanout of its own, and checks only
//! the first direction (`Dch_ObjCheckTfi`).

use super::{Aig, AigLit, AigNode, NodeKind};
use eda_core::hash::FxHashSet;

/// Reusable visit marks for searches over choice-closed fanin cones
/// ([`Aig::in_choice_tfi_with`]).
///
/// Marks are epoch stamps: starting a search bumps the epoch instead of
/// clearing, so a search costs `O(nodes visited)` and allocates only when
/// the graph has grown since the last search. Cloning gives empty marks
/// (they are scratch space, not state).
#[derive(Debug, Default)]
pub struct ChoiceScratch {
    stamp: Vec<u32>,
    epoch: u32,
    stack: Vec<AigNode>,
}

impl Clone for ChoiceScratch {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl ChoiceScratch {
    /// Empty marks; they grow on first use.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a new search over a graph of `n` nodes.
    fn start(&mut self, n: usize) {
        if self.stamp.len() < n {
            self.stamp.resize(n, 0);
        }
        if self.epoch == u32::MAX {
            self.stamp.fill(0);
            self.epoch = 0;
        }
        self.epoch += 1;
        self.stack.clear();
    }

    /// Marks node `i`; `true` if it was not marked in this search yet.
    #[inline]
    fn visit(&mut self, i: usize) -> bool {
        if self.stamp[i] == self.epoch {
            false
        } else {
            self.stamp[i] = self.epoch;
            true
        }
    }
}

/// Visit marks of one search.
trait Marks {
    /// Marks node `i`; `true` if it was not marked yet.
    fn visit(&mut self, i: usize) -> bool;
}

impl Marks for ChoiceScratch {
    #[inline]
    fn visit(&mut self, i: usize) -> bool {
        ChoiceScratch::visit(self, i)
    }
}

impl Marks for FxHashSet<u32> {
    #[inline]
    fn visit(&mut self, i: usize) -> bool {
        self.insert(i as u32)
    }
}

impl Aig {
    fn ensure_choice_tables(&mut self) {
        if self.choice_next.is_empty() {
            self.choice_next = vec![AigNode::INVALID; self.kind.len()];
            self.choice_repr = vec![AigLit::INVALID; self.kind.len()];
        }
    }

    /// The representative of `n`'s class (`n` itself outside a class or
    /// for a representative).
    #[inline]
    fn class_of(&self, n: AigNode) -> AigNode {
        self.choice_repr(n).map_or(n, AigLit::node)
    }

    /// `true` if `goal`, which must be the representative of its class
    /// (or outside any class), is in the choice-closed fanin cone of
    /// `from` (inclusive). Iterative DFS; `O(nodes visited)`.
    fn choice_cone_contains(
        &self,
        goal: AigNode,
        from: AigNode,
        marks: &mut impl Marks,
        stack: &mut Vec<AigNode>,
    ) -> bool {
        // Every member leads to its representative, so reaching `goal`
        // itself is the test. Inputs and the constant have neither fanins
        // nor classes and are not pushed.
        if from == goal {
            return true;
        }
        stack.clear();
        marks.visit(from.index());
        stack.push(from);
        while let Some(n) = stack.pop() {
            let i = n.index();
            if self.kind[i] != NodeKind::And {
                continue;
            }
            let (a, b) = (self.fanin0[i].node(), self.fanin1[i].node());
            for c in [a, b] {
                if c == goal {
                    return true;
                }
                if self.kind[c.index()] == NodeKind::And && marks.visit(c.index()) {
                    stack.push(c);
                }
            }
            if !self.choice_next.is_empty() {
                let r = self.choice_repr[i];
                if r.is_valid() {
                    let c = r.node();
                    if c == goal {
                        return true;
                    }
                    if marks.visit(c.index()) {
                        stack.push(c);
                    }
                } else {
                    let mut m = self.choice_next[i];
                    while m.is_valid() {
                        // A representative's members are never the goal
                        // (the goal heads its class).
                        if marks.visit(m.index()) {
                            stack.push(m);
                        }
                        m = self.choice_next[m.index()];
                    }
                }
            }
        }
        false
    }

    /// Declares that node `alt.node()` with phase `alt.is_compl()` is
    /// functionally equivalent to `repr` (i.e. `repr ≡ alt`), adding it to
    /// `repr`'s choice class. The equivalence itself is a precondition
    /// (verify it with `eda-verify`); structural validity is checked here.
    ///
    /// The class must stay acyclic for mapping, where a class stands for
    /// all its members at once: neither `repr`'s class may be in the fanin
    /// of `alt`, nor `alt` in the fanin of the class, with fanins followed
    /// through choice classes ([`Aig::in_choice_tfi`]; ABC's
    /// `Dch_ObjCheckTfi`, which needs only the first check because its
    /// representatives always precede their members). The second check is
    /// skipped when `alt` has no references (no fanouts, sinks or class),
    /// since then nothing can reach it: adding fresh nodes in topological
    /// order, as `Dch_DeriveChoiceAig` does, costs one search per member.
    /// The searches reuse epoch-stamped marks held by the graph
    /// ([`ChoiceScratch`]) and allocate nothing once those have grown.
    ///
    /// Complexity: `O(size of the choice-closed fanin cone of alt)`, plus
    /// that of `repr`'s class if `alt` is referenced, plus the class size.
    ///
    /// # Errors
    /// [`IrError::InvalidChoice`](crate::IrError::InvalidChoice) if either
    /// node is not a live AND, `alt` is already in a class, `repr` is
    /// itself a non-representative member, or the class would be cyclic as
    /// above.
    pub fn add_choice(&mut self, repr: AigNode, alt: AigLit) -> Result<(), crate::IrError> {
        use crate::IrError;
        let m = alt.node();
        if !self.is_live(repr) || !self.is_and(repr) || !self.is_live(m) || !self.is_and(m) {
            return Err(IrError::InvalidChoice(
                "both nodes must be live AND nodes".into(),
            ));
        }
        if repr == m {
            return Err(IrError::InvalidChoice(
                "a node cannot be its own choice".into(),
            ));
        }
        self.ensure_choice_tables();
        if self.choice_repr[m.index()].is_valid() || self.choice_next[m.index()].is_valid() {
            return Err(IrError::InvalidChoice(format!(
                "{m:?} already belongs to a class"
            )));
        }
        if self.choice_repr[repr.index()].is_valid() {
            return Err(IrError::InvalidChoice(format!(
                "{repr:?} is not a class representative"
            )));
        }
        let mut sc = std::mem::take(&mut self.choice_scratch);
        sc.start(self.kind.len());
        let mut stack = std::mem::take(&mut sc.stack);
        let up = self.choice_cone_contains(repr, m, &mut sc, &mut stack);
        let down = !up && self.refs[m.index()] > 0 && {
            sc.start(self.kind.len());
            self.choice_cone_contains(m, repr, &mut sc, &mut stack)
        };
        sc.stack = stack;
        self.choice_scratch = sc;
        if up {
            return Err(IrError::InvalidChoice(format!(
                "the class of {repr:?} is in the fanin cone of {m:?}"
            )));
        }
        if down {
            return Err(IrError::InvalidChoice(format!(
                "{m:?} is in the fanin cone of the class of {repr:?}"
            )));
        }
        // Append at the end of the class list.
        let mut last = repr;
        while self.choice_next[last.index()].is_valid() {
            last = self.choice_next[last.index()];
        }
        self.link_member(last, repr, alt);
        Ok(())
    }

    /// Links `alt.node()` after `last`, the current tail of `repr`'s class.
    fn link_member(&mut self, last: AigNode, repr: AigNode, alt: AigLit) {
        let m = alt.node();
        self.choice_next[last.index()] = m;
        self.choice_repr[m.index()] = repr.lit_with(alt.is_compl());
        self.add_ref(m);
    }

    /// `true` if `n` heads a non-trivial choice class.
    #[must_use]
    pub fn is_choice_repr(&self, n: AigNode) -> bool {
        !self.choice_next.is_empty()
            && self.choice_next[n.index()].is_valid()
            && !self.choice_repr[n.index()].is_valid()
    }

    /// For a class member, the representative literal it is equivalent to.
    #[must_use]
    pub fn choice_repr(&self, n: AigNode) -> Option<AigLit> {
        self.choice_repr
            .get(n.index())
            .copied()
            .filter(|l| l.is_valid())
    }

    /// Members of `repr`'s class as literals equivalent to `repr`
    /// (excluding `repr` itself).
    pub fn choices(&self, repr: AigNode) -> impl Iterator<Item = AigLit> + '_ {
        let mut cur = self
            .choice_next
            .get(repr.index())
            .copied()
            .unwrap_or(AigNode::INVALID);
        std::iter::from_fn(move || {
            if !cur.is_valid() {
                return None;
            }
            let m = cur;
            cur = self.choice_next[m.index()];
            Some(m.lit_with(self.choice_repr[m.index()].is_compl()))
        })
    }

    /// Number of nodes that are non-representative class members.
    #[must_use]
    pub fn num_choices(&self) -> usize {
        self.choice_repr.iter().filter(|l| l.is_valid()).count()
    }

    /// Removes all choice classes (members may become dangling).
    pub fn clear_choices(&mut self) {
        if self.choice_next.is_empty() {
            return;
        }
        for i in 0..self.kind.len() {
            if self.choice_repr[i].is_valid() {
                self.refs[i] -= 1;
            }
        }
        self.choice_next.clear();
        self.choice_repr.clear();
    }

    /// Takes `n` out of its class: a member is unlinked, a representative
    /// hands the class to its first member, which is returned (it lost its
    /// virtual reference). Removing a node from a class only removes edges
    /// from the class graph, so it stays acyclic.
    pub(super) fn unlink_choice(&mut self, n: AigNode) -> Option<AigNode> {
        if self.choice_next.is_empty() {
            return None;
        }
        let i = n.index();
        if let Some(r) = self.choice_repr(n) {
            // Member: unlink from its class.
            let mut prev = r.node();
            while self.choice_next[prev.index()] != n {
                prev = self.choice_next[prev.index()];
            }
            self.choice_next[prev.index()] = self.choice_next[i];
            self.choice_next[i] = AigNode::INVALID;
            self.choice_repr[i] = AigLit::INVALID;
            self.refs[i] -= 1;
        } else if self.choice_next[i].is_valid() {
            // Representative: promote the first member.
            let first = self.choice_next[i];
            let phase = self.choice_repr[first.index()].is_compl();
            self.choice_next[i] = AigNode::INVALID;
            self.choice_repr[first.index()] = AigLit::INVALID;
            self.refs[first.index()] -= 1;
            let mut cur = self.choice_next[first.index()];
            while cur.is_valid() {
                let p = self.choice_repr[cur.index()].is_compl();
                // cur ≡ n^p and first ≡ n^phase  ⇒  cur ≡ first^(p⊕phase).
                self.choice_repr[cur.index()] = first.lit_with(p ^ phase);
                cur = self.choice_next[cur.index()];
            }
            return Some(first);
        }
        None
    }

    /// `true` if `target` or a member of its choice class is in the
    /// transitive fanin of `from` (inclusive), where reaching a class member
    /// reaches the whole class: the fanin cone of a choice graph as
    /// mapping sees it. Equals [`Aig::in_tfi`] without choices.
    ///
    /// Complexity: `O(size of the choice-closed fanin cone of from)`; no
    /// level pruning, since class members can be at any level. Marks live
    /// in a hash set local to the call; for many searches over one graph
    /// use [`Aig::in_choice_tfi_with`].
    #[must_use]
    pub fn in_choice_tfi(&self, target: AigNode, from: AigNode) -> bool {
        if self.choice_next.is_empty() {
            return self.in_tfi(target, from);
        }
        let mut marks = FxHashSet::default();
        self.choice_cone_contains(self.class_of(target), from, &mut marks, &mut Vec::new())
    }

    /// [`Aig::in_choice_tfi`] with reusable marks: `O(nodes visited)` and
    /// no allocation once `scratch` has grown to the graph.
    #[must_use]
    pub fn in_choice_tfi_with(
        &self,
        target: AigNode,
        from: AigNode,
        scratch: &mut ChoiceScratch,
    ) -> bool {
        scratch.start(self.kind.len());
        let mut stack = std::mem::take(&mut scratch.stack);
        let found = self.choice_cone_contains(self.class_of(target), from, scratch, &mut stack);
        scratch.stack = stack;
        found
    }

    /// Copies the choice classes of `self` into `g`, a rebuilt copy, with
    /// `map` from old nodes to new literals ([`Aig::compact`]).
    ///
    /// `iso` states that the rebuild was an isomorphism on the surviving
    /// AND nodes: every old AND became a distinct, freshly created new AND
    /// whose fanins are the images of its old fanins. The class graph of
    /// `g` is then the class graph of `self` with its vertices renamed, so
    /// it is acyclic if and only if that of `self` is; in that case
    /// (checked here in `O(n)`) the rings are linked directly, without any
    /// search. Otherwise (nodes merged or simplified while rebuilding,
    /// which can close a cycle, or `self` already cyclic after a
    /// [`Aig::replace`]) every member goes through [`Aig::add_choice`] and
    /// is dropped if it would close a cycle, as before.
    pub(super) fn transfer_choices(&self, g: &mut Aig, map: &[AigLit], iso: bool) {
        if self.choice_next.is_empty() || self.num_choices() == 0 {
            return;
        }
        let direct = iso && self.cyclic_choice_class().is_none();
        if direct {
            g.ensure_choice_tables();
        }
        for r in 0..self.kind.len() {
            let rn = AigNode::from_raw(r as u32);
            if !self.is_choice_repr(rn) {
                continue;
            }
            let rl = map[r];
            if !rl.is_valid() {
                continue;
            }
            let mut tail = rl.node();
            let mut cur = self.choice_next[r];
            while cur.is_valid() {
                let m = cur.lit_with(self.choice_repr[cur.index()].is_compl());
                cur = self.choice_next[cur.index()];
                let ml = map[m.node().index()] ^ m.is_compl();
                if !ml.is_valid() {
                    continue;
                }
                // repr ≡ m  ⇒  new(repr) ≡ new(m); normalise phase to repr.
                let alt = ml ^ rl.is_compl();
                if direct {
                    g.link_member(tail, rl.node(), alt);
                    tail = alt.node();
                } else {
                    let _ = g.add_choice(rl.node(), alt);
                }
            }
        }
    }

    /// A class (named by its representative) left on or behind a cycle of
    /// the class graph (see the module documentation), or `None` if the
    /// class graph is acyclic. Kahn's algorithm over classes, edges taken
    /// from the fanout lists of every class node; `O(n)`, two `O(n)`
    /// buffers.
    pub(super) fn cyclic_choice_class(&self) -> Option<AigNode> {
        let n = self.kind.len();
        let is_and = |i: usize| self.kind[i] == NodeKind::And;
        let mut indeg = vec![0u32; n];
        let mut classes = 0usize;
        for i in 0..n {
            if !is_and(i) {
                continue;
            }
            let x = AigNode::from_raw(i as u32);
            let c = self.class_of(x).index();
            for f in [self.fanin0[i].node(), self.fanin1[i].node()] {
                if is_and(f.index()) {
                    indeg[c] += 1;
                }
            }
            if c == i {
                classes += 1;
            }
        }
        let mut stack: Vec<AigNode> = (0..n)
            .filter(|&i| {
                is_and(i)
                    && indeg[i] == 0
                    && self.class_of(AigNode::from_raw(i as u32)).index() == i
            })
            .map(|i| AigNode::from_raw(i as u32))
            .collect();
        let mut done = 0usize;
        while let Some(c) = stack.pop() {
            done += 1;
            let mut v = c;
            loop {
                for f in self.fanouts(v) {
                    let k = self.class_of(f).index();
                    indeg[k] -= 1;
                    if indeg[k] == 0 {
                        stack.push(AigNode::from_raw(k as u32));
                    }
                }
                v = if self.choice_next.is_empty() {
                    AigNode::INVALID
                } else {
                    self.choice_next[v.index()]
                };
                if !v.is_valid() {
                    break;
                }
            }
        }
        if done == classes {
            return None;
        }
        (0..n)
            .find(|&i| {
                is_and(i) && indeg[i] > 0 && self.class_of(AigNode::from_raw(i as u32)).index() == i
            })
            .map(|i| AigNode::from_raw(i as u32))
    }
}
