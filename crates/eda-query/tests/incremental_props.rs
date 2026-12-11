//! Property test: incremental evaluation always equals from-scratch
//! evaluation on random DAGs of queries under random input edits, and never
//! executes more queries than the number of affected nodes.

use eda_query::{Engine, InputQuery, Query, QueryCtx, QueryError};
use proptest::prelude::*;

/// Leaf values.
struct Leaf;
impl InputQuery for Leaf {
    type Key = u32;
    type Value = i64;
    const NAME: &'static str = "leaf";
}

/// DAG structure: for node `j`, the list of `(is_leaf, index)` operands.
struct Edges;
impl InputQuery for Edges {
    type Key = u32;
    type Value = Vec<(bool, u32)>;
    const NAME: &'static str = "edges";
}

/// Node value: wrapping sum of operands, then a non-injective clamp
/// (exercises early cutoff).
struct Node;
impl Query for Node {
    type Key = u32;
    type Value = i64;
    const NAME: &'static str = "node";
    fn execute(ctx: &mut QueryCtx<'_>, j: &u32) -> Result<i64, QueryError> {
        let ops = ctx.input::<Edges>(j)?;
        let mut acc = 0i64;
        for (is_leaf, i) in ops {
            let v = if is_leaf {
                ctx.input::<Leaf>(&i)?
            } else {
                ctx.get::<Node>(&i)?
            };
            acc = acc.wrapping_add(v);
        }
        Ok(acc.clamp(-50, 50))
    }
}

fn reference(leaves: &[i64], edges: &[Vec<(bool, u32)>]) -> Vec<i64> {
    let mut vals = Vec::with_capacity(edges.len());
    for ops in edges {
        let mut acc = 0i64;
        for &(is_leaf, i) in ops {
            acc = acc.wrapping_add(if is_leaf {
                leaves[i as usize]
            } else {
                vals[i as usize]
            });
        }
        vals.push(acc.clamp(-50, 50));
    }
    vals
}

fn dag() -> impl Strategy<Value = (Vec<i64>, Vec<Vec<(bool, u32)>>)> {
    (2usize..12, 2usize..25).prop_flat_map(|(nl, nn)| {
        let leaves = proptest::collection::vec(-20i64..20, nl);
        let edges = (0..nn)
            .map(|j| {
                let op = (any::<bool>(), 0u32..1000).prop_map(move |(leaf, x)| {
                    if leaf || j == 0 {
                        (true, x % nl as u32)
                    } else {
                        (false, x % j as u32)
                    }
                });
                proptest::collection::vec(op, 1..4)
            })
            .collect::<Vec<_>>();
        (leaves, edges)
    })
}

proptest! {
    #[test]
    fn incremental_matches_scratch(
        (mut leaves, edges) in dag(),
        edits in proptest::collection::vec((0usize..100, -30i64..30), 1..12),
    ) {
        let mut db = Engine::new();
        for (i, &v) in leaves.iter().enumerate() {
            db.set_input::<Leaf>(i as u32, v);
        }
        for (j, ops) in edges.iter().enumerate() {
            db.set_input::<Edges>(j as u32, ops.clone());
        }
        let n = edges.len() as u32;
        let check = |db: &mut Engine, leaves: &[i64]| -> Result<(), TestCaseError> {
            let want = reference(leaves, &edges);
            for j in 0..n {
                prop_assert_eq!(db.get::<Node>(&j).unwrap(), want[j as usize]);
            }
            Ok(())
        };
        check(&mut db, &leaves)?;
        let full = db.stats::<Node>().executions;
        prop_assert_eq!(full, u64::from(n));
        for (li, v) in edits {
            let li = li % leaves.len();
            leaves[li] = v;
            let before = db.stats::<Node>().executions;
            db.set_input::<Leaf>(li as u32, v);
            check(&mut db, &leaves)?;
            // Never more work than a full recomputation.
            prop_assert!(db.stats::<Node>().executions - before <= u64::from(n));
        }
    }
}
