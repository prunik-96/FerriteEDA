//! Deterministic parallel reductions.
//!
//! Rayon's `reduce` combines partial results in an order that depends on
//! work stealing, which makes floating-point sums vary with the thread
//! count. The helpers here split the input into **fixed-size chunks**
//! (independent of the number of threads), compute one partial result per
//! chunk in parallel, and then combine the partials **sequentially in chunk
//! order** (or by a fixed pairwise tree). The result is therefore
//! bit-identical for 1 thread and for N threads (principle 4).

use rayon::prelude::*;

/// Default chunk length for deterministic reductions.
pub const DEFAULT_CHUNK: usize = 4096;

/// Maps fixed-size chunks of `items` in parallel and folds the per-chunk
/// results left-to-right in chunk order.
///
/// `map_chunk(chunk_index, chunk)` must be a pure function.
pub fn chunked_map_fold<T, P, A>(
    items: &[T],
    chunk: usize,
    map_chunk: impl Fn(usize, &[T]) -> P + Sync + Send,
    init: A,
    mut fold: impl FnMut(A, P) -> A,
) -> A
where
    T: Sync,
    P: Send,
{
    let chunk = chunk.max(1);
    let partials: Vec<P> = items
        .par_chunks(chunk)
        .enumerate()
        .map(|(i, c)| map_chunk(i, c))
        .collect();
    let mut acc = init;
    for p in partials {
        acc = fold(acc, p);
    }
    acc
}

/// Deterministic parallel sum of `f(x)` over `items`.
///
/// Partial sums over fixed chunks are combined by a fixed pairwise tree,
/// which is both thread-count independent and more accurate than a plain
/// left fold.
pub fn det_sum<T: Sync>(items: &[T], f: impl Fn(&T) -> f64 + Sync + Send) -> f64 {
    let partials: Vec<f64> = items
        .par_chunks(DEFAULT_CHUNK)
        .map(|c| c.iter().map(&f).sum::<f64>())
        .collect();
    pairwise_sum(&partials)
}

/// Sequential pairwise (cascade) summation with a fixed tree shape.
#[must_use]
pub fn pairwise_sum(xs: &[f64]) -> f64 {
    match xs.len() {
        0 => 0.0,
        1 => xs[0],
        n => {
            let (a, b) = xs.split_at(n / 2);
            pairwise_sum(a) + pairwise_sum(b)
        }
    }
}

/// Deterministic parallel maximum of `key(x)` under `f64::total_cmp`;
/// ties are broken towards the smallest index. Returns `(index, key)`.
pub fn det_argmax<T: Sync>(
    items: &[T],
    key: impl Fn(&T) -> f64 + Sync + Send,
) -> Option<(usize, f64)> {
    items
        .par_iter()
        .enumerate()
        .map(|(i, x)| (i, key(x)))
        .reduce_with(|a, b| match a.1.total_cmp(&b.1) {
            std::cmp::Ordering::Less => b,
            std::cmp::Ordering::Greater => a,
            std::cmp::Ordering::Equal => {
                if a.0 <= b.0 {
                    a
                } else {
                    b
                }
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn det_sum_is_thread_count_independent() {
        let xs: Vec<f64> = (0..100_000).map(|i| 1.0 / f64::from(i + 1)).collect();
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let four = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let a = one.install(|| det_sum(&xs, |&x| x));
        let b = four.install(|| det_sum(&xs, |&x| x));
        assert_eq!(a.to_bits(), b.to_bits());
    }

    #[test]
    fn chunked_fold_order() {
        let xs: Vec<u32> = (0..10).collect();
        let order = chunked_map_fold(
            &xs,
            3,
            |i, c| (i, c.to_vec()),
            Vec::new(),
            |mut acc, p| {
                acc.push(p.0);
                acc
            },
        );
        assert_eq!(order, vec![0, 1, 2, 3]);
    }

    #[test]
    fn argmax_ties_to_smallest_index() {
        let xs = [1.0, 3.0, 2.0, 3.0];
        assert_eq!(det_argmax(&xs, |&x| x), Some((1, 3.0)));
        assert_eq!(det_argmax::<f64>(&[], |&x| x), None);
    }

    #[test]
    fn pairwise() {
        assert_eq!(pairwise_sum(&[]), 0.0);
        assert_eq!(pairwise_sum(&[1.0, 2.0, 3.0]), 6.0);
    }
}
