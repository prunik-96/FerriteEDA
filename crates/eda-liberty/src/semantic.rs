//! Semantic layer: syntax tree → [`Library`] with normalised units.
//!
//! Visits the fixed nesting library → cell → pin → timing/internal_power →
//! table with loops (no recursion over the input's nesting depth). Time
//! O(n) in the input size plus O(cells · pins²) for name resolution.

use crate::error::LibertyError;
use crate::expr::{BoolExpr, parse_with};
use crate::lut::{Lut, TableVariable};
use crate::model::{
    Cell, ClearPresetValue, ClockEdge, InternalPower, LeakageState, Library, LibraryUnits, Pin,
    PinDirection, Sequential, SequentialKind, Statetable, TimingArc, TimingSense, TimingType,
};
use crate::syntax::{Ast, Attr, Range, Value};
use eda_core::hash::FxHashMap;
use eda_core::{Ff, IndexVec, Mw, Ps, Volt};

type Res<T> = Result<T, LibertyError>;

/// Library-level variable of a table template.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Var {
    Transition,
    Load,
    Constrained,
}

#[derive(Clone, Debug)]
struct Template {
    vars: Vec<Option<Var>>,
    /// Unscaled indices from the template.
    index: [Option<Vec<f64>>; 2],
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum TableKind {
    Delay,
    Power,
}

struct Ctx<'a, 'b> {
    ast: &'b Ast<'a>,
    units: LibraryUnits,
    templates: FxHashMap<&'a str, Template>,
    default_input_cap: f64,
    default_output_cap: f64,
    default_inout_cap: f64,
    default_leakage: f64,
    default_max_transition: Option<f64>,
}

fn semantic(ast: &Ast<'_>, r: Range, message: impl Into<String>) -> LibertyError {
    LibertyError::Semantic {
        message: message.into(),
        span: ast.span(r),
    }
}

fn unsupported(ast: &Ast<'_>, r: Range, message: impl Into<String>) -> LibertyError {
    LibertyError::Unsupported {
        message: message.into(),
        span: ast.span(r),
    }
}

fn first_value(ast: &Ast<'_>, a: &Attr) -> Res<Value> {
    ast.attr_values(a).first().copied().ok_or_else(|| {
        semantic(
            ast,
            a.range,
            format!("attribute `{}` has no value", ast.attr_name(a)),
        )
    })
}

/// Parses a finite number (Rust `f64` syntax, which covers Liberty's).
fn number_at(ast: &Ast<'_>, r: Range) -> Res<f64> {
    let s = ast.str(r).trim();
    match s.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(LibertyError::Number {
            text: s.to_owned(),
            span: ast.span(r),
        }),
    }
}

fn attr_number(ast: &Ast<'_>, a: &Attr) -> Res<f64> {
    number_at(ast, first_value(ast, a)?.range)
}

fn attr_bool(ast: &Ast<'_>, a: &Attr) -> Res<bool> {
    let v = first_value(ast, a)?;
    match ast.str(v.range).trim() {
        s if s.eq_ignore_ascii_case("true") => Ok(true),
        s if s.eq_ignore_ascii_case("false") => Ok(false),
        s => Err(semantic(
            ast,
            v.range,
            format!("expected `true` or `false`, found `{s}`"),
        )),
    }
}

/// Numbers in the values of a complex attribute, separated by commas,
/// blanks or line continuations.
fn number_list(ast: &Ast<'_>, values: &[Value], out: &mut Vec<f64>) -> Res<()> {
    for v in values {
        let s = ast.str(v.range);
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            while i < b.len() && matches!(b[i], b',' | b' ' | b'\t' | b'\n' | b'\r' | b'\\') {
                i += 1;
            }
            let st = i;
            while i < b.len() && !matches!(b[i], b',' | b' ' | b'\t' | b'\n' | b'\r' | b'\\') {
                i += 1;
            }
            if i > st {
                out.push(number_at(
                    ast,
                    Range {
                        start: v.range.start + st as u32,
                        end: v.range.start + i as u32,
                    },
                )?);
            }
        }
    }
    Ok(())
}

/// Splits a unit such as `100ps` into `(100, "ps")`.
fn split_unit(s: &str) -> Option<(f64, &str)> {
    let s = s.trim();
    let k = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(k);
    let n = if num.is_empty() {
        1.0
    } else {
        num.parse::<f64>().ok()?
    };
    (n > 0.0 && n.is_finite()).then_some((n, unit.trim()))
}

fn unit_factor(unit: &str, table: &[(&str, f64)]) -> Option<f64> {
    table
        .iter()
        .find(|(u, _)| u.eq_ignore_ascii_case(unit))
        .map(|&(_, f)| f)
}

const TIME: &[(&str, f64)] = &[
    ("fs", 1e-3),
    ("ps", 1.0),
    ("ns", 1e3),
    ("us", 1e6),
    ("ms", 1e9),
    ("s", 1e12),
];
const CAP: &[(&str, f64)] = &[("ff", 1.0), ("pf", 1e3), ("nf", 1e6), ("uf", 1e9)];
const POWER: &[(&str, f64)] = &[
    ("fw", 1e-12),
    ("pw", 1e-9),
    ("nw", 1e-6),
    ("uw", 1e-3),
    ("mw", 1.0),
    ("w", 1e3),
];
const VOLT: &[(&str, f64)] = &[("uv", 1e-6), ("mv", 1e-3), ("v", 1.0), ("kv", 1e3)];
const CURRENT: &[(&str, f64)] = &[("na", 1e-6), ("ua", 1e-3), ("ma", 1.0), ("a", 1e3)];
const RES: &[(&str, f64)] = &[("ohm", 1e-3), ("kohm", 1.0), ("mohm", 1e3)];

fn unit_attr(ast: &Ast<'_>, a: &Attr, table: &[(&str, f64)]) -> Res<f64> {
    let v = first_value(ast, a)?;
    let text = ast.str(v.range);
    split_unit(text)
        .and_then(|(n, u)| unit_factor(u, table).map(|f| n * f))
        .ok_or_else(|| LibertyError::Unit {
            attribute: ast.attr_name(a).to_owned(),
            value: text.to_owned(),
            span: ast.span(v.range),
        })
}

/// `capacitive_load_unit (1, pf)`.
fn cap_unit(ast: &Ast<'_>, a: &Attr) -> Res<f64> {
    let vals = ast.attr_values(a);
    let bad = |r: Range| LibertyError::Unit {
        attribute: "capacitive_load_unit".into(),
        value: ast.str(r).to_owned(),
        span: ast.span(r),
    };
    match vals {
        [n, u] => {
            let num = number_at(ast, n.range).map_err(|_| bad(n.range))?;
            let f = unit_factor(ast.str(u.range).trim(), CAP).ok_or_else(|| bad(u.range))?;
            if num > 0.0 {
                Ok(num * f)
            } else {
                Err(bad(n.range))
            }
        }
        _ => Err(bad(a.range)),
    }
}

fn table_var(name: &str) -> Option<Var> {
    match name {
        "input_net_transition" | "input_transition_time" | "related_pin_transition" => {
            Some(Var::Transition)
        }
        "total_output_net_capacitance"
        | "related_out_total_output_net_capacitance"
        | "equal_or_opposite_output_net_capacitance" => Some(Var::Load),
        "constrained_pin_transition" => Some(Var::Constrained),
        _ => None,
    }
}

/// Builds the library from the syntax tree.
pub(crate) fn build(ast: &Ast<'_>) -> Res<Library> {
    if let Some(a) = ast.group_attrs(0).first() {
        return Err(semantic(
            ast,
            a.range,
            "attribute outside the `library` group",
        ));
    }
    let top = ast.group_children(0);
    let Some(&lib) = top.first() else {
        return Err(semantic(
            ast,
            Range { start: 0, end: 0 },
            "no `library` group",
        ));
    };
    if ast.group_name(lib) != "library" {
        return Err(semantic(
            ast,
            ast.group(lib).name,
            format!(
                "expected a `library` group, found `{}`",
                ast.group_name(lib)
            ),
        ));
    }
    if let Some(&second) = top.get(1) {
        return Err(unsupported(
            ast,
            ast.group(second).name,
            "more than one top-level group",
        ));
    }
    let name = ast
        .group_args(lib)
        .first()
        .map(|v| ast.str(v.range).to_owned())
        .ok_or_else(|| semantic(ast, ast.group(lib).name, "the library has no name"))?;
    let mut units = LibraryUnits {
        time_ps: 1e3,
        capacitance_ff: 1e3,
        leakage_mw: 1e-3,
        voltage_v: 1.0,
        current_ma: 1.0,
        resistance_kohm: 1.0,
        energy_fj: 0.0,
    };
    let (mut nom_v, mut nom_t, mut nom_p) = (0.0, 0.0, 0.0);
    let mut ctx_defaults = [0.0f64; 4];
    let mut default_max_transition = None;
    for a in ast.group_attrs(lib) {
        match ast.attr_name(a) {
            "time_unit" => units.time_ps = unit_attr(ast, a, TIME)?,
            "capacitive_load_unit" => units.capacitance_ff = cap_unit(ast, a)?,
            "leakage_power_unit" => units.leakage_mw = unit_attr(ast, a, POWER)?,
            "voltage_unit" => units.voltage_v = unit_attr(ast, a, VOLT)?,
            "current_unit" => units.current_ma = unit_attr(ast, a, CURRENT)?,
            "pulling_resistance_unit" => units.resistance_kohm = unit_attr(ast, a, RES)?,
            "nom_voltage" => nom_v = attr_number(ast, a)?,
            "nom_temperature" => nom_t = attr_number(ast, a)?,
            "nom_process" => nom_p = attr_number(ast, a)?,
            "default_input_pin_cap" => ctx_defaults[0] = attr_number(ast, a)?,
            "default_output_pin_cap" => ctx_defaults[1] = attr_number(ast, a)?,
            "default_inout_pin_cap" => ctx_defaults[2] = attr_number(ast, a)?,
            "default_cell_leakage_power" => ctx_defaults[3] = attr_number(ast, a)?,
            "default_max_transition" => default_max_transition = Some(attr_number(ast, a)?),
            _ => {}
        }
    }
    units.energy_fj = units.voltage_v * units.voltage_v * units.capacitance_ff;
    let mut ctx = Ctx {
        ast,
        units,
        templates: FxHashMap::default(),
        default_input_cap: ctx_defaults[0],
        default_output_cap: ctx_defaults[1],
        default_inout_cap: ctx_defaults[2],
        default_leakage: ctx_defaults[3],
        default_max_transition,
    };
    for &g in ast.group_children(lib) {
        if matches!(
            ast.group_name(g),
            "lu_table_template" | "power_lut_template"
        ) {
            let Some(n) = ast.group_args(g).first() else {
                return Err(semantic(ast, ast.group(g).name, "template without a name"));
            };
            let t = ctx.template(g)?;
            ctx.templates.insert(ast.str(n.range), t);
        }
    }
    let mut cells = IndexVec::new();
    for &g in ast.group_children(lib) {
        if ast.group_name(g) == "cell" {
            cells.push(ctx.cell(g)?);
        }
    }
    Ok(Library {
        name,
        cells,
        nom_voltage: Volt(nom_v * units.voltage_v),
        nom_temperature: nom_t,
        nom_process: nom_p,
        units,
        default_max_transition: default_max_transition.map(|t| Ps(t * units.time_ps)),
    })
}

/// A pin declaration found in a cell, before reordering.
struct Decl<'a> {
    group: u32,
    name: &'a str,
    name_range: Range,
    direction: PinDirection,
}

/// Name resolution for the expressions of one cell.
struct Names<'a> {
    pins: Vec<&'a str>,
    /// `(name, state index, negated)`.
    states: Vec<(&'a str, u32, bool)>,
}

impl Names<'_> {
    fn resolve(&self, n: &str) -> Option<(u32, bool)> {
        if let Some(i) = self.pins.iter().position(|&p| p == n) {
            return Some((i as u32, false));
        }
        self.states
            .iter()
            .find(|s| s.0 == n)
            .map(|&(_, k, neg)| (self.pins.len() as u32 + k, neg))
    }
}

impl<'a> Ctx<'a, '_> {
    fn template(&self, g: u32) -> Res<Template> {
        let ast = self.ast;
        let mut vars: Vec<Option<Var>> = Vec::new();
        let mut index: [Option<Vec<f64>>; 2] = [None, None];
        for a in ast.group_attrs(g) {
            let name = ast.attr_name(a);
            let slot = match name {
                "variable_1" => 0,
                "variable_2" => 1,
                "variable_3" => 2,
                "index_1" | "index_2" => {
                    let mut v = Vec::new();
                    number_list(ast, ast.attr_values(a), &mut v)?;
                    index[usize::from(name == "index_2")] = Some(v);
                    continue;
                }
                _ => continue,
            };
            if vars.len() <= slot {
                vars.resize(slot + 1, None);
            }
            vars[slot] = table_var(ast.str(first_value(ast, a)?.range).trim());
        }
        Ok(Template { vars, index })
    }

    /// Reads a table group (`cell_rise ("tmpl") { index_1; values }`).
    /// `Ok(None)`: a power table this model does not represent (three
    /// variables or a variable other than transition/load); for timing
    /// tables those are errors.
    fn table(&self, g: u32, kind: TableKind) -> Res<Option<Lut>> {
        let ast = self.ast;
        let gname = ast.group(g).name;
        let scalar = Template {
            vars: Vec::new(),
            index: [None, None],
        };
        let tmpl = match ast.group_args(g).first() {
            None => &scalar,
            Some(v) if ast.str(v.range) == "scalar" => &scalar,
            Some(v) => self.templates.get(ast.str(v.range)).ok_or_else(|| {
                semantic(
                    ast,
                    v.range,
                    format!("unknown table template `{}`", ast.str(v.range)),
                )
            })?,
        };
        let skip_or = |msg: &str| -> Res<Option<Lut>> {
            if kind == TableKind::Power {
                Ok(None)
            } else {
                Err(unsupported(ast, gname, msg))
            }
        };
        let used = tmpl.vars.iter().filter(|v| v.is_some()).count();
        if tmpl.vars.len() > 2 || used != tmpl.vars.len() {
            return skip_or("table with more than two variables or an unknown variable");
        }
        let mut idx: [Option<Vec<f64>>; 2] = [tmpl.index[0].clone(), tmpl.index[1].clone()];
        let mut values = Vec::new();
        let mut values_range = gname;
        for a in ast.group_attrs(g) {
            match ast.attr_name(a) {
                "index_1" | "index_2" => {
                    let mut v = Vec::new();
                    number_list(ast, ast.attr_values(a), &mut v)?;
                    idx[usize::from(ast.attr_name(a) == "index_2")] = Some(v);
                }
                "index_3" => return skip_or("three-dimensional table"),
                "values" => {
                    values.clear();
                    number_list(ast, ast.attr_values(a), &mut values)?;
                    values_range = a.range;
                }
                _ => {}
            }
        }
        let mut raw: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
        let mut vars = [None, None];
        for k in 0..tmpl.vars.len() {
            vars[k] = tmpl.vars[k];
            raw[k] = idx[k]
                .take()
                .ok_or_else(|| semantic(ast, gname, format!("table has no `index_{}`", k + 1)))?;
        }
        let scale_of = |v: Option<Var>| match v {
            Some(Var::Load) => self.units.capacitance_ff,
            _ => self.units.time_ps,
        };
        for k in 0..2 {
            let s = scale_of(vars[k]);
            for x in &mut raw[k] {
                *x *= s;
            }
            if raw[k].windows(2).any(|w| w[0] >= w[1]) {
                return Err(semantic(
                    ast,
                    gname,
                    format!("`index_{}` is not strictly increasing", k + 1),
                ));
            }
        }
        let (n1, n2) = (raw[0].len().max(1), raw[1].len().max(1));
        if values.len() != n1 * n2 {
            return Err(semantic(
                ast,
                values_range,
                format!(
                    "table has {} values, its indices need {}",
                    values.len(),
                    n1 * n2
                ),
            ));
        }
        let vscale = match kind {
            TableKind::Delay => self.units.time_ps,
            TableKind::Power => self.units.energy_fj,
        };
        for v in &mut values {
            *v *= vscale;
        }
        let slot = |v: Option<Var>| match v {
            None => None,
            Some(Var::Transition) => Some(0),
            Some(Var::Load | Var::Constrained) => Some(1),
        };
        let (s1, s2) = (slot(vars[0]), slot(vars[1]));
        if s1.is_some() && s1 == s2 {
            return skip_or("both table variables measure the same quantity");
        }
        let tv = |v: Option<Var>| match v {
            None => TableVariable::None,
            Some(Var::Transition) => TableVariable::InputTransition,
            Some(Var::Load) => TableVariable::OutputLoad,
            Some(Var::Constrained) => TableVariable::ConstrainedTransition,
        };
        let [r1, r2] = raw;
        let lut = if s1 == Some(1) {
            // Transpose: variable_1 is the load (or constrained transition).
            let mut t = vec![0.0; values.len()];
            for i in 0..n1 {
                for j in 0..n2 {
                    t[j * n1 + i] = values[i * n2 + j];
                }
            }
            Lut {
                index_1: r2,
                index_2: r1,
                values: t,
                variables: [tv(vars[1]), tv(vars[0])],
            }
        } else if s2 == Some(0) {
            Lut {
                index_1: r2,
                index_2: r1,
                values,
                variables: [tv(vars[1]), tv(vars[0])],
            }
        } else {
            Lut {
                index_1: r1,
                index_2: r2,
                values,
                variables: [tv(vars[0]), tv(vars[1])],
            }
        };
        Ok(Some(lut))
    }

    fn expr(&self, cell: &str, v: Value, names: &Names<'_>) -> Res<BoolExpr> {
        let ast = self.ast;
        let text = ast.str(v.range);
        parse_with(text, &mut |n| names.resolve(n)).map_err(|e| {
            let span = ast.span(Range {
                start: v.range.start + e.start,
                end: v.range.start + e.end,
            });
            match e.unknown_name {
                Some(pin) => LibertyError::UnknownPin {
                    cell: cell.to_owned(),
                    pin,
                    span,
                },
                None => LibertyError::Expression {
                    message: e.message,
                    span,
                },
            }
        })
    }

    /// Resolves a space-separated pin list (`related_pin : "A B"`).
    fn pin_list(&self, cell: &str, v: Value, names: &Names<'_>) -> Res<Vec<u32>> {
        let ast = self.ast;
        let text = ast.str(v.range);
        let mut out = Vec::new();
        let mut off = 0usize;
        for part in text.split(|c: char| c.is_ascii_whitespace() || c == ',') {
            let start = off;
            off += part.len() + 1;
            if part.is_empty() {
                continue;
            }
            match names.resolve(part) {
                Some((i, false)) if (i as usize) < names.pins.len() => out.push(i),
                _ => {
                    return Err(LibertyError::UnknownPin {
                        cell: cell.to_owned(),
                        pin: part.to_owned(),
                        span: ast.span(Range {
                            start: v.range.start + start as u32,
                            end: v.range.start + (start + part.len()) as u32,
                        }),
                    });
                }
            }
        }
        if out.is_empty() {
            return Err(semantic(ast, v.range, "empty pin list"));
        }
        Ok(out)
    }

    fn cell(&self, g: u32) -> Res<Cell> {
        let ast = self.ast;
        let cname = ast
            .group_args(g)
            .first()
            .map(|v| ast.str(v.range))
            .ok_or_else(|| semantic(ast, ast.group(g).name, "cell without a name"))?;
        let mut decls: Vec<Decl<'a>> = Vec::new();
        let mut state_group: Option<u32> = None;
        let mut leakage_groups = Vec::new();
        for &c in ast.group_children(g) {
            match ast.group_name(c) {
                "pin" => {
                    let mut dir = None;
                    for a in ast.group_attrs(c) {
                        if ast.attr_name(a) == "direction" {
                            let v = first_value(ast, a)?;
                            dir = Some(match ast.str(v.range).trim() {
                                "input" => PinDirection::Input,
                                "output" => PinDirection::Output,
                                "inout" => PinDirection::Inout,
                                "internal" => PinDirection::Internal,
                                s => {
                                    return Err(semantic(
                                        ast,
                                        v.range,
                                        format!("unknown pin direction `{s}`"),
                                    ));
                                }
                            });
                        }
                    }
                    let Some(direction) = dir else {
                        return Err(semantic(ast, ast.group(c).name, "pin without `direction`"));
                    };
                    if ast.group_args(c).is_empty() {
                        return Err(semantic(ast, ast.group(c).name, "pin without a name"));
                    }
                    for v in ast.group_args(c) {
                        decls.push(Decl {
                            group: c,
                            name: ast.str(v.range),
                            name_range: v.range,
                            direction,
                        });
                    }
                }
                "bus" | "bundle" => {
                    return Err(unsupported(ast, ast.group(c).name, "bus and bundle pins"));
                }
                "ff_bank" | "latch_bank" => {
                    return Err(unsupported(
                        ast,
                        ast.group(c).name,
                        "ff_bank and latch_bank groups",
                    ));
                }
                "ff" | "latch" | "statetable" => {
                    if state_group.is_some() {
                        return Err(unsupported(
                            ast,
                            ast.group(c).name,
                            "more than one state group in a cell",
                        ));
                    }
                    state_group = Some(c);
                }
                "leakage_power" => leakage_groups.push(c),
                _ => {}
            }
        }
        // Inputs first, then the rest, each in declaration order.
        let order: Vec<usize> = (0..decls.len())
            .filter(|&i| decls[i].direction == PinDirection::Input)
            .chain((0..decls.len()).filter(|&i| decls[i].direction != PinDirection::Input))
            .collect();
        let mut names = Names {
            pins: order.iter().map(|&i| decls[i].name).collect(),
            states: Vec::new(),
        };
        for (k, &i) in order.iter().enumerate() {
            if names.pins[..k].contains(&decls[i].name) {
                return Err(semantic(
                    ast,
                    decls[i].name_range,
                    format!("duplicate pin `{}`", decls[i].name),
                ));
            }
        }
        let mut state_vars = Vec::new();
        if let Some(sg) = state_group
            && ast.group_name(sg) != "statetable"
        {
            let args = ast.group_args(sg);
            let Some(q) = args.first() else {
                return Err(semantic(
                    ast,
                    ast.group(sg).name,
                    "state group without variable names",
                ));
            };
            names.states.push((ast.str(q.range), 0, false));
            if let Some(qn) = args.get(1) {
                names.states.push((ast.str(qn.range), 0, true));
            }
            state_vars.push(ast.str(q.range).to_owned());
        }
        let num_inputs = order
            .iter()
            .take_while(|&&i| decls[i].direction == PinDirection::Input)
            .count() as u32;
        // Cell attributes.
        let mut area = None;
        let mut dont_use = false;
        let mut leakage = self.default_leakage;
        let mut footprint = None;
        let mut clock_gating = None;
        for a in ast.group_attrs(g) {
            match ast.attr_name(a) {
                "area" => area = Some(attr_number(ast, a)?),
                "dont_use" => dont_use = attr_bool(ast, a)?,
                "cell_leakage_power" => leakage = attr_number(ast, a)?,
                "cell_footprint" => {
                    footprint = Some(ast.str(first_value(ast, a)?.range).to_owned());
                }
                "clock_gating_integrated_cell" => {
                    clock_gating = Some(ast.str(first_value(ast, a)?.range).to_owned());
                }
                _ => {}
            }
        }
        let area = area.unwrap_or(0.0);
        // Pins.
        let mut pins = Vec::with_capacity(order.len());
        let mut flags: Vec<PinFlags> = Vec::with_capacity(order.len());
        for &i in &order {
            let (p, f) = self.pin(cname, &decls[i], num_inputs, &names)?;
            pins.push(p);
            flags.push(f);
        }
        // Derive missing timing senses from combinational functions.
        for (p, f) in pins.iter_mut().zip(&flags) {
            let Some(tt) = p
                .function
                .as_ref()
                .and_then(|e| e.try_truth_table(num_inputs))
            else {
                continue;
            };
            for (arc, s) in p.timing.iter_mut().zip(&f.explicit_sense) {
                if s.is_none() && arc.related_pin < num_inputs {
                    arc.sense = unateness(&tt, arc.related_pin);
                }
            }
        }
        let mut leakage_states = Vec::with_capacity(leakage_groups.len());
        for lg in leakage_groups {
            let mut when = None;
            let mut value = None;
            for a in ast.group_attrs(lg) {
                match ast.attr_name(a) {
                    "when" => when = Some(self.expr(cname, first_value(ast, a)?, &names)?),
                    "value" => value = Some(attr_number(ast, a)?),
                    _ => {}
                }
            }
            let Some(v) = value else {
                return Err(semantic(
                    ast,
                    ast.group(lg).name,
                    "leakage_power without `value`",
                ));
            };
            leakage_states.push(LeakageState {
                when,
                power: Mw(v * self.units.leakage_mw),
            });
        }
        let sequential = match state_group {
            Some(sg) => Some(self.sequential(
                cname,
                sg,
                &pins,
                &flags,
                num_inputs,
                &names,
                clock_gating.as_deref(),
            )?),
            None => None,
        };
        Ok(Cell {
            name: cname.to_owned(),
            area,
            dont_use,
            pins,
            leakage: Mw(leakage * self.units.leakage_mw),
            sequential,
            state_vars,
            leakage_states,
            footprint,
            clock_gating,
        })
    }

    fn pin(
        &self,
        cell: &str,
        d: &Decl<'_>,
        num_inputs: u32,
        names: &Names<'_>,
    ) -> Res<(Pin, PinFlags)> {
        let ast = self.ast;
        let cap_scale = self.units.capacitance_ff;
        let t_scale = self.units.time_ps;
        let mut pin = Pin {
            name: d.name.to_owned(),
            direction: d.direction,
            capacitance: Ff(cap_scale
                * match d.direction {
                    PinDirection::Input => self.default_input_cap,
                    PinDirection::Output => self.default_output_cap,
                    PinDirection::Inout => self.default_inout_cap,
                    PinDirection::Internal => 0.0,
                }),
            max_capacitance: None,
            function: None,
            timing: Vec::new(),
            state_function: None,
            three_state: None,
            rise_capacitance: None,
            fall_capacitance: None,
            max_transition: None,
            is_clock: false,
            internal_power: Vec::new(),
        };
        let mut flags = PinFlags::default();
        let mut function = None;
        for a in ast.group_attrs(d.group) {
            match ast.attr_name(a) {
                "capacitance" => pin.capacitance = Ff(attr_number(ast, a)? * cap_scale),
                "rise_capacitance" => {
                    pin.rise_capacitance = Some(Ff(attr_number(ast, a)? * cap_scale));
                }
                "fall_capacitance" => {
                    pin.fall_capacitance = Some(Ff(attr_number(ast, a)? * cap_scale));
                }
                "max_capacitance" => {
                    pin.max_capacitance = Some(Ff(attr_number(ast, a)? * cap_scale));
                }
                "max_transition" => pin.max_transition = Some(Ps(attr_number(ast, a)? * t_scale)),
                "clock" => pin.is_clock = attr_bool(ast, a)?,
                "function" => function = Some(self.expr(cell, first_value(ast, a)?, names)?),
                "state_function" => {
                    pin.state_function = Some(self.expr(cell, first_value(ast, a)?, names)?);
                }
                "three_state" => {
                    pin.three_state = Some(self.expr(cell, first_value(ast, a)?, names)?);
                }
                "nextstate_type" => {
                    flags.nextstate_data = ast.str(first_value(ast, a)?.range).trim() == "data";
                }
                "clock_gate_clock_pin" => flags.gate_clock = attr_bool(ast, a)?,
                "clock_gate_enable_pin" => flags.gate_enable = attr_bool(ast, a)?,
                "clock_gate_out_pin" => flags.gate_out = attr_bool(ast, a)?,
                _ => {}
            }
        }
        if pin.max_transition.is_none()
            && matches!(d.direction, PinDirection::Output | PinDirection::Inout)
        {
            pin.max_transition = self.default_max_transition.map(|t| Ps(t * t_scale));
        }
        if let Some(f) = function {
            if f.support().iter().all(|&v| v < num_inputs) {
                pin.function = Some(f);
            } else if pin.state_function.is_none() {
                pin.state_function = Some(f);
            }
        }
        for &c in ast.group_children(d.group) {
            match ast.group_name(c) {
                "timing" => self.timing(cell, c, names, &mut pin, &mut flags)?,
                "internal_power" => self.internal_power(cell, c, names, &mut pin)?,
                _ => {}
            }
        }
        Ok((pin, flags))
    }

    fn timing(
        &self,
        cell: &str,
        g: u32,
        names: &Names<'_>,
        pin: &mut Pin,
        flags: &mut PinFlags,
    ) -> Res<()> {
        let ast = self.ast;
        let mut related = None;
        let mut sense = None;
        let mut kind = TimingType::Combinational;
        let mut when = None;
        let mut related_output = None;
        for a in ast.group_attrs(g) {
            match ast.attr_name(a) {
                "related_pin" => {
                    related = Some(self.pin_list(cell, first_value(ast, a)?, names)?);
                }
                "related_output_pin" => {
                    related_output = self
                        .pin_list(cell, first_value(ast, a)?, names)?
                        .first()
                        .copied();
                }
                "timing_sense" => {
                    let v = first_value(ast, a)?;
                    sense = Some(match ast.str(v.range).trim() {
                        "positive_unate" => TimingSense::Positive,
                        "negative_unate" => TimingSense::Negative,
                        "non_unate" => TimingSense::NonUnate,
                        s => {
                            return Err(semantic(
                                ast,
                                v.range,
                                format!("unknown timing_sense `{s}`"),
                            ));
                        }
                    });
                }
                "timing_type" => {
                    let v = first_value(ast, a)?;
                    let s = ast.str(v.range).trim();
                    kind = TimingType::from_liberty(s).ok_or_else(|| {
                        semantic(ast, v.range, format!("unknown timing_type `{s}`"))
                    })?;
                }
                "when" => when = Some(self.expr(cell, first_value(ast, a)?, names)?),
                _ => {}
            }
        }
        let Some(related) = related else {
            return Err(semantic(
                ast,
                ast.group(g).name,
                "timing group without `related_pin`",
            ));
        };
        let mut tables: [Option<Lut>; 6] = Default::default();
        for &c in ast.group_children(g) {
            let k = match ast.group_name(c) {
                "cell_rise" => 0,
                "cell_fall" => 1,
                "rise_transition" => 2,
                "fall_transition" => 3,
                "rise_constraint" => 4,
                "fall_constraint" => 5,
                _ => continue,
            };
            tables[k] = self.table(c, TableKind::Delay)?;
        }
        let [
            cell_rise,
            cell_fall,
            rise_transition,
            fall_transition,
            rise_constraint,
            fall_constraint,
        ] = tables;
        let arc = TimingArc {
            related_pin: 0,
            sense: sense.unwrap_or(TimingSense::NonUnate),
            kind,
            cell_rise,
            cell_fall,
            rise_transition,
            fall_transition,
            rise_constraint,
            fall_constraint,
            related_output_pin: related_output,
            when,
        };
        for r in related {
            pin.timing.push(TimingArc {
                related_pin: r,
                ..arc.clone()
            });
            flags.explicit_sense.push(sense);
        }
        Ok(())
    }

    fn internal_power(&self, cell: &str, g: u32, names: &Names<'_>, pin: &mut Pin) -> Res<()> {
        let ast = self.ast;
        let mut related = None;
        let mut when = None;
        for a in ast.group_attrs(g) {
            match ast.attr_name(a) {
                "related_pin" => {
                    related = Some(self.pin_list(cell, first_value(ast, a)?, names)?);
                }
                "when" => when = Some(self.expr(cell, first_value(ast, a)?, names)?),
                _ => {}
            }
        }
        let mut tables: [Option<Lut>; 3] = Default::default();
        for &c in ast.group_children(g) {
            let k = match ast.group_name(c) {
                "rise_power" => 0,
                "fall_power" => 1,
                "power" => 2,
                _ => continue,
            };
            tables[k] = self.table(c, TableKind::Power)?;
        }
        let [rise_power, fall_power, power] = tables;
        let ip = InternalPower {
            related_pin: None,
            when,
            rise_power,
            fall_power,
            power,
        };
        match related {
            None => pin.internal_power.push(ip),
            Some(rs) => {
                for r in rs {
                    pin.internal_power.push(InternalPower {
                        related_pin: Some(r),
                        ..ip.clone()
                    });
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn sequential(
        &self,
        cell: &str,
        sg: u32,
        pins: &[Pin],
        flags: &[PinFlags],
        num_inputs: u32,
        names: &Names<'_>,
        clock_gating: Option<&str>,
    ) -> Res<Sequential> {
        let ast = self.ast;
        let gname = ast.group(sg).name;
        let npins = pins.len() as u32;
        let kind = match ast.group_name(sg) {
            "ff" => SequentialKind::FlipFlop,
            "latch" => SequentialKind::Latch,
            _ => SequentialKind::Statetable,
        };
        let mut next_state = None;
        let mut clocked_on = None;
        let mut clear = None;
        let mut preset = None;
        let mut cpv = [None, None];
        let mut table = None;
        for a in ast.group_attrs(sg) {
            let name = ast.attr_name(a);
            match (kind, name) {
                (SequentialKind::FlipFlop, "next_state") | (SequentialKind::Latch, "data_in") => {
                    next_state = Some(self.expr(cell, first_value(ast, a)?, names)?);
                }
                (SequentialKind::FlipFlop, "clocked_on") | (SequentialKind::Latch, "enable") => {
                    clocked_on = Some(self.expr(cell, first_value(ast, a)?, names)?);
                }
                (_, "clear") => clear = Some(self.expr(cell, first_value(ast, a)?, names)?),
                (_, "preset") => preset = Some(self.expr(cell, first_value(ast, a)?, names)?),
                (_, "clear_preset_var1" | "clear_preset_var2") => {
                    let v = first_value(ast, a)?;
                    let val = match ast.str(v.range).trim() {
                        "L" => ClearPresetValue::Low,
                        "H" => ClearPresetValue::High,
                        "N" => ClearPresetValue::NoChange,
                        "T" => ClearPresetValue::Toggle,
                        "X" => ClearPresetValue::Unknown,
                        s => {
                            return Err(semantic(
                                ast,
                                v.range,
                                format!("unknown {name} value `{s}`"),
                            ));
                        }
                    };
                    cpv[usize::from(name == "clear_preset_var2")] = Some(val);
                }
                (SequentialKind::Statetable, "table") => {
                    table = Some(ast.str(first_value(ast, a)?.range).to_owned());
                }
                _ => {}
            }
        }
        let lit_pin = |e: &Option<BoolExpr>| {
            e.as_ref()
                .and_then(BoolExpr::as_literal)
                .filter(|&(p, _)| p < npins)
        };
        let is_output = |p: &Pin| matches!(p.direction, PinDirection::Output | PinDirection::Inout);
        let first_output = pins.iter().position(is_output).map(|i| i as u32);
        let reset = lit_pin(&clear);
        let set = lit_pin(&preset);
        if kind == SequentialKind::Statetable {
            let args = ast.group_args(sg);
            let split = |k: usize| -> Vec<String> {
                args.get(k)
                    .map(|v| {
                        ast.str(v.range)
                            .split_ascii_whitespace()
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let st = Statetable {
                inputs: split(0),
                internal: split(1),
                table: table.unwrap_or_default(),
            };
            let flagged = |f: fn(&PinFlags) -> bool| flags.iter().position(f).map(|i| i as u32);
            let input_pins: Vec<u32> = st
                .inputs
                .iter()
                .filter_map(|n| names.pins.iter().position(|p| p == n).map(|i| i as u32))
                .collect();
            let clock_pin = flagged(|f| f.gate_clock).or_else(|| input_pins.first().copied());
            let data_pin = flagged(|f| f.gate_enable)
                .or_else(|| input_pins.get(1).copied())
                .or(clock_pin);
            let output_pin = flagged(|f| f.gate_out).or(first_output);
            let (Some(clock_pin), Some(data_pin), Some(output_pin)) =
                (clock_pin, data_pin, output_pin)
            else {
                return Err(semantic(
                    ast,
                    gname,
                    "cannot identify the clock, data and output pins of the statetable",
                ));
            };
            let edge = if clock_gating.is_some_and(|s| s.contains("negedge")) {
                ClockEdge::Falling
            } else {
                ClockEdge::Rising
            };
            return Ok(Sequential {
                clock_pin,
                data_pin,
                output_pin,
                edge,
                reset,
                set,
                kind,
                state: None,
                inverted_output_pin: None,
                next_state: None,
                clocked_on: None,
                clear,
                preset,
                clear_preset_var1: cpv[0],
                clear_preset_var2: cpv[1],
                statetable: Some(st),
            });
        }
        let what = if kind == SequentialKind::FlipFlop {
            ("next_state", "clocked_on")
        } else {
            ("data_in", "enable")
        };
        let Some(ns) = &next_state else {
            return Err(semantic(
                ast,
                gname,
                format!("state group without `{}`", what.0),
            ));
        };
        let Some(ck) = &clocked_on else {
            return Err(semantic(
                ast,
                gname,
                format!("state group without `{}`", what.1),
            ));
        };
        let (clock_pin, edge) = match ck.as_literal().filter(|&(p, _)| p < npins) {
            Some((p, true)) => (p, ClockEdge::Rising),
            Some((p, false)) => (p, ClockEdge::Falling),
            None => match ck.support().into_iter().find(|&v| v < npins) {
                Some(p) => (p, ClockEdge::Rising),
                None => return Err(semantic(ast, gname, format!("`{}` reads no pin", what.1))),
            },
        };
        let support = ns.support();
        let data_pin = support
            .iter()
            .copied()
            .find(|&v| v < npins && flags[v as usize].nextstate_data)
            .or_else(|| ns.as_literal().map(|(p, _)| p).filter(|&p| p < npins))
            .or_else(|| support.iter().copied().find(|&v| v < num_inputs));
        let Some(data_pin) = data_pin else {
            return Err(semantic(
                ast,
                gname,
                format!("cannot determine the data pin from `{}`", what.0),
            ));
        };
        let state_var = npins;
        let mut output_pin = None;
        let mut inverted = None;
        for (i, p) in pins.iter().enumerate() {
            match p.state_function.as_ref().and_then(BoolExpr::as_literal) {
                Some((v, true)) if v == state_var && output_pin.is_none() => {
                    output_pin = Some(i as u32);
                }
                Some((v, false)) if v == state_var && inverted.is_none() => {
                    inverted = Some(i as u32);
                }
                _ => {}
            }
        }
        let output_pin = output_pin
            .or_else(|| {
                pins.iter()
                    .position(|p| {
                        is_output(p)
                            && p.state_function
                                .as_ref()
                                .is_some_and(|f| f.support().contains(&state_var))
                    })
                    .map(|i| i as u32)
            })
            .or(first_output)
            .ok_or_else(|| semantic(ast, gname, "sequential cell without an output pin"))?;
        Ok(Sequential {
            clock_pin,
            data_pin,
            output_pin,
            edge,
            reset,
            set,
            kind,
            state: Some(0),
            inverted_output_pin: inverted,
            next_state,
            clocked_on,
            clear,
            preset,
            clear_preset_var1: cpv[0],
            clear_preset_var2: cpv[1],
            statetable: None,
        })
    }
}

/// Per-pin facts that are not part of the model (flags read from
/// independent Liberty attributes, hence the bools).
#[allow(clippy::struct_excessive_bools)]
#[derive(Default, Debug)]
struct PinFlags {
    nextstate_data: bool,
    gate_clock: bool,
    gate_enable: bool,
    gate_out: bool,
    /// `timing_sense` as written, per arc.
    explicit_sense: Vec<Option<TimingSense>>,
}

/// Unateness of `tt` in variable `v`: positive if f(v=0) ≤ f(v=1)
/// everywhere, negative if ≥, else non-unate.
fn unateness(tt: &eda_ir::tt::TruthTable, v: u32) -> TimingSense {
    let n = 1usize << tt.num_vars();
    let bit = 1usize << v;
    let (mut pos, mut neg) = (true, true);
    for m in (0..n).filter(|m| m & bit == 0) {
        let (f0, f1) = (tt.bit(m), tt.bit(m | bit));
        pos = pos && (!f0 || f1);
        neg = neg && (f0 || !f1);
    }
    match (pos, neg) {
        (true, _) => TimingSense::Positive,
        (false, true) => TimingSense::Negative,
        (false, false) => TimingSense::NonUnate,
    }
}
