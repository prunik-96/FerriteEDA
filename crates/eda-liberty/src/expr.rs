//! Boolean expressions of Liberty `function`, `next_state`, `clear`,
//! `three_state`, `when`, ... attributes.
//!
//! Syntax (Liberty Reference Manual, "function simple attribute", table
//! "Valid Boolean operators"): `A'` and `!A` invert, `^` is XOR, `&`, `*`
//! and a space (juxtaposition) are AND, `|` and `+` are OR, `0`/`1` are
//! constants, parentheses group. Precedence, as the manual states:
//! inversion first, then XOR, then AND, then OR; binary operators are left
//! associative. The parser is a shunting-yard parser with explicit
//! operand/operator stacks (no recursion); every operation on
//! [`BoolExpr`] (evaluation, printing, support) is iterative too, and the
//! parser bounds the tree height by [`MAX_EXPR_DEPTH`] so that the derived
//! `Clone`/`Drop`/`PartialEq` (which recurse) stay shallow on any input.

use eda_ir::tt::TruthTable;
use std::fmt;

/// Maximum height of a parsed expression tree. Deeper expressions are
/// rejected with an error (double negations and redundant parentheses do
/// not count: they are folded while parsing).
pub const MAX_EXPR_DEPTH: u32 = 256;

/// A Boolean expression over numbered variables.
///
/// In [`crate::Pin::function`] the variables are input-pin indices (inputs
/// come first in [`crate::Cell::pins`]). In the other expressions of a cell
/// ([`crate::Pin::state_function`], [`crate::Pin::three_state`],
/// [`crate::Sequential`] fields, `when` conditions) they are *cell
/// variables*: `i < pins.len()` is `pins[i]`, `pins.len() + k` is
/// [`crate::Cell::state_vars`]`[k]`.
///
/// `And(vec![])` is true, `Or(vec![])` and `Xor(vec![])` are false.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BoolExpr {
    /// Constant.
    Const(bool),
    /// Variable.
    Pin(u32),
    /// Negation.
    Not(Box<BoolExpr>),
    /// Conjunction.
    And(Vec<BoolExpr>),
    /// Disjunction.
    Or(Vec<BoolExpr>),
    /// Exclusive or (odd parity).
    Xor(Vec<BoolExpr>),
}

/// A malformed expression; offsets are byte offsets in the parsed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExprError {
    /// What is wrong.
    pub message: String,
    /// Start offset of the offending token.
    pub start: u32,
    /// End offset of the offending token.
    pub end: u32,
    /// The name, if the error is an unknown variable name.
    pub unknown_name: Option<String>,
}

impl fmt::Display for ExprError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}..{}", self.message, self.start, self.end)
    }
}

impl std::error::Error for ExprError {}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Op {
    Or,
    And,
    Xor,
    Not,
    LParen,
}

impl Op {
    const fn prec(self) -> u8 {
        match self {
            Self::LParen => 0,
            Self::Or => 1,
            Self::And => 2,
            Self::Xor => 3,
            Self::Not => 4,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Tok {
    Ident,
    Not,
    Prime,
    Bin(Op),
    LParen,
    RParen,
    End,
}

fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'[' | b']' | b'.' | b'$')
}

struct Lex<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Lex<'_> {
    fn err(start: usize, end: usize, message: impl Into<String>) -> ExprError {
        ExprError {
            message: message.into(),
            start: start as u32,
            end: end as u32,
            unknown_name: None,
        }
    }

    fn next(&mut self) -> Result<(Tok, usize, usize), ExprError> {
        let b = self.b;
        loop {
            match b.get(self.pos) {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.pos += 1,
                Some(b'\\') => {
                    let mut j = self.pos + 1;
                    while matches!(b.get(j), Some(b' ' | b'\t')) {
                        j += 1;
                    }
                    match b.get(j) {
                        Some(b'\n' | b'\r') => self.pos = j + 1,
                        _ => return Err(Self::err(self.pos, self.pos + 1, "stray backslash")),
                    }
                }
                _ => break,
            }
        }
        let s = self.pos;
        let Some(&c) = b.get(s) else {
            return Ok((Tok::End, s, s));
        };
        let t = match c {
            b'!' => Tok::Not,
            b'\'' => Tok::Prime,
            b'&' | b'*' => Tok::Bin(Op::And),
            b'|' | b'+' => Tok::Bin(Op::Or),
            b'^' => Tok::Bin(Op::Xor),
            b'(' => Tok::LParen,
            b')' => Tok::RParen,
            c if is_ident_byte(c) => {
                let mut j = s;
                while j < b.len() && is_ident_byte(b[j]) {
                    j += 1;
                }
                self.pos = j;
                return Ok((Tok::Ident, s, j));
            }
            _ => {
                // Report the whole UTF-8 character.
                let mut e = s + 1;
                while e < b.len() && (b[e] & 0xC0) == 0x80 {
                    e += 1;
                }
                return Err(Self::err(s, e, "unexpected character in expression"));
            }
        };
        self.pos = s + 1;
        Ok((t, s, s + 1))
    }
}

/// An operand on the parser stack with its tree height.
struct Operand {
    e: BoolExpr,
    depth: u32,
}

fn make_not(x: Operand) -> Operand {
    match x.e {
        BoolExpr::Not(inner) => Operand {
            e: *inner,
            depth: x.depth.saturating_sub(1).max(1),
        },
        BoolExpr::Const(c) => Operand {
            e: BoolExpr::Const(!c),
            depth: 1,
        },
        e => Operand {
            e: BoolExpr::Not(Box::new(e)),
            depth: x.depth + 1,
        },
    }
}

fn make_bin(op: Op, a: Operand, b: Operand) -> Operand {
    let same = |e: &BoolExpr| {
        matches!(
            (op, e),
            (Op::And, BoolExpr::And(_)) | (Op::Or, BoolExpr::Or(_)) | (Op::Xor, BoolExpr::Xor(_))
        )
    };
    let da = if same(&a.e) { a.depth - 1 } else { a.depth };
    let db = if same(&b.e) { b.depth - 1 } else { b.depth };
    let mut items = Vec::new();
    for x in [a.e, b.e] {
        match x {
            BoolExpr::And(v) if op == Op::And => items.extend(v),
            BoolExpr::Or(v) if op == Op::Or => items.extend(v),
            BoolExpr::Xor(v) if op == Op::Xor => items.extend(v),
            other => items.push(other),
        }
    }
    let e = match op {
        Op::And => BoolExpr::And(items),
        Op::Or => BoolExpr::Or(items),
        _ => BoolExpr::Xor(items),
    };
    Operand {
        e,
        depth: da.max(db) + 1,
    }
}

/// Parses `text` with `resolve` mapping a name to a variable and a
/// negation flag (a state variable's complement name such as `IQ_N`
/// resolves to the negated state variable).
///
/// O(n) time in the length of `text`; iterative.
pub(crate) fn parse_with(
    text: &str,
    resolve: &mut dyn FnMut(&str) -> Option<(u32, bool)>,
) -> Result<BoolExpr, ExprError> {
    let mut lx = Lex {
        b: text.as_bytes(),
        pos: 0,
    };
    let mut operands: Vec<Operand> = Vec::new();
    let mut ops: Vec<(Op, usize, usize)> = Vec::new();
    let mut expect_operand = true;
    let mut pending: Option<(Tok, usize, usize)> = None;
    let depth_err = |s: usize, e: usize| {
        Lex::err(
            s,
            e,
            format!("expression is nested deeper than {MAX_EXPR_DEPTH} levels"),
        )
    };
    // Applies the operator on top of `ops`.
    let reduce =
        |operands: &mut Vec<Operand>, op: Op, s: usize, e: usize| -> Result<(), ExprError> {
            let r = if op == Op::Not {
                let x = operands
                    .pop()
                    .ok_or_else(|| Lex::err(s, e, "missing operand"))?;
                make_not(x)
            } else {
                let b = operands
                    .pop()
                    .ok_or_else(|| Lex::err(s, e, "missing operand"))?;
                let a = operands
                    .pop()
                    .ok_or_else(|| Lex::err(s, e, "missing operand"))?;
                make_bin(op, a, b)
            };
            if r.depth > MAX_EXPR_DEPTH {
                return Err(depth_err(s, e));
            }
            operands.push(r);
            Ok(())
        };
    loop {
        let (tok, s, e) = match pending.take() {
            Some(t) => t,
            None => lx.next()?,
        };
        if expect_operand {
            match tok {
                Tok::Ident => {
                    let name = &text[s..e];
                    let x = match name {
                        "0" => Operand {
                            e: BoolExpr::Const(false),
                            depth: 1,
                        },
                        "1" => Operand {
                            e: BoolExpr::Const(true),
                            depth: 1,
                        },
                        _ => {
                            let Some((v, neg)) = resolve(name) else {
                                return Err(ExprError {
                                    message: format!("unknown name `{name}`"),
                                    start: s as u32,
                                    end: e as u32,
                                    unknown_name: Some(name.to_owned()),
                                });
                            };
                            let x = Operand {
                                e: BoolExpr::Pin(v),
                                depth: 1,
                            };
                            if neg { make_not(x) } else { x }
                        }
                    };
                    operands.push(x);
                    expect_operand = false;
                }
                Tok::Not => ops.push((Op::Not, s, e)),
                Tok::LParen => ops.push((Op::LParen, s, e)),
                Tok::End => {
                    return Err(Lex::err(
                        s,
                        e,
                        if operands.is_empty() && ops.is_empty() {
                            "empty expression"
                        } else {
                            "expression ends where an operand is expected"
                        },
                    ));
                }
                _ => return Err(Lex::err(s, e, "expected a name, constant, `!` or `(`")),
            }
            continue;
        }
        match tok {
            Tok::Prime => {
                let x = operands
                    .pop()
                    .ok_or_else(|| Lex::err(s, e, "missing operand"))?;
                let r = make_not(x);
                if r.depth > MAX_EXPR_DEPTH {
                    return Err(depth_err(s, e));
                }
                operands.push(r);
            }
            Tok::Bin(op) => {
                while let Some(&(top, ts, te)) = ops.last() {
                    if top != Op::LParen && top.prec() >= op.prec() {
                        ops.pop();
                        reduce(&mut operands, top, ts, te)?;
                    } else {
                        break;
                    }
                }
                ops.push((op, s, e));
                expect_operand = true;
            }
            Tok::RParen => loop {
                match ops.pop() {
                    Some((Op::LParen, _, _)) => break,
                    Some((top, ts, te)) => reduce(&mut operands, top, ts, te)?,
                    None => return Err(Lex::err(s, e, "unbalanced `)`")),
                }
            },
            Tok::Ident | Tok::Not | Tok::LParen => {
                // Juxtaposition: implicit AND.
                pending = Some((tok, s, e));
                pending_and(&mut ops, &mut operands, s, &reduce)?;
                expect_operand = true;
            }
            Tok::End => {
                while let Some((top, ts, te)) = ops.pop() {
                    if top == Op::LParen {
                        return Err(Lex::err(ts, te, "unbalanced `(`"));
                    }
                    reduce(&mut operands, top, ts, te)?;
                }
                return match (operands.pop(), operands.is_empty()) {
                    (Some(x), true) => Ok(x.e),
                    _ => Err(Lex::err(0, text.len(), "malformed expression")),
                };
            }
        }
    }
}

type Reducer<'r> = dyn Fn(&mut Vec<Operand>, Op, usize, usize) -> Result<(), ExprError> + 'r;

/// Pushes an implicit AND before the token at `s`.
fn pending_and(
    ops: &mut Vec<(Op, usize, usize)>,
    operands: &mut Vec<Operand>,
    s: usize,
    reduce: &Reducer<'_>,
) -> Result<(), ExprError> {
    while let Some(&(top, ts, te)) = ops.last() {
        if top != Op::LParen && top.prec() >= Op::And.prec() {
            ops.pop();
            reduce(operands, top, ts, te)?;
        } else {
            break;
        }
    }
    ops.push((Op::And, s, s));
    Ok(())
}

impl BoolExpr {
    /// Parses a Liberty Boolean expression; `resolve` maps a name to its
    /// variable index.
    ///
    /// O(n) time in the length of `text`; iterative (no recursion).
    ///
    /// # Errors
    /// [`ExprError`] on a syntax error, an unknown name (`unknown_name` is
    /// set) or a tree deeper than [`MAX_EXPR_DEPTH`].
    pub fn parse(
        text: &str,
        mut resolve: impl FnMut(&str) -> Option<u32>,
    ) -> Result<Self, ExprError> {
        parse_with(text, &mut |n| resolve(n).map(|v| (v, false)))
    }

    /// Evaluates the expression under the assignment `value(var)`.
    ///
    /// O(size) time, iterative.
    pub fn eval(&self, value: impl Fn(u32) -> bool) -> bool {
        let mut todo: Vec<(&Self, bool)> = vec![(self, false)];
        let mut vals: Vec<bool> = Vec::new();
        while let Some((e, expanded)) = todo.pop() {
            match e {
                Self::Const(c) => vals.push(*c),
                Self::Pin(i) => vals.push(value(*i)),
                Self::Not(x) => {
                    if expanded {
                        if let Some(v) = vals.last_mut() {
                            *v = !*v;
                        }
                    } else {
                        todo.push((e, true));
                        todo.push((x, false));
                    }
                }
                Self::And(v) | Self::Or(v) | Self::Xor(v) => {
                    if expanded {
                        let k = vals.len() - v.len();
                        let r = match e {
                            Self::And(_) => vals[k..].iter().all(|&b| b),
                            Self::Or(_) => vals[k..].iter().any(|&b| b),
                            _ => vals[k..].iter().fold(false, |a, &b| a ^ b),
                        };
                        vals.truncate(k);
                        vals.push(r);
                    } else {
                        todo.push((e, true));
                        todo.extend(v.iter().rev().map(|c| (c, false)));
                    }
                }
            }
        }
        vals.pop().unwrap_or(false)
    }

    /// Truth table over variables `0..num_inputs`; variables with an index
    /// `>= num_inputs` evaluate to 0.
    ///
    /// O(size · 2^max(0, num_inputs−6)) time, iterative.
    ///
    /// # Panics
    /// Panics if `num_inputs > 16` ([`TruthTable::MAX_VARS`]); use
    /// [`Self::try_truth_table`] to get `None` instead.
    #[must_use]
    pub fn truth_table(&self, num_inputs: u32) -> TruthTable {
        assert!(
            num_inputs <= TruthTable::MAX_VARS,
            "truth tables support at most 16 variables"
        );
        self.try_truth_table(num_inputs)
            .unwrap_or_else(|| TruthTable::zero(0))
    }

    /// Like [`Self::truth_table`], `None` if `num_inputs > 16`.
    #[must_use]
    pub fn try_truth_table(&self, num_inputs: u32) -> Option<TruthTable> {
        if num_inputs > TruthTable::MAX_VARS {
            return None;
        }
        let nw = TruthTable::words_for(num_inputs);
        let var_words = |i: u32| -> Vec<u64> {
            if i < num_inputs {
                TruthTable::var(num_inputs, i).words().to_vec()
            } else {
                vec![0; nw]
            }
        };
        let mut todo: Vec<(&Self, bool)> = vec![(self, false)];
        let mut vals: Vec<Vec<u64>> = Vec::new();
        while let Some((e, expanded)) = todo.pop() {
            match e {
                Self::Const(c) => vals.push(vec![if *c { u64::MAX } else { 0 }; nw]),
                Self::Pin(i) => vals.push(var_words(*i)),
                Self::Not(x) => {
                    if expanded {
                        if let Some(v) = vals.last_mut() {
                            for w in v.iter_mut() {
                                *w = !*w;
                            }
                        }
                    } else {
                        todo.push((e, true));
                        todo.push((x, false));
                    }
                }
                Self::And(v) | Self::Or(v) | Self::Xor(v) => {
                    if expanded {
                        let k = vals.len() - v.len();
                        let mut acc = vec![
                            if matches!(e, Self::And(_)) {
                                u64::MAX
                            } else {
                                0
                            };
                            nw
                        ];
                        for w in vals.drain(k..) {
                            for (a, b) in acc.iter_mut().zip(w) {
                                match e {
                                    Self::And(_) => *a &= b,
                                    Self::Or(_) => *a |= b,
                                    _ => *a ^= b,
                                }
                            }
                        }
                        vals.push(acc);
                    } else {
                        todo.push((e, true));
                        todo.extend(v.iter().rev().map(|c| (c, false)));
                    }
                }
            }
        }
        Some(TruthTable::from_words(
            num_inputs,
            vals.pop().unwrap_or_else(|| vec![0; nw]),
        ))
    }

    /// Sorted, duplicate-free list of the variables that occur.
    ///
    /// O(size log size), iterative.
    #[must_use]
    pub fn support(&self) -> Vec<u32> {
        let mut out = Vec::new();
        let mut todo = vec![self];
        while let Some(e) = todo.pop() {
            match e {
                Self::Const(_) => {}
                Self::Pin(i) => out.push(*i),
                Self::Not(x) => todo.push(x),
                Self::And(v) | Self::Or(v) | Self::Xor(v) => todo.extend(v.iter()),
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Height of the tree (a leaf has height 1). Iterative.
    #[must_use]
    pub fn depth(&self) -> u32 {
        let mut best = 0;
        let mut todo = vec![(self, 1u32)];
        while let Some((e, d)) = todo.pop() {
            best = best.max(d);
            match e {
                Self::Const(_) | Self::Pin(_) => {}
                Self::Not(x) => todo.push((x, d + 1)),
                Self::And(v) | Self::Or(v) | Self::Xor(v) => {
                    todo.extend(v.iter().map(|c| (c, d + 1)));
                }
            }
        }
        best
    }

    /// If the expression is a variable or a negated variable, returns the
    /// variable and `true` for the positive literal.
    #[must_use]
    pub fn as_literal(&self) -> Option<(u32, bool)> {
        match self {
            Self::Pin(i) => Some((*i, true)),
            Self::Not(x) => match **x {
                Self::Pin(i) => Some((i, false)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Prints the expression in Liberty syntax (`!`, `&`, `|`, `^`,
    /// parentheses around every compound operand), naming variable `i` by
    /// `name(i)`. [`Self::parse`] reads the result back to an expression
    /// with the same truth table.
    ///
    /// O(size) time, iterative.
    pub fn to_liberty(&self, name: impl Fn(u32) -> String) -> String {
        enum Item<'e> {
            Node(&'e BoolExpr),
            Text(&'static str),
        }
        let compound =
            |e: &Self| matches!(e, Self::And(v) | Self::Or(v) | Self::Xor(v) if v.len() > 1);
        let mut out = String::new();
        let mut todo = vec![Item::Node(self)];
        while let Some(it) = todo.pop() {
            let e = match it {
                Item::Text(t) => {
                    out.push_str(t);
                    continue;
                }
                Item::Node(e) => e,
            };
            match e {
                Self::Const(c) => out.push(if *c { '1' } else { '0' }),
                Self::Pin(i) => out.push_str(&name(*i)),
                Self::Not(x) => {
                    out.push('!');
                    if compound(x) || matches!(**x, Self::Not(_)) {
                        todo.push(Item::Text(")"));
                        todo.push(Item::Node(x));
                        todo.push(Item::Text("("));
                    } else {
                        todo.push(Item::Node(x));
                    }
                }
                Self::And(v) | Self::Or(v) | Self::Xor(v) => {
                    if v.is_empty() {
                        out.push(if matches!(e, Self::And(_)) { '1' } else { '0' });
                        continue;
                    }
                    let sep = match e {
                        Self::And(_) => " & ",
                        Self::Or(_) => " | ",
                        _ => " ^ ",
                    };
                    for (k, c) in v.iter().enumerate().rev() {
                        if compound(c) {
                            todo.push(Item::Text(")"));
                            todo.push(Item::Node(c));
                            todo.push(Item::Text("("));
                        } else {
                            todo.push(Item::Node(c));
                        }
                        if k > 0 {
                            todo.push(Item::Text(sep));
                        }
                    }
                }
            }
        }
        out
    }
}

impl fmt::Display for BoolExpr {
    /// Liberty syntax with variables named `v0`, `v1`, ...
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_liberty(|i| format!("v{i}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &str) -> Option<u32> {
        ["A", "B", "C", "D"]
            .iter()
            .position(|&x| x == n)
            .map(|i| i as u32)
    }

    fn tt(s: &str) -> u64 {
        BoolExpr::parse(s, names).unwrap().truth_table(4).words()[0]
    }

    #[test]
    fn precedence_and_syntax() {
        let a = 0xAAAAu64;
        let b = 0xCCCCu64;
        let c = 0xF0F0u64;
        assert_eq!(tt("A | B & C"), a | (b & c));
        assert_eq!(tt("A + B * C"), a | (b & c));
        assert_eq!(tt("A B + C"), (a & b) | c);
        assert_eq!(tt("A & B ^ C"), a & (b ^ c));
        assert_eq!(tt("A ^ B | C"), (a ^ b) | c);
        assert_eq!(tt("!A & B"), !a & b & 0xFFFF);
        assert_eq!(tt("(A & B)'"), !(a & b) & 0xFFFF);
        assert_eq!(tt("A' B'"), !a & !b & 0xFFFF);
        assert_eq!(tt("!(A)(B)"), !a & b & 0xFFFF);
        assert_eq!(tt("!!A"), a);
        assert_eq!(tt("0 | 1 & A"), a);
        assert_eq!(tt("(!A) | (!B)"), !(a & b) & 0xFFFF);
        assert_eq!(tt("A\\\n & B"), a & b);
    }

    #[test]
    fn errors_have_offsets() {
        let e = BoolExpr::parse("A & E", names).unwrap_err();
        assert_eq!(
            (e.start, e.end, e.unknown_name.as_deref()),
            (4, 5, Some("E"))
        );
        for s in ["", "A &", "(A", "A)", "& A", "A # B", "A !"] {
            assert!(BoolExpr::parse(s, names).is_err(), "{s}");
        }
        let deep = format!("{}A{}", "!(A&".repeat(300), ")".repeat(300));
        assert!(BoolExpr::parse(&deep, names).is_err());
        let ok = format!("{}A{}", "(".repeat(10_000), ")".repeat(10_000));
        assert!(BoolExpr::parse(&ok, names).is_ok());
        assert!(BoolExpr::parse(&"!".repeat(100_001).add_a(), names).is_ok());
    }

    trait AddA {
        fn add_a(self) -> String;
    }
    impl AddA for String {
        fn add_a(mut self) -> String {
            self.push('A');
            self
        }
    }

    #[test]
    fn print_roundtrip() {
        for s in ["A | B & C", "!(A ^ B) & !C | D", "A' B' + C D", "1", "!A"] {
            let e = BoolExpr::parse(s, names).unwrap();
            let p = e.to_liberty(|i| ["A", "B", "C", "D"][i as usize].to_owned());
            assert_eq!(
                BoolExpr::parse(&p, names).unwrap().truth_table(4),
                e.truth_table(4),
                "{s} -> {p}"
            );
        }
        assert_eq!(BoolExpr::Or(vec![]).truth_table(2).words()[0], 0);
        assert_eq!(BoolExpr::And(vec![]).truth_table(2).words()[0], 0xF);
        assert_eq!(BoolExpr::Pin(5).truth_table(2).words()[0], 0);
    }
}
