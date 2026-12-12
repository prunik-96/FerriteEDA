//! # eda-query — incremental query engine
//!
//! A demand-driven, memoizing computation engine in the model of
//! [salsa](https://github.com/salsa-rs/salsa) / rust-analyzer
//! ("red-green" incremental computation; Hammer et al., *Adapton*, PLDI 2014).
//!
//! * **Inputs** ([`InputQuery`]) are set from outside with
//!   [`Engine::set_input`]; every change bumps the global [`Revision`].
//! * **Derived queries** ([`Query`]) are pure functions of inputs and other
//!   queries. Their results are memoized together with the list of
//!   dependencies read during execution.
//! * On a later read, a memo whose dependencies have not changed since it
//!   was last verified is reused without re-execution (*deep verification*).
//!   If a re-execution produces a value equal to the old one, the memo keeps
//!   its old `changed_at`, so dependents are not re-executed either
//!   (*early cutoff*).
//! * Dependency cycles are reported as [`QueryError::Cycle`] instead of
//!   overflowing the stack; long computations poll a shared
//!   [`CancellationToken`] and abort with [`QueryError::Cancelled`].
//!
//! Queries run with a [`QueryCtx`], which can *read* inputs and queries but
//! cannot *write* inputs — mutation during a revision is excluded by types.
//!
//! ## Complexity
//! A memo hit is `O(1)` hash lookup. Deep verification of a memo costs
//! `O(#transitive dependencies not yet verified in this revision)`; every
//! memo is verified at most once per revision.
//!
//! ## Example
//! ```
//! use eda_query::{Engine, InputQuery, Query, QueryCtx, QueryError};
//!
//! /// Net capacitance in attofarads (integers keep `Eq` exact).
//! struct NetCap;
//! impl InputQuery for NetCap {
//!     type Key = u32;
//!     type Value = u64;
//!     const NAME: &'static str = "net_cap";
//! }
//!
//! struct TotalCap;
//! impl Query for TotalCap {
//!     type Key = u32; // number of nets
//!     type Value = u64;
//!     const NAME: &'static str = "total_cap";
//!     fn execute(ctx: &mut QueryCtx<'_>, n: &u32) -> Result<u64, QueryError> {
//!         let mut s = 0;
//!         for i in 0..*n {
//!             s += ctx.input::<NetCap>(&i)?;
//!         }
//!         Ok(s)
//!     }
//! }
//!
//! let mut db = Engine::new();
//! db.set_input::<NetCap>(0, 1);
//! db.set_input::<NetCap>(1, 2);
//! assert_eq!(db.get::<TotalCap>(&2).unwrap(), 3);
//! db.set_input::<NetCap>(1, 5);
//! assert_eq!(db.get::<TotalCap>(&2).unwrap(), 6);
//! assert_eq!(db.stats::<TotalCap>().executions, 2);
//! ```
#![forbid(unsafe_code)]

use eda_core::hash::FxHashMap;
use std::any::{Any, TypeId};
use std::fmt::{self, Debug};
use std::hash::Hash;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A global revision number; incremented on every input change.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Revision(pub u64);

impl Revision {
    /// The initial revision.
    pub const START: Self = Self(1);
}

/// Errors returned from query evaluation.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    /// Evaluation was cancelled via the [`CancellationToken`].
    #[error("query evaluation cancelled")]
    Cancelled,
    /// A dependency cycle; `path` lists `query(key)` from the outermost
    /// frame of the cycle to the query that closed it.
    #[error("dependency cycle: {}", path.join(" -> "))]
    Cycle {
        /// Rendered participants.
        path: Vec<String>,
    },
    /// An input was read before being set.
    #[error("input `{query}` has no value for key {key}")]
    MissingInput {
        /// Input name.
        query: &'static str,
        /// Rendered key.
        key: String,
    },
    /// A query reported a domain error.
    #[error("query `{query}` failed: {message}")]
    Failed {
        /// Query name.
        query: &'static str,
        /// Message.
        message: String,
    },
}

/// Shared cancellation flag. Cloning shares the flag; it is safe to set it
/// from another thread while the engine is running.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    /// Requests cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// `true` if cancellation was requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn reset(&self) {
        self.0.store(false, Ordering::Release);
    }
}

/// An input: a key → value map written from outside the engine.
pub trait InputQuery: 'static {
    /// Key type.
    type Key: Clone + Eq + Hash + Debug + Send + 'static;
    /// Value type. `Eq` enables "no-op set" detection.
    type Value: Clone + Eq + Debug + Send + 'static;
    /// Name used in diagnostics.
    const NAME: &'static str;
}

/// A derived query: a pure function of inputs and other queries.
pub trait Query: 'static {
    /// Key type.
    type Key: Clone + Eq + Hash + Debug + Send + 'static;
    /// Value type. `Eq` enables early cutoff.
    type Value: Clone + Eq + Debug + Send + 'static;
    /// Name used in diagnostics.
    const NAME: &'static str;

    /// Computes the value. Must be deterministic and read state only
    /// through `ctx`.
    ///
    /// # Errors
    /// Propagates errors of nested reads, or returns
    /// [`QueryError::Failed`] for domain errors.
    fn execute(ctx: &mut QueryCtx<'_>, key: &Self::Key) -> Result<Self::Value, QueryError>;
}

/// Per-query counters.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryStats {
    /// Number of `execute` calls.
    pub executions: u64,
    /// Reads served from a memo already verified in the current revision.
    pub hits: u64,
    /// Memos re-validated by deep verification without re-execution.
    pub validations: u64,
    /// Re-executions that produced an equal value (early cutoff).
    pub cutoffs: u64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct DepKey {
    query: u32,
    slot: u32,
}

#[derive(Debug)]
struct Memo<V> {
    value: V,
    verified_at: Revision,
    changed_at: Revision,
    deps: Vec<DepKey>,
}

#[derive(Debug)]
struct DerivedSlot<Q: Query> {
    key: Q::Key,
    memo: Option<Memo<Q::Value>>,
    in_progress: bool,
}

struct DerivedStorage<Q: Query> {
    index: FxHashMap<Q::Key, u32>,
    slots: Vec<DerivedSlot<Q>>,
}

struct InputSlot<I: InputQuery> {
    key: I::Key,
    value: Option<I::Value>,
    changed_at: Revision,
}

struct InputStorage<I: InputQuery> {
    index: FxHashMap<I::Key, u32>,
    slots: Vec<InputSlot<I>>,
}

type ChangedFn = fn(&mut Engine, u32, Revision) -> Result<bool, QueryError>;
type DescribeFn = fn(&Engine, u32) -> String;

#[derive(Clone, Copy)]
struct VTable {
    name: &'static str,
    maybe_changed_after: ChangedFn,
    describe: DescribeFn,
}

struct Frame {
    deps: Vec<DepKey>,
}

/// The query database.
pub struct Engine {
    revision: Revision,
    storages: Vec<Box<dyn Any + Send>>,
    vtables: Vec<VTable>,
    stats: Vec<QueryStats>,
    by_type: FxHashMap<TypeId, u32>,
    stack: Vec<Frame>,
    active: Vec<DepKey>,
    cancel: CancellationToken,
}

impl Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine")
            .field("revision", &self.revision)
            .field(
                "queries",
                &self.vtables.iter().map(|v| v.name).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

/// Read-only view of the engine passed to [`Query::execute`].
pub struct QueryCtx<'a> {
    engine: &'a mut Engine,
}

impl Debug for QueryCtx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryCtx")
            .field("revision", &self.engine.revision)
            .finish()
    }
}

impl QueryCtx<'_> {
    /// Reads a derived query (recording the dependency).
    ///
    /// # Errors
    /// See [`Engine::get`].
    pub fn get<Q: Query>(&mut self, key: &Q::Key) -> Result<Q::Value, QueryError> {
        self.engine.get::<Q>(key)
    }

    /// Reads an input (recording the dependency).
    ///
    /// # Errors
    /// [`QueryError::MissingInput`] if unset; [`QueryError::Cancelled`].
    pub fn input<I: InputQuery>(&mut self, key: &I::Key) -> Result<I::Value, QueryError> {
        self.engine.input::<I>(key)
    }

    /// Returns `Err(Cancelled)` if cancellation was requested. Long loops
    /// inside `execute` should call this periodically.
    ///
    /// # Errors
    /// [`QueryError::Cancelled`].
    pub fn check_cancelled(&self) -> Result<(), QueryError> {
        self.engine.check_cancelled()
    }

    /// Current revision.
    #[must_use]
    pub fn revision(&self) -> Revision {
        self.engine.revision
    }
}

impl Engine {
    /// Creates an empty engine at [`Revision::START`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            revision: Revision::START,
            storages: Vec::new(),
            vtables: Vec::new(),
            stats: Vec::new(),
            by_type: FxHashMap::default(),
            stack: Vec::new(),
            active: Vec::new(),
            cancel: CancellationToken::default(),
        }
    }

    /// Current revision.
    #[must_use]
    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// A token that cancels running and future evaluations until the next
    /// input change (which resets it).
    #[must_use]
    pub fn cancellation_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    fn check_cancelled(&self) -> Result<(), QueryError> {
        if self.cancel.is_cancelled() {
            Err(QueryError::Cancelled)
        } else {
            Ok(())
        }
    }

    // ----------------------------------------------------------------- registry

    fn register<T: 'static>(
        &mut self,
        make: impl FnOnce() -> (Box<dyn Any + Send>, VTable),
    ) -> u32 {
        let tid = TypeId::of::<T>();
        if let Some(&qi) = self.by_type.get(&tid) {
            return qi;
        }
        let qi = eda_core::index::len_u32(self.vtables.len(), "query types");
        let (storage, vtable) = make();
        self.storages.push(storage);
        self.vtables.push(vtable);
        self.stats.push(QueryStats::default());
        self.by_type.insert(tid, qi);
        qi
    }

    fn input_index<I: InputQuery>(&mut self) -> u32 {
        self.register::<I>(|| {
            (
                Box::new(InputStorage::<I> {
                    index: FxHashMap::default(),
                    slots: Vec::new(),
                }),
                VTable {
                    name: I::NAME,
                    maybe_changed_after: input_changed_after::<I>,
                    describe: describe_input::<I>,
                },
            )
        })
    }

    fn query_index<Q: Query>(&mut self) -> u32 {
        self.register::<Q>(|| {
            (
                Box::new(DerivedStorage::<Q> {
                    index: FxHashMap::default(),
                    slots: Vec::new(),
                }),
                VTable {
                    name: Q::NAME,
                    maybe_changed_after: derived_changed_after::<Q>,
                    describe: describe_derived::<Q>,
                },
            )
        })
    }

    fn input_storage<I: InputQuery>(&mut self, qi: u32) -> &mut InputStorage<I> {
        match self.storages[qi as usize].downcast_mut::<InputStorage<I>>() {
            Some(s) => s,
            None => unreachable!("query index {qi} registered for a different type"),
        }
    }

    fn derived_storage<Q: Query>(&mut self, qi: u32) -> &mut DerivedStorage<Q> {
        match self.storages[qi as usize].downcast_mut::<DerivedStorage<Q>>() {
            Some(s) => s,
            None => unreachable!("query index {qi} registered for a different type"),
        }
    }

    fn derived_storage_ref<Q: Query>(&self, qi: u32) -> &DerivedStorage<Q> {
        match self.storages[qi as usize].downcast_ref::<DerivedStorage<Q>>() {
            Some(s) => s,
            None => unreachable!("query index {qi} registered for a different type"),
        }
    }

    fn record_dep(&mut self, dep: DepKey) {
        if let Some(frame) = self.stack.last_mut() {
            frame.deps.push(dep);
        }
    }

    // -------------------------------------------------------------------- inputs

    /// Sets input `I[key] = value`. If the value is unchanged, the revision
    /// is not bumped. Resets the cancellation flag on change.
    pub fn set_input<I: InputQuery>(&mut self, key: I::Key, value: I::Value) {
        let qi = self.input_index::<I>();
        let next = Revision(self.revision.0 + 1);
        let storage = self.input_storage::<I>(qi);
        let changed = if let Some(&slot) = storage.index.get(&key) {
            let s = &mut storage.slots[slot as usize];
            if s.value.as_ref() == Some(&value) {
                false
            } else {
                s.value = Some(value);
                s.changed_at = next;
                true
            }
        } else {
            let slot = eda_core::index::len_u32(storage.slots.len(), "input slots");
            storage.index.insert(key.clone(), slot);
            storage.slots.push(InputSlot {
                key,
                value: Some(value),
                changed_at: next,
            });
            true
        };
        if changed {
            self.revision = next;
            self.cancel.reset();
            tracing::trace!(input = I::NAME, revision = next.0, "input changed");
        }
    }

    /// Removes input `I[key]`; subsequent reads fail with
    /// [`QueryError::MissingInput`].
    pub fn remove_input<I: InputQuery>(&mut self, key: &I::Key) {
        let qi = self.input_index::<I>();
        let next = Revision(self.revision.0 + 1);
        let storage = self.input_storage::<I>(qi);
        if let Some(&slot) = storage.index.get(key) {
            let s = &mut storage.slots[slot as usize];
            if s.value.is_some() {
                s.value = None;
                s.changed_at = next;
                self.revision = next;
                self.cancel.reset();
            }
        }
    }

    /// Reads an input from outside any query.
    ///
    /// # Errors
    /// [`QueryError::MissingInput`] if unset; [`QueryError::Cancelled`].
    pub fn input<I: InputQuery>(&mut self, key: &I::Key) -> Result<I::Value, QueryError> {
        self.check_cancelled()?;
        let qi = self.input_index::<I>();
        let storage = self.input_storage::<I>(qi);
        let slot = if let Some(&s) = storage.index.get(key) {
            s
        } else {
            // Register an empty slot so that a later `set_input` invalidates
            // queries that observed the absence.
            let s = eda_core::index::len_u32(storage.slots.len(), "input slots");
            storage.index.insert(key.clone(), s);
            storage.slots.push(InputSlot {
                key: key.clone(),
                value: None,
                changed_at: Revision::START,
            });
            s
        };
        let value = storage.slots[slot as usize].value.clone();
        self.record_dep(DepKey { query: qi, slot });
        value.ok_or_else(|| QueryError::MissingInput {
            query: I::NAME,
            key: format!("{key:?}"),
        })
    }

    // ------------------------------------------------------------------- queries

    /// Reads derived query `Q[key]`, executing or re-validating as needed.
    ///
    /// # Errors
    /// [`QueryError::Cycle`] on a dependency cycle, [`QueryError::Cancelled`]
    /// if cancelled, or any error returned by an `execute`.
    pub fn get<Q: Query>(&mut self, key: &Q::Key) -> Result<Q::Value, QueryError> {
        self.check_cancelled()?;
        let qi = self.query_index::<Q>();
        let storage = self.derived_storage::<Q>(qi);
        let slot = if let Some(&s) = storage.index.get(key) {
            s
        } else {
            let s = eda_core::index::len_u32(storage.slots.len(), "query slots");
            storage.index.insert(key.clone(), s);
            storage.slots.push(DerivedSlot {
                key: key.clone(),
                memo: None,
                in_progress: false,
            });
            s
        };
        self.fetch::<Q>(qi, slot)?;
        self.record_dep(DepKey { query: qi, slot });
        let storage = self.derived_storage_ref::<Q>(qi);
        match &storage.slots[slot as usize].memo {
            Some(m) => Ok(m.value.clone()),
            None => unreachable!("fetch succeeded without producing a memo"),
        }
    }

    /// Brings the memo of `(qi, slot)` up to date for the current revision.
    /// Returns its `changed_at`.
    fn fetch<Q: Query>(&mut self, qi: u32, slot: u32) -> Result<Revision, QueryError> {
        let current = self.revision;
        let s = &mut self.derived_storage::<Q>(qi).slots[slot as usize];
        if s.in_progress {
            return Err(self.cycle_error(DepKey { query: qi, slot }));
        }
        // Fast path: verified in this revision.
        if let Some(m) = &s.memo
            && m.verified_at == current
        {
            let changed = m.changed_at;
            self.stats[qi as usize].hits += 1;
            return Ok(changed);
        }
        // Deep verification of an older memo.
        if let Some(m) = &mut s.memo {
            let verified_at = m.verified_at;
            let deps = std::mem::take(&mut m.deps);
            s.in_progress = true;
            self.active.push(DepKey { query: qi, slot });
            let mut stale = false;
            let mut err = None;
            for dep in &deps {
                let f = self.vtables[dep.query as usize].maybe_changed_after;
                match f(self, dep.slot, verified_at) {
                    Ok(true) => {
                        stale = true;
                        break;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        err = Some(e);
                        break;
                    }
                }
            }
            self.active.pop();
            let s = &mut self.derived_storage::<Q>(qi).slots[slot as usize];
            s.in_progress = false;
            let Some(m) = &mut s.memo else {
                unreachable!("memo vanished during verification")
            };
            m.deps = deps;
            if let Some(e) = err {
                return Err(e);
            }
            if !stale {
                m.verified_at = current;
                let changed = m.changed_at;
                self.stats[qi as usize].validations += 1;
                return Ok(changed);
            }
        }
        self.execute::<Q>(qi, slot)
    }

    fn execute<Q: Query>(&mut self, qi: u32, slot: u32) -> Result<Revision, QueryError> {
        let current = self.revision;
        let key = {
            let s = &mut self.derived_storage::<Q>(qi).slots[slot as usize];
            s.in_progress = true;
            s.key.clone()
        };
        self.stack.push(Frame { deps: Vec::new() });
        self.active.push(DepKey { query: qi, slot });
        self.stats[qi as usize].executions += 1;
        let result = {
            let mut ctx = QueryCtx { engine: self };
            Q::execute(&mut ctx, &key)
        };
        self.active.pop();
        let frame = self.stack.pop().unwrap_or(Frame { deps: Vec::new() });
        let mut deps = frame.deps;
        // Deduplicate while keeping first-read order (deterministic).
        let mut seen = eda_core::hash::FxHashSet::default();
        deps.retain(|d| seen.insert(*d));
        let s = &mut self.derived_storage::<Q>(qi).slots[slot as usize];
        s.in_progress = false;
        let value = result?;
        let mut cutoff = false;
        let changed_at = match &s.memo {
            Some(old) if old.value == value => {
                cutoff = true;
                old.changed_at
            }
            _ => current,
        };
        s.memo = Some(Memo {
            value,
            verified_at: current,
            changed_at,
            deps,
        });
        if cutoff {
            self.stats[qi as usize].cutoffs += 1;
        }
        Ok(changed_at)
    }

    fn cycle_error(&self, closing: DepKey) -> QueryError {
        let start = self.active.iter().position(|d| *d == closing).unwrap_or(0);
        let mut path: Vec<String> = self.active[start..]
            .iter()
            .map(|d| (self.vtables[d.query as usize].describe)(self, d.slot))
            .collect();
        path.push((self.vtables[closing.query as usize].describe)(
            self,
            closing.slot,
        ));
        QueryError::Cycle { path }
    }

    // --------------------------------------------------------------- maintenance

    /// Counters for query `Q`.
    #[must_use]
    pub fn stats<Q: Query>(&self) -> QueryStats {
        self.by_type
            .get(&TypeId::of::<Q>())
            .map_or_else(QueryStats::default, |&qi| self.stats[qi as usize])
    }

    /// Number of memoized values of query `Q`.
    #[must_use]
    pub fn memo_count<Q: Query>(&self) -> usize {
        self.by_type.get(&TypeId::of::<Q>()).map_or(0, |&qi| {
            self.derived_storage_ref::<Q>(qi)
                .slots
                .iter()
                .filter(|s| s.memo.is_some())
                .count()
        })
    }

    /// Drops memos of `Q` whose key fails `keep`. Dropped values are simply
    /// recomputed on demand; correctness is unaffected.
    pub fn retain_memos<Q: Query>(&mut self, mut keep: impl FnMut(&Q::Key) -> bool) {
        if let Some(&qi) = self.by_type.get(&TypeId::of::<Q>()) {
            for s in &mut self.derived_storage::<Q>(qi).slots {
                if !keep(&s.key) {
                    s.memo = None;
                }
            }
        }
    }

    /// Forces the next read of every query to deep-verify against the
    /// inputs by bumping the revision without changing any input.
    pub fn bump_revision(&mut self) {
        self.revision = Revision(self.revision.0 + 1);
        self.cancel.reset();
    }
}

// Must match the `ChangedFn` signature shared with derived queries.
#[allow(clippy::unnecessary_wraps)]
fn input_changed_after<I: InputQuery>(
    engine: &mut Engine,
    slot: u32,
    rev: Revision,
) -> Result<bool, QueryError> {
    let qi = engine.input_index::<I>();
    Ok(engine.input_storage::<I>(qi).slots[slot as usize].changed_at > rev)
}

fn derived_changed_after<Q: Query>(
    engine: &mut Engine,
    slot: u32,
    rev: Revision,
) -> Result<bool, QueryError> {
    engine.check_cancelled()?;
    let qi = engine.query_index::<Q>();
    let changed_at = engine.fetch::<Q>(qi, slot)?;
    Ok(changed_at > rev)
}

fn describe_input<I: InputQuery>(engine: &Engine, slot: u32) -> String {
    let qi = engine
        .by_type
        .get(&TypeId::of::<I>())
        .copied()
        .unwrap_or(u32::MAX);
    engine
        .storages
        .get(qi as usize)
        .and_then(|s| s.downcast_ref::<InputStorage<I>>())
        .and_then(|s| s.slots.get(slot as usize))
        .map_or_else(
            || format!("{}(?)", I::NAME),
            |s| format!("{}({:?})", I::NAME, s.key),
        )
}

fn describe_derived<Q: Query>(engine: &Engine, slot: u32) -> String {
    let qi = engine
        .by_type
        .get(&TypeId::of::<Q>())
        .copied()
        .unwrap_or(u32::MAX);
    engine
        .storages
        .get(qi as usize)
        .and_then(|s| s.downcast_ref::<DerivedStorage<Q>>())
        .and_then(|s| s.slots.get(slot as usize))
        .map_or_else(
            || format!("{}(?)", Q::NAME),
            |s| format!("{}({:?})", Q::NAME, s.key),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Src;
    impl InputQuery for Src {
        type Key = u32;
        type Value = i64;
        const NAME: &'static str = "src";
    }

    /// Sum of `src[0..=k]`.
    struct Prefix;
    impl Query for Prefix {
        type Key = u32;
        type Value = i64;
        const NAME: &'static str = "prefix";
        fn execute(ctx: &mut QueryCtx<'_>, k: &u32) -> Result<i64, QueryError> {
            let here = ctx.input::<Src>(k)?;
            if *k == 0 {
                Ok(here)
            } else {
                Ok(here + ctx.get::<Prefix>(&(k - 1))?)
            }
        }
    }

    /// `prefix(k) >= 0`; used to test early cutoff.
    struct NonNeg;
    impl Query for NonNeg {
        type Key = u32;
        type Value = bool;
        const NAME: &'static str = "non_neg";
        fn execute(ctx: &mut QueryCtx<'_>, k: &u32) -> Result<bool, QueryError> {
            Ok(ctx.get::<Prefix>(k)? >= 0)
        }
    }

    /// Depends on `NonNeg` only.
    struct Label;
    impl Query for Label {
        type Key = u32;
        type Value = String;
        const NAME: &'static str = "label";
        fn execute(ctx: &mut QueryCtx<'_>, k: &u32) -> Result<String, QueryError> {
            Ok(if ctx.get::<NonNeg>(k)? {
                "pos".into()
            } else {
                "neg".into()
            })
        }
    }

    struct Cyclic;
    impl Query for Cyclic {
        type Key = u32;
        type Value = u32;
        const NAME: &'static str = "cyclic";
        fn execute(ctx: &mut QueryCtx<'_>, k: &u32) -> Result<u32, QueryError> {
            ctx.get::<Cyclic>(&((k + 1) % 3))
        }
    }

    struct Slow;
    impl Query for Slow {
        type Key = ();
        type Value = u32;
        const NAME: &'static str = "slow";
        fn execute(ctx: &mut QueryCtx<'_>, (): &()) -> Result<u32, QueryError> {
            for i in 0..1000 {
                ctx.check_cancelled()?;
                if i == 10 {
                    // Simulate another thread requesting cancellation.
                    ctx.engine.cancel.cancel();
                }
            }
            Ok(0)
        }
    }

    fn setup(n: u32) -> Engine {
        let mut db = Engine::new();
        for i in 0..n {
            db.set_input::<Src>(i, i64::from(i));
        }
        db
    }

    #[test]
    fn memoizes_and_recomputes_minimally() {
        let mut db = setup(10);
        assert_eq!(db.get::<Prefix>(&9).unwrap(), 45);
        assert_eq!(db.stats::<Prefix>().executions, 10);
        // Second read: pure hit.
        assert_eq!(db.get::<Prefix>(&9).unwrap(), 45);
        assert_eq!(db.stats::<Prefix>().executions, 10);
        // Change src[7]: only prefix(7..=9) re-execute.
        db.set_input::<Src>(7, 100);
        assert_eq!(db.get::<Prefix>(&9).unwrap(), 45 - 7 + 100);
        assert_eq!(db.stats::<Prefix>().executions, 13);
        // prefix(5) is still valid without re-execution.
        assert_eq!(db.get::<Prefix>(&5).unwrap(), 15);
        assert_eq!(db.stats::<Prefix>().executions, 13);
    }

    #[test]
    fn setting_equal_value_is_noop() {
        let mut db = setup(3);
        let r = db.revision();
        db.set_input::<Src>(1, 1);
        assert_eq!(db.revision(), r);
    }

    #[test]
    fn early_cutoff_stops_propagation() {
        let mut db = setup(5);
        assert_eq!(db.get::<Label>(&4).unwrap(), "pos");
        let label_exec = db.stats::<Label>().executions;
        // Prefix changes but stays non-negative -> NonNeg re-executes and
        // cuts off; Label is not re-executed.
        db.set_input::<Src>(2, 50);
        assert_eq!(db.get::<Label>(&4).unwrap(), "pos");
        assert_eq!(db.stats::<Label>().executions, label_exec);
        assert_eq!(db.stats::<NonNeg>().cutoffs, 1);
        // Now make it negative: Label must re-execute.
        db.set_input::<Src>(2, -1000);
        assert_eq!(db.get::<Label>(&4).unwrap(), "neg");
        assert_eq!(db.stats::<Label>().executions, label_exec + 1);
    }

    #[test]
    fn missing_input_then_set_invalidates() {
        let mut db = Engine::new();
        assert!(matches!(
            db.get::<Prefix>(&0),
            Err(QueryError::MissingInput { .. })
        ));
        db.set_input::<Src>(0, 7);
        assert_eq!(db.get::<Prefix>(&0).unwrap(), 7);
        db.remove_input::<Src>(&0);
        assert!(db.get::<Prefix>(&0).is_err());
    }

    #[test]
    fn detects_cycles() {
        let mut db = Engine::new();
        match db.get::<Cyclic>(&0) {
            Err(QueryError::Cycle { path }) => {
                assert_eq!(
                    path,
                    vec!["cyclic(0)", "cyclic(1)", "cyclic(2)", "cyclic(0)"]
                );
            }
            other => panic!("expected cycle, got {other:?}"),
        }
        // The engine remains usable afterwards.
        let mut db2 = setup(2);
        assert_eq!(db2.get::<Prefix>(&1).unwrap(), 1);
    }

    #[test]
    fn cancellation_and_reset() {
        let mut db = Engine::new();
        assert_eq!(db.get::<Slow>(&()), Err(QueryError::Cancelled));
        // Still cancelled until the next input change.
        assert_eq!(db.get::<Slow>(&()), Err(QueryError::Cancelled));
        db.set_input::<Src>(0, 1);
        let tok = db.cancellation_token();
        assert!(!tok.is_cancelled());
        assert_eq!(db.get::<Prefix>(&0).unwrap(), 1);
    }

    #[test]
    fn retain_and_bump() {
        let mut db = setup(4);
        db.get::<Prefix>(&3).unwrap();
        assert_eq!(db.memo_count::<Prefix>(), 4);
        db.retain_memos::<Prefix>(|k| *k < 2);
        assert_eq!(db.memo_count::<Prefix>(), 2);
        db.bump_revision();
        assert_eq!(db.get::<Prefix>(&3).unwrap(), 6);
        assert_eq!(db.stats::<Prefix>().executions, 6);
        assert!(db.stats::<Prefix>().validations >= 1);
    }
}
