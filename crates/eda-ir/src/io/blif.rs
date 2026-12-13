//! BLIF (Berkeley Logic Interchange Format) reader and writer for a single
//! flat model: `.model`, `.inputs`, `.outputs`, `.names` (SOP covers with
//! `-` don't-cares, ON- or OFF-set), `.latch` (with optional type/control,
//! init 0/1/2/3), `.end`, `#` comments and `\` line continuation.
//! Hierarchy (`.subckt`) and mapped gates (`.gate`) are reported as
//! [`IrError::Unsupported`].
//!
//! Signals may be defined in any order; definitions are resolved by an
//! iterative DFS with cycle detection.

use crate::aig::{Aig, LatchInit};
use crate::error::IrError;
use crate::lit::{AigLit, AigNode};
use eda_core::hash::{FxHashMap, FxHashSet};
use std::fmt::Write as _;

fn perr(line: usize, message: impl Into<String>) -> IrError {
    IrError::Parse {
        format: "BLIF",
        line,
        offset: 0,
        message: message.into(),
    }
}

struct Cover {
    inputs: Vec<String>,
    cubes: Vec<(Vec<u8>, bool)>,
    line: usize,
}

/// Reads a flat BLIF model.
///
/// # Errors
/// [`IrError::Parse`] on malformed input, [`IrError::Unsupported`] for
/// hierarchy or library gates.
pub fn read_blif(text: &str) -> Result<Aig, IrError> {
    // Join continuation lines and strip comments.
    let mut lines: Vec<(usize, String)> = Vec::new();
    let mut pending = String::new();
    let mut pending_line = 0;
    for (i, raw) in text.lines().enumerate() {
        let no_comment = raw.split('#').next().unwrap_or("");
        if pending.is_empty() {
            pending_line = i + 1;
        }
        if let Some(stripped) = no_comment.trim_end().strip_suffix('\\') {
            pending.push_str(stripped);
            pending.push(' ');
            continue;
        }
        pending.push_str(no_comment);
        let t = pending.trim().to_string();
        if !t.is_empty() {
            lines.push((pending_line, t));
        }
        pending.clear();
    }
    let mut model = None;
    let mut inputs: Vec<String> = Vec::new();
    let mut outputs: Vec<String> = Vec::new();
    let mut latches: Vec<(String, String, LatchInit, usize)> = Vec::new();
    let mut covers: FxHashMap<String, Cover> = FxHashMap::default();
    let mut current: Option<String> = None;
    for (ln, line) in &lines {
        let ln = *ln;
        let mut toks = line.split_whitespace();
        let Some(head) = toks.next() else { continue };
        if head.starts_with('.') {
            current = None;
            match head {
                ".model" => {
                    if model.is_some() {
                        return Err(IrError::Unsupported {
                            format: "BLIF",
                            message: "multiple models (hierarchy)".into(),
                        });
                    }
                    model = Some(toks.next().unwrap_or("top").to_string());
                }
                ".inputs" => inputs.extend(toks.map(str::to_string)),
                ".outputs" => outputs.extend(toks.map(str::to_string)),
                ".names" => {
                    let sigs: Vec<String> = toks.map(str::to_string).collect();
                    let Some((out, ins)) = sigs.split_last() else {
                        return Err(perr(ln, ".names without signals"));
                    };
                    if covers.contains_key(out) {
                        return Err(perr(ln, format!("signal `{out}` defined twice")));
                    }
                    covers.insert(
                        out.clone(),
                        Cover {
                            inputs: ins.to_vec(),
                            cubes: Vec::new(),
                            line: ln,
                        },
                    );
                    current = Some(out.clone());
                }
                ".latch" => {
                    let args: Vec<&str> = toks.collect();
                    if args.len() < 2 {
                        return Err(perr(ln, ".latch needs input and output"));
                    }
                    let init_tok = match args.len() {
                        3 => Some(args[2]),
                        5 => Some(args[4]),
                        _ => None,
                    };
                    let init = match init_tok {
                        None | Some("0") => LatchInit::Zero,
                        Some("1") => LatchInit::One,
                        Some("2" | "3") => LatchInit::X,
                        Some(t) => return Err(perr(ln, format!("invalid latch init `{t}`"))),
                    };
                    latches.push((args[0].to_string(), args[1].to_string(), init, ln));
                }
                ".end" => break,
                ".subckt" | ".gate" | ".mlatch" | ".search" => {
                    return Err(IrError::Unsupported {
                        format: "BLIF",
                        message: format!("`{head}`"),
                    });
                }
                ".clock" | ".default_input_arrival" | ".default_output_required" | ".exdc" => {}
                other => return Err(perr(ln, format!("unknown directive `{other}`"))),
            }
            continue;
        }
        let Some(cur) = &current else {
            return Err(perr(ln, "cube line outside `.names`"));
        };
        let Some(cover) = covers.get_mut(cur) else {
            return Err(perr(ln, "internal: missing cover"));
        };
        let (cube, out) = if cover.inputs.is_empty() {
            ("", head)
        } else {
            let Some(out) = toks.next() else {
                return Err(perr(ln, "cube without output value"));
            };
            (head, out)
        };
        if cube.len() != cover.inputs.len()
            || !cube.bytes().all(|c| matches!(c, b'0' | b'1' | b'-'))
        {
            return Err(perr(ln, format!("malformed cube `{cube}`")));
        }
        let value = match out {
            "1" => true,
            "0" => false,
            _ => return Err(perr(ln, format!("invalid output value `{out}`"))),
        };
        if cover.cubes.first().is_some_and(|c| c.1 != value) {
            return Err(perr(ln, "mixed ON-set and OFF-set cubes"));
        }
        cover.cubes.push((cube.as_bytes().to_vec(), value));
    }
    let mut aig = Aig::new();
    if let Some(m) = model {
        aig.set_model_name(m);
    }
    let mut sig: FxHashMap<String, AigLit> = FxHashMap::default();
    for name in &inputs {
        if sig.contains_key(name) {
            return Err(perr(0, format!("input `{name}` declared twice")));
        }
        let l = aig.add_named_input(name);
        sig.insert(name.clone(), l);
    }
    let mut latch_ids = Vec::new();
    for (_, out, init, ln) in &latches {
        if sig.contains_key(out) || covers.contains_key(out) {
            return Err(perr(*ln, format!("latch output `{out}` defined twice")));
        }
        let (id, l) = aig.add_latch(*init);
        aig.set_node_name(l.node(), out);
        sig.insert(out.clone(), l);
        latch_ids.push(id);
    }
    let resolve = |aig: &mut Aig,
                   sig: &mut FxHashMap<String, AigLit>,
                   root: &str|
     -> Result<AigLit, IrError> {
        let mut stack: Vec<(String, bool)> = vec![(root.to_string(), false)];
        let mut on_path: FxHashSet<String> = FxHashSet::default();
        while let Some((name, expanded)) = stack.pop() {
            if sig.contains_key(&name) {
                continue;
            }
            let Some(cover) = covers.get(&name) else {
                return Err(perr(
                    0,
                    format!("signal `{name}` is used but never defined"),
                ));
            };
            if expanded {
                let ins: Vec<AigLit> = cover.inputs.iter().map(|i| sig[i]).collect();
                let mut terms = Vec::with_capacity(cover.cubes.len());
                for (cube, _) in &cover.cubes {
                    let lits: Vec<AigLit> = cube
                        .iter()
                        .zip(&ins)
                        .filter_map(|(&c, &l)| match c {
                            b'1' => Some(l),
                            b'0' => Some(!l),
                            _ => None,
                        })
                        .collect();
                    terms.push(aig.and_n(&lits));
                }
                let sop = aig.or_n(&terms);
                let on_set = cover.cubes.first().is_none_or(|c| c.1);
                sig.insert(name.clone(), if on_set { sop } else { !sop });
                on_path.remove(&name);
                continue;
            }
            if !on_path.insert(name.clone()) {
                return Err(perr(
                    cover.line,
                    format!("combinational cycle through `{name}`"),
                ));
            }
            stack.push((name.clone(), true));
            for i in &cover.inputs {
                if !sig.contains_key(i) {
                    if on_path.contains(i) {
                        return Err(perr(
                            cover.line,
                            format!("combinational cycle through `{i}`"),
                        ));
                    }
                    stack.push((i.clone(), false));
                }
            }
        }
        Ok(sig[root])
    };
    for ((inp, _, _, _), id) in latches.iter().zip(&latch_ids) {
        let l = resolve(&mut aig, &mut sig, inp)?;
        aig.set_latch_next(*id, l);
    }
    for o in &outputs {
        let l = resolve(&mut aig, &mut sig, o)?;
        aig.add_named_output(o, l);
    }
    Ok(aig)
}

/// Writes `aig` as a flat BLIF model. Internal nodes are named `_n<id>`
/// (made unique against user names). Latches with enable/reset must be
/// lowered first.
///
/// # Errors
/// [`IrError::Unsupported`] for latch enables/resets.
pub fn write_blif(aig: &Aig) -> Result<String, IrError> {
    for (i, l) in aig.latches().iter().enumerate() {
        if l.enable.is_some() || l.reset.is_some() {
            return Err(IrError::Unsupported {
                format: "BLIF",
                message: format!("latch {i} has an enable or reset; lower it first"),
            });
        }
    }
    let mut used: FxHashSet<String> = FxHashSet::default();
    let mut names: FxHashMap<AigNode, String> = FxHashMap::default();
    let fresh = |base: String, used: &mut FxHashSet<String>| {
        let mut name = base.clone();
        let mut k = 1;
        while !used.insert(name.clone()) {
            name = format!("{base}_{k}");
            k += 1;
        }
        name
    };
    for (i, &n) in aig.inputs().iter().enumerate() {
        let base = aig
            .node_name(n)
            .map_or_else(|| format!("pi{i}"), str::to_string);
        names.insert(n, fresh(base, &mut used));
    }
    for (i, l) in aig.latches().iter().enumerate() {
        let base = aig
            .node_name(l.node)
            .map_or_else(|| format!("lo{i}"), str::to_string);
        names.insert(l.node, fresh(base, &mut used));
    }
    let out_names: Vec<String> = (0..aig.num_outputs())
        .map(|i| {
            let base = aig
                .output_name(crate::aig::OutputId::from_raw(i as u32))
                .map_or_else(|| format!("po{i}"), str::to_string);
            fresh(base, &mut used)
        })
        .collect();
    let order = aig.dfs_from_sinks(false);
    for &n in &order {
        names.insert(n, fresh(format!("_n{}", n.raw()), &mut used));
    }
    let const_name = fresh("_const0".to_string(), &mut used);
    names.insert(AigNode::CONST0, const_name.clone());
    let mut s = String::new();
    let _ = writeln!(s, ".model {}", aig.model_name().unwrap_or("top"));
    let _ = write!(s, ".inputs");
    for n in aig.inputs() {
        let _ = write!(s, " {}", names[n]);
    }
    let _ = write!(s, "\n.outputs");
    for o in &out_names {
        let _ = write!(s, " {o}");
    }
    s.push('\n');
    let _ = writeln!(s, ".names {const_name}");
    let lit_bit = |l: AigLit| if l.is_compl() { '0' } else { '1' };
    // Latch inputs need named signals: emit buffers.
    for (i, l) in aig.latches().iter().enumerate() {
        let li = fresh(format!("li{i}"), &mut used);
        let _ = writeln!(
            s,
            ".names {} {li}\n{} 1",
            names[&l.next.node()],
            lit_bit(l.next)
        );
        let init = match l.init {
            LatchInit::Zero => 0,
            LatchInit::One => 1,
            LatchInit::X => 3,
        };
        let _ = writeln!(s, ".latch {li} {} {init}", names[&l.node]);
    }
    for &n in &order {
        let (a, b) = (aig.fanin0(n), aig.fanin1(n));
        let _ = writeln!(
            s,
            ".names {} {} {}\n{}{} 1",
            names[&a.node()],
            names[&b.node()],
            names[&n],
            lit_bit(a),
            lit_bit(b)
        );
    }
    for (o, &l) in out_names.iter().zip(aig.outputs()) {
        let _ = writeln!(s, ".names {} {o}\n{} 1", names[&l.node()], lit_bit(l));
    }
    s.push_str(".end\n");
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_sop_and_latch() {
        let text = "# test\n.model t\n.inputs a b \\\n c\n.outputs f g\n.latch f q 1\n\
                    .names a b c f\n11- 1\n--1 1\n.names q g\n0 1\n.end\n";
        let g = read_blif(text).unwrap();
        assert_eq!(g.num_inputs(), 3);
        assert_eq!(g.num_latches(), 1);
        assert_eq!(g.model_name(), Some("t"));
        let tts = crate::sim::exhaustive(&g).unwrap();
        // f = ab + c over (a, b, c, q).
        for m in 0..16usize {
            let (a, b, c) = (m & 1 == 1, m & 2 == 2, m & 4 == 4);
            let q = m & 8 == 8;
            assert_eq!(tts[0].bit(m), (a && b) || c);
            assert_eq!(tts[1].bit(m), !q);
        }
    }

    #[test]
    fn roundtrip() {
        let mut g = Aig::new();
        let a = g.add_word_input("a", 3);
        let b = g.add_word_input("b", 3);
        let (s, c) = g.ripple_adder(&a, &b, AigLit::FALSE);
        g.add_word_output("s", &s);
        g.add_named_output("c", c);
        g.add_named_output("one", AigLit::TRUE);
        let text = write_blif(&g).unwrap();
        let h = read_blif(&text).unwrap();
        assert_eq!(
            crate::sim::exhaustive(&g).unwrap(),
            crate::sim::exhaustive(&h).unwrap()
        );
        assert_eq!(h.output_name(crate::aig::OutputId::from_raw(3)), Some("c"));
    }

    #[test]
    fn errors() {
        assert!(read_blif(".model a\n.inputs x\n.outputs y\n.names x y\n2 1\n").is_err());
        assert!(read_blif(".model a\n.outputs y\n.names y z\n1 1\n.names z y\n1 1\n").is_err());
        assert!(read_blif(".model a\n.outputs y\n.names q y\n1 1\n").is_err());
        assert!(matches!(
            read_blif(".model a\n.subckt foo\n"),
            Err(IrError::Unsupported { .. })
        ));
    }
}
