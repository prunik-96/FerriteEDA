//! AIGER 1.9 reader and writer (Biere, *The AIGER And-Inverter Graph (AIG)
//! Format Version 20071012* and the 1.9 extension with bad-state,
//! invariant-constraint, justice and fairness sections).
//!
//! * ASCII (`aag`): definitions may appear in any order and variable
//!   indices may be sparse; AND definitions are resolved by an iterative
//!   DFS with cycle detection.
//! * Binary (`aig`): inputs are implicit, AND gates are delta-encoded
//!   7-bit varints with `lhs > rhs0 ≥ rhs1`.
//! * Latch initial values `0`, `1` and `X` (init literal = latch literal).
//! * Symbol table (`i`, `l`, `o` names are kept; `b`, `c`, `j`, `f` names
//!   are accepted and ignored) and the comment section.
//! * Lines end in `\n`; any `\r` before it is dropped (CRLF files).
//!
//! The reader never panics on malformed input: every error is an
//! [`IrError::Parse`] with line and byte offset; declared sizes are checked
//! against [`ReadOptions::max_nodes`] before allocating.

use crate::aig::{Aig, LatchInit};
use crate::error::IrError;
use crate::lit::AigLit;
use eda_core::hash::FxHashMap;
use std::io::Write;

/// AIGER flavour.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AigerFormat {
    /// `aag`.
    Ascii,
    /// `aig`.
    Binary,
}

/// Reader limits.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ReadOptions {
    /// Maximum number of variables (`M`) accepted.
    pub max_nodes: usize,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self { max_nodes: 1 << 28 }
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    line: usize,
}

impl<'a> Cursor<'a> {
    fn err(&self, message: impl Into<String>) -> IrError {
        IrError::Parse {
            format: "AIGER",
            line: self.line,
            offset: self.pos,
            message: message.into(),
        }
    }

    fn at_end(&self) -> bool {
        self.pos >= self.data.len()
    }

    /// Next line without its `\n` and any `\r` before it (CRLF files). All
    /// of them go, not just one, so that writing what was read and reading
    /// it again gives the same text (the writer ends lines with `\n`).
    fn line(&mut self) -> Result<&'a [u8], IrError> {
        if self.at_end() {
            return Err(self.err("unexpected end of file"));
        }
        let start = self.pos;
        let end = self.data[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(self.data.len(), |i| start + i);
        self.pos = (end + 1).min(self.data.len());
        self.line += 1;
        let mut l = &self.data[start..end];
        while let [rest @ .., b'\r'] = l {
            l = rest;
        }
        Ok(l)
    }

    fn numbers(&self, line: &[u8], min: usize, max: usize) -> Result<Vec<u64>, IrError> {
        let mut out = Vec::with_capacity(max);
        for tok in line
            .split(|b| *b == b' ' || *b == b'\t')
            .filter(|t| !t.is_empty())
        {
            if out.len() == max {
                return Err(self.err(format!("expected at most {max} numbers")));
            }
            out.push(parse_u64(tok).ok_or_else(|| {
                self.err(format!("invalid number `{}`", String::from_utf8_lossy(tok)))
            })?);
        }
        if out.len() < min {
            return Err(self.err(format!(
                "expected at least {min} numbers, found {}",
                out.len()
            )));
        }
        Ok(out)
    }

    fn varint(&mut self) -> Result<u32, IrError> {
        let mut x: u64 = 0;
        let mut shift = 0u32;
        loop {
            let Some(&b) = self.data.get(self.pos) else {
                return Err(self.err("unexpected end of binary AND section"));
            };
            self.pos += 1;
            x |= u64::from(b & 0x7f) << shift;
            if x > u64::from(u32::MAX) {
                return Err(self.err("delta overflow"));
            }
            if b & 0x80 == 0 {
                return Ok(x as u32);
            }
            shift += 7;
            if shift > 28 {
                return Err(self.err("delta encoding too long"));
            }
        }
    }
}

fn parse_u64(tok: &[u8]) -> Option<u64> {
    if tok.is_empty() || tok.len() > 20 {
        return None;
    }
    let mut v: u64 = 0;
    for &c in tok {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add(u64::from(c - b'0'))?;
    }
    Some(v)
}

struct Header {
    binary: bool,
    m: u32,
    i: u32,
    l: u32,
    o: u32,
    a: u32,
    b: u32,
    c: u32,
    j: u32,
    f: u32,
}

/// Reads an AIGER file (ASCII or binary, detected from the header).
///
/// # Errors
/// [`IrError::Parse`] on malformed input.
pub fn read_aiger(data: &[u8]) -> Result<Aig, IrError> {
    read_aiger_with(data, ReadOptions::default())
}

/// Reads an AIGER file with explicit limits.
///
/// # Errors
/// [`IrError::Parse`] on malformed input or exceeded limits.
pub fn read_aiger_with(data: &[u8], opts: ReadOptions) -> Result<Aig, IrError> {
    let mut cur = Cursor {
        data,
        pos: 0,
        line: 0,
    };
    let header_line = cur.line()?;
    let (binary, rest) = if let Some(r) = header_line.strip_prefix(b"aag ") {
        (false, r)
    } else if let Some(r) = header_line.strip_prefix(b"aig ") {
        (true, r)
    } else {
        return Err(cur.err("header must start with `aag ` or `aig `"));
    };
    let nums = cur.numbers(rest, 5, 9)?;
    let to_u32 = |v: u64| u32::try_from(v).ok();
    let get = |i: usize| nums.get(i).copied().unwrap_or(0);
    let parsed: Option<Vec<u32>> = (0..9).map(|i| to_u32(get(i))).collect();
    let Some(h) = parsed else {
        return Err(cur.err("header value exceeds 32 bits"));
    };
    let h = Header {
        binary,
        m: h[0],
        i: h[1],
        l: h[2],
        o: h[3],
        a: h[4],
        b: h[5],
        c: h[6],
        j: h[7],
        f: h[8],
    };
    let defined = u64::from(h.i) + u64::from(h.l) + u64::from(h.a);
    if u64::from(h.m) < defined {
        return Err(cur.err(format!("M = {} is smaller than I + L + A = {defined}", h.m)));
    }
    if h.binary && u64::from(h.m) != defined {
        return Err(cur.err("binary AIGER requires M = I + L + A"));
    }
    if h.m as usize > opts.max_nodes || h.m > crate::lit::MAX_NODE {
        return Err(cur.err(format!("M = {} exceeds the configured limit", h.m)));
    }
    // Every ASCII definition and every listed literal occupies one line.
    let listed = u64::from(h.o) + u64::from(h.b) + u64::from(h.c) + u64::from(h.j) + u64::from(h.f);
    let min_lines = listed + if h.binary { u64::from(h.l) } else { defined };
    if min_lines > data.len() as u64 {
        return Err(cur.err("declared sizes exceed the file length"));
    }
    if h.binary {
        read_binary(&mut cur, &h)
    } else {
        read_ascii(&mut cur, &h)
    }
}

fn lit_in_range(cur: &Cursor<'_>, v: u64, m: u32) -> Result<u32, IrError> {
    if v > 2 * u64::from(m) + 1 {
        return Err(cur.err(format!("literal {v} exceeds 2·M + 1")));
    }
    Ok(v as u32)
}

fn read_lit_lines(cur: &mut Cursor<'_>, count: u32, m: u32) -> Result<Vec<u32>, IrError> {
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let line = cur.line()?;
        let n = cur.numbers(line, 1, 1)?;
        out.push(lit_in_range(cur, n[0], m)?);
    }
    Ok(out)
}

type ResolveFn<'a> =
    dyn FnMut(&mut Aig, &mut FxHashMap<u32, AigLit>, u32) -> Result<AigLit, IrError> + 'a;

struct Sections {
    outputs: Vec<u32>,
    bad: Vec<u32>,
    constraints: Vec<u32>,
    justice: Vec<Vec<u32>>,
    fairness: Vec<u32>,
}

fn read_sections(cur: &mut Cursor<'_>, h: &Header) -> Result<Sections, IrError> {
    let outputs = read_lit_lines(cur, h.o, h.m)?;
    let bad = read_lit_lines(cur, h.b, h.m)?;
    let constraints = read_lit_lines(cur, h.c, h.m)?;
    let mut sizes = Vec::with_capacity(h.j as usize);
    for _ in 0..h.j {
        let line = cur.line()?;
        let n = cur.numbers(line, 1, 1)?;
        if n[0] == 0 || n[0] > cur.data.len() as u64 {
            return Err(cur.err("invalid justice property size"));
        }
        sizes.push(n[0] as u32);
    }
    let mut justice = Vec::with_capacity(sizes.len());
    for s in sizes {
        justice.push(read_lit_lines(cur, s, h.m)?);
    }
    let fairness = read_lit_lines(cur, h.f, h.m)?;
    Ok(Sections {
        outputs,
        bad,
        constraints,
        justice,
        fairness,
    })
}

fn read_ascii(cur: &mut Cursor<'_>, h: &Header) -> Result<Aig, IrError> {
    let mut aig = Aig::new();
    // var -> literal in `aig` (sparse-safe).
    let mut map: FxHashMap<u32, AigLit> = FxHashMap::default();
    map.insert(0, AigLit::FALSE);
    let mut input_vars = Vec::with_capacity(h.i as usize);
    for _ in 0..h.i {
        let line = cur.line()?;
        let n = cur.numbers(line, 1, 1)?;
        let lit = lit_in_range(cur, n[0], h.m)?;
        if lit < 2 || lit & 1 == 1 {
            return Err(cur.err(format!("input literal {lit} must be even and non-constant")));
        }
        if map.contains_key(&(lit >> 1)) {
            return Err(cur.err(format!("variable {} defined twice", lit >> 1)));
        }
        let l = aig.add_input();
        map.insert(lit >> 1, l);
        input_vars.push(lit >> 1);
    }
    let mut latch_defs = Vec::with_capacity(h.l as usize);
    for _ in 0..h.l {
        let line = cur.line()?;
        let n = cur.numbers(line, 2, 3)?;
        let lit = lit_in_range(cur, n[0], h.m)?;
        let next = lit_in_range(cur, n[1], h.m)?;
        if lit < 2 || lit & 1 == 1 {
            return Err(cur.err(format!("latch literal {lit} must be even and non-constant")));
        }
        if map.contains_key(&(lit >> 1)) {
            return Err(cur.err(format!("variable {} defined twice", lit >> 1)));
        }
        let init = match n.get(2) {
            None | Some(0) => LatchInit::Zero,
            Some(1) => LatchInit::One,
            Some(&v) if v == u64::from(lit) => LatchInit::X,
            Some(v) => return Err(cur.err(format!("invalid latch init {v}"))),
        };
        let (id, l) = aig.add_latch(init);
        map.insert(lit >> 1, l);
        latch_defs.push((id, next));
    }
    let sections = read_sections(cur, h)?;
    let mut ands: FxHashMap<u32, (u32, u32, usize)> = FxHashMap::default();
    let mut and_order: Vec<u32> = Vec::with_capacity(h.a as usize);
    for _ in 0..h.a {
        let line = cur.line()?;
        let n = cur.numbers(line, 3, 3)?;
        let lhs = lit_in_range(cur, n[0], h.m)?;
        let r0 = lit_in_range(cur, n[1], h.m)?;
        let r1 = lit_in_range(cur, n[2], h.m)?;
        if lhs < 2 || lhs & 1 == 1 {
            return Err(cur.err(format!("AND lhs {lhs} must be even and non-constant")));
        }
        if map.contains_key(&(lhs >> 1)) || ands.contains_key(&(lhs >> 1)) {
            return Err(cur.err(format!("variable {} defined twice", lhs >> 1)));
        }
        ands.insert(lhs >> 1, (r0, r1, cur.line));
        and_order.push(lhs >> 1);
    }
    // Resolve AND definitions on demand (iterative DFS with cycle check).
    let mut resolve =
        |aig: &mut Aig, map: &mut FxHashMap<u32, AigLit>, lit: u32| -> Result<AigLit, IrError> {
            let root = lit >> 1;
            if !map.contains_key(&root) {
                let mut on_stack: FxHashMap<u32, bool> = FxHashMap::default();
                let mut stack = vec![root];
                while let Some(&v) = stack.last() {
                    if map.contains_key(&v) {
                        stack.pop();
                        continue;
                    }
                    let Some(&(r0, r1, line)) = ands.get(&v) else {
                        return Err(IrError::Parse {
                            format: "AIGER",
                            line: 0,
                            offset: 0,
                            message: format!("variable {v} is used but never defined"),
                        });
                    };
                    let expanded = on_stack.get(&v).copied().unwrap_or(false);
                    let missing: Vec<u32> = [r0 >> 1, r1 >> 1]
                        .into_iter()
                        .filter(|c| !map.contains_key(c))
                        .collect();
                    if missing.is_empty() {
                        let a = map[&(r0 >> 1)] ^ (r0 & 1 == 1);
                        let b = map[&(r1 >> 1)] ^ (r1 & 1 == 1);
                        let l = aig.and(a, b);
                        map.insert(v, l);
                        stack.pop();
                    } else if expanded {
                        return Err(IrError::Parse {
                            format: "AIGER",
                            line,
                            offset: 0,
                            message: format!("combinational cycle through variable {v}"),
                        });
                    } else {
                        on_stack.insert(v, true);
                        for c in missing {
                            if on_stack.get(&c).copied().unwrap_or(false) {
                                return Err(IrError::Parse {
                                    format: "AIGER",
                                    line,
                                    offset: 0,
                                    message: format!("combinational cycle through variable {c}"),
                                });
                            }
                            stack.push(c);
                        }
                    }
                }
            }
            Ok(map[&root] ^ (lit & 1 == 1))
        };
    // Build AND gates in file order (on-demand DFS only for gates defined
    // out of order), so that a topologically ordered file is read into the
    // same node numbering whether it is ASCII or binary.
    for &v in &and_order {
        resolve(&mut aig, &mut map, v << 1)?;
    }
    for &(id, next) in &latch_defs {
        let l = resolve(&mut aig, &mut map, next)?;
        aig.set_latch_next(id, l);
    }
    let finish = |aig: &mut Aig,
                  map: &mut FxHashMap<u32, AigLit>,
                  s: &Sections,
                  resolve: &mut ResolveFn<'_>|
     -> Result<(), IrError> {
        for &o in &s.outputs {
            let l = resolve(aig, map, o)?;
            aig.add_output(l);
        }
        for &b in &s.bad {
            let l = resolve(aig, map, b)?;
            aig.add_bad(l);
        }
        for &c in &s.constraints {
            let l = resolve(aig, map, c)?;
            aig.add_constraint(l);
        }
        for j in &s.justice {
            let mut v = Vec::with_capacity(j.len());
            for &x in j {
                v.push(resolve(aig, map, x)?);
            }
            aig.add_justice(v);
        }
        for &f in &s.fairness {
            let l = resolve(aig, map, f)?;
            aig.add_fairness(l);
        }
        Ok(())
    };
    finish(&mut aig, &mut map, &sections, &mut resolve)?;
    read_symbols(cur, &mut aig)?;
    Ok(aig)
}

fn read_binary(cur: &mut Cursor<'_>, h: &Header) -> Result<Aig, IrError> {
    let mut aig = Aig::new();
    aig.reserve(h.m as usize + 1);
    let mut map: Vec<AigLit> = Vec::with_capacity(h.m as usize + 1);
    map.push(AigLit::FALSE);
    for _ in 0..h.i {
        map.push(aig.add_input());
    }
    let mut latch_defs = Vec::with_capacity(h.l as usize);
    for k in 0..h.l {
        let line = cur.line()?;
        let n = cur.numbers(line, 1, 2)?;
        let next = lit_in_range(cur, n[0], h.m)?;
        let own = 2 * (h.i + 1 + k);
        let init = match n.get(1) {
            None | Some(0) => LatchInit::Zero,
            Some(1) => LatchInit::One,
            Some(&v) if v == u64::from(own) => LatchInit::X,
            Some(v) => return Err(cur.err(format!("invalid latch init {v}"))),
        };
        let (id, l) = aig.add_latch(init);
        map.push(l);
        latch_defs.push((id, next));
    }
    let sections = read_sections(cur, h)?;
    for k in 0..h.a {
        let lhs = 2 * (h.i + h.l + 1 + k);
        let d0 = cur.varint()?;
        let d1 = cur.varint()?;
        let Some(r0) = lhs.checked_sub(d0) else {
            return Err(cur.err("AND delta0 underflow"));
        };
        let Some(r1) = r0.checked_sub(d1) else {
            return Err(cur.err("AND delta1 underflow"));
        };
        if d0 == 0 {
            return Err(cur.err("AND requires lhs > rhs0"));
        }
        let a = map[(r0 >> 1) as usize] ^ (r0 & 1 == 1);
        let b = map[(r1 >> 1) as usize] ^ (r1 & 1 == 1);
        let l = aig.and(a, b);
        map.push(l);
    }
    let lit = |v: u32| map[(v >> 1) as usize] ^ (v & 1 == 1);
    for &(id, next) in &latch_defs {
        aig.set_latch_next(id, lit(next));
    }
    for &o in &sections.outputs {
        aig.add_output(lit(o));
    }
    for &b in &sections.bad {
        aig.add_bad(lit(b));
    }
    for &c in &sections.constraints {
        aig.add_constraint(lit(c));
    }
    for j in &sections.justice {
        aig.add_justice(j.iter().map(|&x| lit(x)).collect());
    }
    for &f in &sections.fairness {
        aig.add_fairness(lit(f));
    }
    // The AND section is binary; symbols start at the next byte.
    read_symbols(cur, &mut aig)?;
    Ok(aig)
}

fn read_symbols(cur: &mut Cursor<'_>, aig: &mut Aig) -> Result<(), IrError> {
    while !cur.at_end() {
        let line = cur.line()?;
        if line == b"c" {
            while !cur.at_end() {
                let c = cur.line()?;
                aig.add_comment(String::from_utf8_lossy(c).into_owned());
            }
            break;
        }
        if line.is_empty() {
            continue;
        }
        let kind = line[0];
        let rest = &line[1..];
        let sp = rest
            .iter()
            .position(|&b| b == b' ')
            .ok_or_else(|| cur.err("symbol line without name"))?;
        let pos = parse_u64(&rest[..sp]).ok_or_else(|| cur.err("invalid symbol position"))?;
        let name = String::from_utf8_lossy(&rest[sp + 1..]).into_owned();
        let pos = usize::try_from(pos).map_err(|_| cur.err("symbol position overflow"))?;
        match kind {
            b'i' if pos < aig.num_inputs() => {
                let n = aig.inputs()[pos];
                aig.set_node_name(n, &name);
            }
            b'l' if pos < aig.num_latches() => {
                let n = aig.latches()[pos].node;
                aig.set_node_name(n, &name);
            }
            b'o' if pos < aig.num_outputs() => {
                aig.set_output_name(crate::aig::OutputId::from_raw(pos as u32), &name);
            }
            b'b' | b'c' | b'j' | b'f' => {}
            b'i' | b'l' | b'o' => {
                return Err(cur.err(format!("symbol position {pos} out of range")));
            }
            _ => {
                return Err(cur.err(format!(
                    "invalid symbol table entry type `{}`",
                    kind as char
                )));
            }
        }
    }
    Ok(())
}

/// Names and comments are written one per line, so the reader gives them
/// back unchanged only if they hold no `\n` and do not end in `\r`.
fn check_line_text(what: &str, text: &str) -> Result<(), IrError> {
    if text.contains('\n') || text.ends_with('\r') {
        return Err(IrError::Unsupported {
            format: "AIGER",
            message: format!("{what} {text:?} holds a `\\n` or ends in `\\r`"),
        });
    }
    Ok(())
}

fn push_varint(out: &mut Vec<u8>, mut x: u32) {
    while x & !0x7f != 0 {
        out.push((x & 0x7f) as u8 | 0x80);
        x >>= 7;
    }
    out.push(x as u8);
}

/// Writes `aig` in AIGER format. ANDs reachable from sinks are written in
/// DFS order (inputs, latches, then ANDs), so the output is canonical for a
/// given graph.
///
/// # Errors
/// [`IrError::Unsupported`] if a latch has an enable or reset (call
/// [`Aig::lower_latch_controls`] first), or if a name or comment holds a
/// `\n` or ends in `\r`, which the reader could not give back unchanged;
/// [`IrError::Io`] on write failure.
pub fn write_aiger(aig: &Aig, w: &mut impl Write, format: AigerFormat) -> Result<(), IrError> {
    w.write_all(&to_aiger_bytes(aig, format)?)?;
    Ok(())
}

/// Serialises to an in-memory AIGER file. See [`write_aiger`].
///
/// # Errors
/// [`IrError::Unsupported`] for latches with enable/reset and for names or
/// comments the reader could not give back unchanged.
pub fn to_aiger_bytes(aig: &Aig, format: AigerFormat) -> Result<Vec<u8>, IrError> {
    use std::fmt::Write as _;
    for (i, l) in aig.latches().iter().enumerate() {
        if l.enable.is_some() || l.reset.is_some() {
            return Err(IrError::Unsupported {
                format: "AIGER",
                message: format!("latch {i} has an enable or reset; lower it first"),
            });
        }
    }
    let order = aig.dfs_from_sinks(false);
    let (ni, nl, na) = (
        aig.num_inputs() as u32,
        aig.num_latches() as u32,
        order.len() as u32,
    );
    let mut var = vec![0u32; aig.num_nodes()];
    for (i, &n) in aig.inputs().iter().enumerate() {
        var[n.index()] = i as u32 + 1;
    }
    for (i, l) in aig.latches().iter().enumerate() {
        var[l.node.index()] = ni + 1 + i as u32;
    }
    for (k, &n) in order.iter().enumerate() {
        var[n.index()] = ni + nl + 1 + k as u32;
    }
    let lit = |l: AigLit| 2 * var[l.node().index()] + u32::from(l.is_compl());
    let m = ni + nl + na;
    let (b, c, j, f) = (
        aig.bad().len(),
        aig.constraints().len(),
        aig.justice().len(),
        aig.fairness().len(),
    );
    let mut s = String::new();
    let tag = if format == AigerFormat::Ascii {
        "aag"
    } else {
        "aig"
    };
    let _ = write!(s, "{tag} {m} {ni} {nl} {} {na}", aig.num_outputs());
    if f > 0 {
        let _ = write!(s, " {b} {c} {j} {f}");
    } else if j > 0 {
        let _ = write!(s, " {b} {c} {j}");
    } else if c > 0 {
        let _ = write!(s, " {b} {c}");
    } else if b > 0 {
        let _ = write!(s, " {b}");
    }
    s.push('\n');
    if format == AigerFormat::Ascii {
        for i in 0..ni {
            let _ = writeln!(s, "{}", 2 * (i + 1));
        }
    }
    for (i, l) in aig.latches().iter().enumerate() {
        let own = 2 * (ni + 1 + i as u32);
        if format == AigerFormat::Ascii {
            let _ = write!(s, "{own} ");
        }
        let _ = write!(s, "{}", lit(l.next));
        match l.init {
            LatchInit::Zero => {}
            LatchInit::One => s.push_str(" 1"),
            LatchInit::X => {
                let _ = write!(s, " {own}");
            }
        }
        s.push('\n');
    }
    for &o in aig.outputs() {
        let _ = writeln!(s, "{}", lit(o));
    }
    for &x in aig.bad() {
        let _ = writeln!(s, "{}", lit(x));
    }
    for &x in aig.constraints() {
        let _ = writeln!(s, "{}", lit(x));
    }
    for jl in aig.justice() {
        let _ = writeln!(s, "{}", jl.len());
    }
    for jl in aig.justice() {
        for &x in jl {
            let _ = writeln!(s, "{}", lit(x));
        }
    }
    for &x in aig.fairness() {
        let _ = writeln!(s, "{}", lit(x));
    }
    let mut out = s.into_bytes();
    for &n in &order {
        let lhs = 2 * var[n.index()];
        let (a, b) = (lit(aig.fanin0(n)), lit(aig.fanin1(n)));
        let (r0, r1) = if a >= b { (a, b) } else { (b, a) };
        if format == AigerFormat::Ascii {
            out.extend_from_slice(format!("{lhs} {r0} {r1}\n").as_bytes());
        } else {
            push_varint(&mut out, lhs - r0);
            push_varint(&mut out, r0 - r1);
        }
    }
    let mut sym = String::new();
    for i in 0..aig.num_inputs() {
        if let Some(name) = aig.input_name(crate::aig::InputId::from_raw(i as u32)) {
            check_line_text("input name", name)?;
            let _ = writeln!(sym, "i{i} {name}");
        }
    }
    for i in 0..aig.num_latches() {
        if let Some(name) = aig.latch_name(crate::aig::LatchId::from_raw(i as u32)) {
            check_line_text("latch name", name)?;
            let _ = writeln!(sym, "l{i} {name}");
        }
    }
    for i in 0..aig.num_outputs() {
        if let Some(name) = aig.output_name(crate::aig::OutputId::from_raw(i as u32)) {
            check_line_text("output name", name)?;
            let _ = writeln!(sym, "o{i} {name}");
        }
    }
    if !aig.comments().is_empty() {
        sym.push_str("c\n");
        for c in aig.comments() {
            check_line_text("comment", c)?;
            let _ = writeln!(sym, "{c}");
        }
    }
    out.extend_from_slice(sym.as_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALF_ADDER: &str = "aag 7 2 0 2 3\n2\n4\n6\n12\n6 13 15\n12 2 4\n14 3 5\ni0 x\ni1 y\no0 s\no1 c\nc\nhalf adder\n";

    #[test]
    fn reads_reference_half_adder() {
        let g = read_aiger(HALF_ADDER.as_bytes()).unwrap();
        assert_eq!(g.num_inputs(), 2);
        assert_eq!(g.num_outputs(), 2);
        assert_eq!(g.num_ands(), 3);
        assert_eq!(g.input_name(crate::aig::InputId::from_raw(0)), Some("x"));
        assert_eq!(g.output_name(crate::aig::OutputId::from_raw(1)), Some("c"));
        assert_eq!(g.comments(), &["half adder".to_string()]);
        let tts = crate::sim::exhaustive(&g).unwrap();
        assert_eq!(tts[0].words(), &[0b0110]);
        assert_eq!(tts[1].words(), &[0b1000]);
        g.check().unwrap();
    }

    /// The writer emits only ANDs reachable from sinks (its documented
    /// contract); a dangling AND is dropped. Found by fuzzing.
    #[test]
    fn dangling_ands_are_not_written() {
        let g = read_aiger(b"aag 3 2 0 0 1\n2\n4\n6 2 4\n").unwrap();
        assert_eq!(g.num_ands(), 1);
        let bytes = to_aiger_bytes(&g, AigerFormat::Binary).unwrap();
        let back = read_aiger(&bytes).unwrap();
        assert_eq!((back.num_inputs(), back.num_ands()), (2, 0));
        let g = read_aiger(b"aag 3 2 0 1 1\n2\n4\n6\n6 2 4\n").unwrap();
        let back = read_aiger(&to_aiger_bytes(&g, AigerFormat::Binary).unwrap()).unwrap();
        assert_eq!(back.num_ands(), 1);
    }

    /// Every `\r` before a `\n` is dropped, so read → write → read gives
    /// back the same names and comments even when a line ends in several.
    /// Found by fuzzing: dropping just one lost another `\r` per cycle.
    #[test]
    fn carriage_returns_before_newlines_are_dropped() {
        let g = read_aiger(
            b"aag 1 1 0 1 0\r\n2\r\r\n2\r\ni0 a \r\r\no0 b\r\nc\r\nfoo\r\r\r\n x\ry\r\n\r\n",
        )
        .unwrap();
        assert_eq!(g.input_name(crate::aig::InputId::from_raw(0)), Some("a "));
        assert_eq!(g.output_name(crate::aig::OutputId::from_raw(0)), Some("b"));
        let comments = ["foo", " x\ry", ""].map(String::from);
        assert_eq!(g.comments(), &comments);
        for fmt in [AigerFormat::Ascii, AigerFormat::Binary] {
            let bytes = to_aiger_bytes(&g, fmt).unwrap();
            let back = read_aiger(&bytes).unwrap();
            assert_eq!(back.comments(), &comments);
            assert_eq!(to_aiger_bytes(&back, fmt).unwrap(), bytes);
        }
    }

    /// A name or comment the reader would give back changed is refused
    /// instead of being written as a different file.
    #[test]
    fn unreadable_names_and_comments_are_refused() {
        for text in ["a\nb", "a\r", "\n"] {
            let mut g = Aig::new();
            let x = g.add_named_input(text);
            g.add_output(x);
            let err = to_aiger_bytes(&g, AigerFormat::Ascii).unwrap_err();
            assert!(matches!(err, IrError::Unsupported { .. }), "{err}");
            let mut g = Aig::new();
            g.add_comment(text);
            let err = to_aiger_bytes(&g, AigerFormat::Binary).unwrap_err();
            assert!(matches!(err, IrError::Unsupported { .. }), "{err}");
        }
    }

    #[test]
    fn binary_roundtrip_with_properties() {
        let mut g = Aig::new();
        let x = g.add_named_input("x");
        let (l, q) = g.add_latch(LatchInit::X);
        let n = g.xor(x, q);
        g.set_latch_next(l, n);
        g.add_output(n);
        g.add_bad(g.find_and(x, q).unwrap_or(AigLit::FALSE));
        let xq = g.and(x, q);
        g.add_constraint(!xq);
        g.add_justice(vec![x, !q]);
        g.add_fairness(q);
        for fmt in [AigerFormat::Ascii, AigerFormat::Binary] {
            let bytes = to_aiger_bytes(&g, fmt).unwrap();
            let h = read_aiger(&bytes).unwrap();
            assert_eq!(h.num_latches(), 1);
            assert_eq!(h.latch(crate::aig::LatchId::from_raw(0)).init, LatchInit::X);
            assert_eq!(h.bad().len(), 1);
            assert_eq!(h.justice()[0].len(), 2);
            assert_eq!(h.fairness().len(), 1);
            // Fixed point.
            assert_eq!(to_aiger_bytes(&h, fmt).unwrap(), bytes);
        }
    }

    #[test]
    fn rejects_malformed() {
        for bad in [
            &b""[..],
            b"aag",
            b"aag 1 1 0 0 0\n3\n",
            b"aag 1 2 0 0 0\n2\n2\n",
            b"aag 2 1 0 1 1\n2\n4\n4 4 2\n",
            b"aag 3 0 0 1 2\n4\n4 6 1\n6 4 1\n",
            b"aig 1 0 0 0 1\n\x00\x00",
            b"aag 99999999999 0 0 0 0\n",
            b"aig 2 1 0 0 1\n\xff\xff\xff\xff\xff\xff",
        ] {
            assert!(
                read_aiger(bad).is_err(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn sparse_ascii_variables() {
        let g =
            read_aiger(b"aag 100 1 0 1 1\n200\n6\n6 200 201\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(g.outputs()[0], AigLit::FALSE);
    }
}
