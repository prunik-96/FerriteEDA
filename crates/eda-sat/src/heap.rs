//! Indexed binary max-heap of variables keyed by an external score array
//! (MiniSat's `Heap`). All operations `O(log n)`; `contains` `O(1)`.

const ABSENT: u32 = u32::MAX;

/// Max-heap of variable indices ordered by `scores[v]`.
#[derive(Debug, Default)]
pub(crate) struct VarHeap {
    heap: Vec<u32>,
    pos: Vec<u32>,
}

impl VarHeap {
    /// Makes room for variables `0..n`.
    pub(crate) fn grow(&mut self, n: usize) {
        if self.pos.len() < n {
            self.pos.resize(n, ABSENT);
        }
    }

    #[inline]
    pub(crate) fn contains(&self, v: u32) -> bool {
        self.pos.get(v as usize).is_some_and(|&p| p != ABSENT)
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    /// Inserts `v` (no-op if present).
    pub(crate) fn insert(&mut self, v: u32, scores: &[f64]) {
        self.grow(v as usize + 1);
        if self.contains(v) {
            return;
        }
        let i = self.heap.len();
        self.heap.push(v);
        self.pos[v as usize] = i as u32;
        self.sift_up(i, scores);
    }

    /// Restores the heap property after `scores[v]` increased.
    #[inline]
    pub(crate) fn increased(&mut self, v: u32, scores: &[f64]) {
        if self.contains(v) {
            self.sift_up(self.pos[v as usize] as usize, scores);
        }
    }

    /// Restores the heap property after `scores[v]` changed in any direction.
    pub(crate) fn update(&mut self, v: u32, scores: &[f64]) {
        if self.contains(v) {
            let i = self.pos[v as usize] as usize;
            self.sift_up(i, scores);
            let i = self.pos[v as usize] as usize;
            self.sift_down(i, scores);
        }
    }

    /// Removes and returns the maximum.
    pub(crate) fn pop(&mut self, scores: &[f64]) -> Option<u32> {
        let top = *self.heap.first()?;
        let last = self.heap.pop()?;
        self.pos[top as usize] = ABSENT;
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.pos[last as usize] = 0;
            self.sift_down(0, scores);
        }
        Some(top)
    }

    fn sift_up(&mut self, mut i: usize, scores: &[f64]) {
        let v = self.heap[i];
        let s = scores[v as usize];
        while i > 0 {
            let p = (i - 1) / 2;
            let pv = self.heap[p];
            if scores[pv as usize] >= s {
                break;
            }
            self.heap[i] = pv;
            self.pos[pv as usize] = i as u32;
            i = p;
        }
        self.heap[i] = v;
        self.pos[v as usize] = i as u32;
    }

    fn sift_down(&mut self, mut i: usize, scores: &[f64]) {
        let v = self.heap[i];
        let s = scores[v as usize];
        let n = self.heap.len();
        loop {
            let l = 2 * i + 1;
            if l >= n {
                break;
            }
            let r = l + 1;
            let c = if r < n && scores[self.heap[r] as usize] > scores[self.heap[l] as usize] {
                r
            } else {
                l
            };
            let cv = self.heap[c];
            if scores[cv as usize] <= s {
                break;
            }
            self.heap[i] = cv;
            self.pos[cv as usize] = i as u32;
            i = c;
        }
        self.heap[i] = v;
        self.pos[v as usize] = i as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_core::DetRng;

    #[test]
    fn heap_orders_by_score() {
        let mut rng = DetRng::seed_from_u64(7);
        let mut scores: Vec<f64> = (0..200).map(|_| rng.next_f64()).collect();
        let mut h = VarHeap::default();
        for v in 0..200 {
            h.insert(v, &scores);
        }
        scores[17] = 10.0;
        h.increased(17, &scores);
        scores[3] = -1.0;
        h.update(3, &scores);
        assert_eq!(h.pop(&scores), Some(17));
        let mut last = f64::INFINITY;
        let mut count = 1;
        while let Some(v) = h.pop(&scores) {
            assert!(scores[v as usize] <= last);
            last = scores[v as usize];
            count += 1;
        }
        assert_eq!(count, 200);
        assert!(h.is_empty() && !h.contains(17));
    }
}
