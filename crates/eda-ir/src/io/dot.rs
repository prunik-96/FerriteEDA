//! Graphviz DOT export with optional critical-path highlighting.

use crate::aig::Aig;
use crate::lit::AigNode;
use eda_core::hash::FxHashSet;
use std::fmt::Write as _;

/// DOT rendering options.
#[derive(Clone, Debug, Default)]
pub struct DotOptions {
    /// Nodes to highlight (e.g. [`crate::analysis::critical_path`]); edges
    /// between consecutive highlighted nodes are drawn bold red.
    pub highlight: Vec<AigNode>,
    /// Print levels inside AND nodes.
    pub show_levels: bool,
}

/// Renders the graph reachable from the sinks as DOT. Complemented edges
/// are dashed; inputs are triangles, latches boxes, outputs inverted
/// triangles. Ranks follow levels, so the drawing flows bottom-up.
#[must_use]
pub fn to_dot(aig: &Aig, opts: &DotOptions) -> String {
    let hl: FxHashSet<AigNode> = opts.highlight.iter().copied().collect();
    let hl_edges: FxHashSet<(AigNode, AigNode)> =
        opts.highlight.windows(2).map(|w| (w[0], w[1])).collect();
    let order = aig.dfs_from_sinks(false);
    let mut s = String::from("digraph aig {\n  rankdir=BT;\n  node [fontname=\"Helvetica\"];\n");
    let color = |n: AigNode| {
        if hl.contains(&n) {
            ", color=red, penwidth=2"
        } else {
            ""
        }
    };
    let label = |n: AigNode| {
        aig.node_name(n)
            .map_or_else(|| format!("n{}", n.raw()), str::to_string)
    };
    let _ = writeln!(s, "  n0 [label=\"0\", shape=plaintext];");
    for &n in aig.inputs() {
        let _ = writeln!(
            s,
            "  n{} [label=\"{}\", shape=triangle{}];",
            n.raw(),
            label(n),
            color(n)
        );
    }
    for l in aig.latches() {
        let _ = writeln!(
            s,
            "  n{} [label=\"{}\", shape=box{}];",
            l.node.raw(),
            label(l.node),
            color(l.node)
        );
    }
    for &n in &order {
        let lbl = if opts.show_levels {
            format!("{}\\nL{}", n.raw(), aig.level(n))
        } else {
            format!("{}", n.raw())
        };
        let _ = writeln!(
            s,
            "  n{} [label=\"{lbl}\", shape=circle{}];",
            n.raw(),
            color(n)
        );
    }
    let edge_style = |from: AigNode, to: AigNode, compl: bool| {
        let mut st = String::new();
        if compl {
            st.push_str("style=dashed");
        }
        if hl_edges.contains(&(from, to)) {
            if !st.is_empty() {
                st.push_str(", ");
            }
            st.push_str("color=red, penwidth=2");
        }
        st
    };
    for &n in &order {
        for f in [aig.fanin0(n), aig.fanin1(n)] {
            let st = edge_style(f.node(), n, f.is_compl());
            let _ = writeln!(s, "  n{} -> n{} [{st}];", f.node().raw(), n.raw());
        }
    }
    for (i, &o) in aig.outputs().iter().enumerate() {
        let name = aig
            .output_name(crate::aig::OutputId::from_raw(i as u32))
            .map_or_else(|| format!("po{i}"), str::to_string);
        let _ = writeln!(s, "  po{i} [label=\"{name}\", shape=invtriangle];");
        let st = if o.is_compl() { "style=dashed" } else { "" };
        let _ = writeln!(s, "  n{} -> po{i} [{st}];", o.node().raw());
    }
    for (i, l) in aig.latches().iter().enumerate() {
        let st = if l.next.is_compl() {
            "style=dashed, "
        } else {
            ""
        };
        let _ = writeln!(
            s,
            "  n{} -> n{} [{st}constraint=false, color=blue];",
            l.next.node().raw(),
            l.node.raw()
        );
        let _ = i;
    }
    s.push_str("}\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{DelayModel, analyze_timing, critical_path};

    #[test]
    fn dot_contains_highlight() {
        let mut g = Aig::new();
        let a = g.add_named_input("a");
        let b = g.add_input();
        let c = g.add_input();
        let x = g.and(a, !b);
        let y = g.and(x, c);
        g.add_named_output("y", y);
        let t = analyze_timing(&g, &DelayModel::Unit, None);
        let cp = critical_path(&g, &t).unwrap();
        let dot = to_dot(
            &g,
            &DotOptions {
                highlight: cp.nodes.clone(),
                show_levels: true,
            },
        );
        assert!(dot.starts_with("digraph"));
        assert!(dot.contains("label=\"a\""));
        assert!(dot.contains("style=dashed"));
        assert!(dot.contains(&format!(
            "n{} -> n{} [color=red, penwidth=2]",
            x.node().raw(),
            y.node().raw()
        )));
        assert!(dot.contains("po0 [label=\"y\""));
    }
}
