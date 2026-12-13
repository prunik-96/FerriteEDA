//! Supergates: each one's function equals the composition of its cells,
//! it is a tree within the limits, its delays are the path sums, and it is
//! not dominated by a library cell of its class.

#![allow(clippy::unwrap_used)]

use eda_core::FileId;
use eda_ir::tt;
use eda_map::cell::{
    Gate, GateInput, Library, Matcher, SupergateOptions, np_canonical, read_genlib, supergates,
};
use std::time::Instant;

fn library() -> Library {
    read_genlib(include_str!("data/cells.genlib"), FileId::from_raw(0))
        .unwrap()
        .0
}

/// Delay of every input by walking the tree from the root.
fn path_delays(lib: &Library, g: &Gate) -> [f32; 6] {
    let mut d = [f32::NEG_INFINITY; 6];
    // (node, delay accumulated from the output to the node's output).
    let mut stack = vec![(g.nodes.len() - 1, 0.0f32)];
    while let Some((n, acc)) = stack.pop() {
        let node = &g.nodes[n];
        let cell = lib.cell(node.cell);
        for (pin, f) in cell.pins.iter().zip(&node.fanins) {
            let t = acc + pin.delay() as f32;
            match *f {
                GateInput::Input(i) => d[usize::from(i)] = d[usize::from(i)].max(t),
                GateInput::Node(j) => stack.push((usize::from(j), t)),
            }
        }
    }
    d
}

fn check_gate(lib: &Library, g: &Gate, opts: &SupergateOptions) {
    let k = usize::from(g.num_inputs);
    assert!(k <= usize::from(opts.max_inputs) && g.nodes.len() >= 2);
    assert_eq!(tt::replicate(g.compose_truth(lib), k), g.truth);
    assert_eq!(
        u32::from(tt::support(g.truth)),
        (1u32 << k) - 1,
        "full support"
    );
    // A tree: every input and every non-root node is used exactly once.
    let mut input_uses = vec![0; k];
    let mut node_uses = vec![0; g.nodes.len()];
    for (i, n) in g.nodes.iter().enumerate() {
        assert_eq!(n.fanins.len(), lib.cell(n.cell).pins.len());
        for f in &n.fanins {
            match *f {
                GateInput::Input(x) => input_uses[usize::from(x)] += 1,
                GateInput::Node(j) => {
                    assert!(usize::from(j) < i);
                    node_uses[usize::from(j)] += 1;
                }
            }
        }
    }
    assert!(input_uses.iter().all(|&u| u == 1));
    assert!(node_uses[..g.nodes.len() - 1].iter().all(|&u| u == 1));
    let pd = path_delays(lib, g);
    for i in 0..k {
        assert!((pd[i] - g.delay[i]).abs() < 1e-4, "{pd:?} {:?}", g.delay);
    }
    let area: f64 = g.nodes.iter().map(|n| lib.cell(n.cell).area).sum();
    assert!((area as f32 - g.area).abs() < 1e-3);
}

#[test]
fn supergates_are_sound_compositions() {
    let lib = library();
    let opts = SupergateOptions::default();
    let t = Instant::now();
    let sg = supergates(&lib, &opts);
    let elapsed = t.elapsed();
    assert!(!sg.is_empty());
    for g in &sg {
        check_gate(&lib, g, &opts);
    }
    // Not dominated by a single cell of the same NP class.
    for (id, c) in lib.cells().iter_enumerated() {
        if c.pins.len() < 2 {
            continue;
        }
        let cg = Gate::from_cell(&lib, id).unwrap();
        let key = np_canonical(cg.truth, c.pins.len());
        for g in sg.iter().filter(|g| g.num_inputs == cg.num_inputs) {
            if np_canonical(g.truth, usize::from(g.num_inputs)) != key {
                continue;
            }
            let mut a = cg.delay;
            let mut b = g.delay;
            let k = c.pins.len();
            a[..k].sort_by(f32::total_cmp);
            b[..k].sort_by(f32::total_cmp);
            let dominated = cg.area <= g.area && (0..k).all(|i| a[i] <= b[i]);
            assert!(!dominated, "{} dominates a supergate", c.name);
        }
    }
    let m = Matcher::new(&lib, sg.clone()).unwrap();
    eprintln!(
        "supergates: {} in {elapsed:?}; matcher: {} variants of {} functions",
        sg.len(),
        m.num_matches(),
        m.num_functions()
    );
    // Deterministic.
    assert_eq!(sg, supergates(&lib, &opts));
}

#[test]
fn limits_are_respected() {
    let lib = library();
    let opts = SupergateOptions {
        max_inputs: 4,
        max_area: 5.0,
        max_per_class: 1,
        ..SupergateOptions::default()
    };
    let sg = supergates(&lib, &opts);
    assert!(!sg.is_empty());
    for g in &sg {
        check_gate(&lib, g, &opts);
        assert!(g.area <= 5.0);
    }
    let one_level = SupergateOptions {
        max_levels: 1,
        ..SupergateOptions::default()
    };
    assert!(supergates(&lib, &one_level).is_empty());
    let three = SupergateOptions {
        max_levels: 3,
        max_inputs: 4,
        max_per_class: 2,
        ..SupergateOptions::default()
    };
    let sg3 = supergates(&lib, &three);
    for g in &sg3 {
        check_gate(&lib, g, &three);
    }
    assert!(sg3.iter().any(|g| g.nodes.len() >= 3));
}

#[test]
fn cell_variants_come_before_supergate_variants() {
    // The mapper's lazy supergates rely on the split of every function's
    // variants into cells' and supergates' (ADR-022).
    let lib = library();
    let sg = supergates(&lib, &SupergateOptions::default());
    assert!(!sg.is_empty());
    let m = Matcher::new(&lib, sg).unwrap();
    let ncell = m.num_cell_gates();
    assert!(ncell > 0 && ncell < m.gates().len());
    let mut seen_sg = false;
    for g in m.gates() {
        let t = tt::replicate(g.truth, usize::from(g.num_inputs));
        let [cells, sgs] = m.lookup_split(t);
        assert_eq!(cells.end, sgs.start);
        assert_eq!(m.lookup_range(t), cells.start..sgs.end);
        assert!(!m.lookup(t).is_empty());
        for i in cells {
            assert!((m.matches()[i as usize].gate as usize) < ncell);
        }
        for i in sgs {
            assert!((m.matches()[i as usize].gate as usize) >= ncell);
            seen_sg = true;
        }
    }
    assert!(seen_sg);
}
