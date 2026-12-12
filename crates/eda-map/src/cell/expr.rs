//! Boolean expressions of cell functions.
//!
//! The genlib syntax (SIS; ABC `mioParse.c`): variables are names, the
//! constants are `CONST0` and `CONST1`, `!x` and `x'` complement, `*`,
//! `&` and juxtaposition (`a b`, `a(b+c)`, `a' b`) are AND, `^` is XOR,
//! `+` and `|` are OR, and parentheses group. Precedence, from tightest:
//! complement, AND, XOR, OR (as in ABC); binary operators associate to the
//! left.
//!
//! [`parse_expr`] is an iterative shunting-yard parser (Dijkstra, 1961):
//! no recursion, so any nesting depth is parsed in `O(n)` time and memory.
//! The result is a postfix program ([`Expr`]) that evaluates on a value
//! stack, again without recursion.

use eda_core::{Diagnostic, FileId, Span};
use eda_ir::{Aig, AigLit, tt::VAR_MASKS};

/// One step of an [`Expr`] in postfix (reverse Polish) order.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExprOp {
    /// Push a constant.
    Const(bool),
    /// Push variable `i`.
    Var(u8),
    /// Complement the top of the stack.
    Not,
    /// Replace the two top values by their AND.
    And,
    /// Replace the two top values by their OR.
    Or,
    /// Replace the two top values by their XOR.
    Xor,
}

/// A Boolean expression as a postfix program over numbered variables.
///
/// Every `Expr` is well formed: evaluating the program on an empty stack
/// leaves exactly one value (checked when it is built).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Expr {
    ops: Vec<ExprOp>,
    num_vars: u32,
}

/// The operations an [`Expr`] is evaluated with.
trait Algebra {
    type V: Copy;
    fn constant(&mut self, v: bool) -> Self::V;
    fn not(&mut self, a: Self::V) -> Self::V;
    fn and(&mut self, a: Self::V, b: Self::V) -> Self::V;
    fn or(&mut self, a: Self::V, b: Self::V) -> Self::V;
    fn xor(&mut self, a: Self::V, b: Self::V) -> Self::V;
}

struct Words;

impl Algebra for Words {
    type V = u64;
    fn constant(&mut self, v: bool) -> u64 {
        if v { u64::MAX } else { 0 }
    }
    fn not(&mut self, a: u64) -> u64 {
        !a
    }
    fn and(&mut self, a: u64, b: u64) -> u64 {
        a & b
    }
    fn or(&mut self, a: u64, b: u64) -> u64 {
        a | b
    }
    fn xor(&mut self, a: u64, b: u64) -> u64 {
        a ^ b
    }
}

struct AigBuild<'a>(&'a mut Aig);

impl Algebra for AigBuild<'_> {
    type V = AigLit;
    fn constant(&mut self, v: bool) -> AigLit {
        if v { AigLit::TRUE } else { AigLit::FALSE }
    }
    fn not(&mut self, a: AigLit) -> AigLit {
        !a
    }
    fn and(&mut self, a: AigLit, b: AigLit) -> AigLit {
        self.0.and(a, b)
    }
    fn or(&mut self, a: AigLit, b: AigLit) -> AigLit {
        self.0.or(a, b)
    }
    fn xor(&mut self, a: AigLit, b: AigLit) -> AigLit {
        self.0.xor(a, b)
    }
}

impl Expr {
    /// The constant `value` over no variables.
    #[must_use]
    pub fn constant(value: bool) -> Self {
        Self {
            ops: vec![ExprOp::Const(value)],
            num_vars: 0,
        }
    }

    /// Builds an expression from a postfix program over variables
    /// `0..num_vars`; `None` if the program is not well formed or uses a
    /// variable `≥ num_vars`.
    ///
    /// Complexity: `O(ops.len())`.
    #[must_use]
    pub fn from_ops(ops: Vec<ExprOp>, num_vars: u32) -> Option<Self> {
        let mut depth = 0usize;
        for op in &ops {
            match *op {
                ExprOp::Const(_) => depth += 1,
                ExprOp::Var(v) => {
                    if u32::from(v) >= num_vars {
                        return None;
                    }
                    depth += 1;
                }
                ExprOp::Not => {
                    if depth == 0 {
                        return None;
                    }
                }
                ExprOp::And | ExprOp::Or | ExprOp::Xor => {
                    if depth < 2 {
                        return None;
                    }
                    depth -= 1;
                }
            }
        }
        (depth == 1).then_some(Self { ops, num_vars })
    }

    /// The postfix program.
    #[must_use]
    pub fn ops(&self) -> &[ExprOp] {
        &self.ops
    }

    /// Number of variables the expression is defined over (some may not
    /// occur).
    #[must_use]
    pub fn num_vars(&self) -> u32 {
        self.num_vars
    }

    /// The same expression with variable `i` renamed to `map[i]` over
    /// `num_vars` variables; `None` if `map` is too short or names a
    /// variable `≥ num_vars`.
    ///
    /// Complexity: `O(ops.len())`.
    #[must_use]
    pub fn remap(&self, map: &[u8], num_vars: u32) -> Option<Self> {
        let ops = self
            .ops
            .iter()
            .map(|&op| match op {
                ExprOp::Var(v) => map.get(usize::from(v)).map(|&m| ExprOp::Var(m)),
                other => Some(other),
            })
            .collect::<Option<Vec<_>>>()?;
        Self::from_ops(ops, num_vars)
    }

    fn eval<A: Algebra>(&self, alg: &mut A, inputs: &[A::V]) -> A::V {
        let mut stack: Vec<A::V> = Vec::with_capacity(self.ops.len());
        for &op in &self.ops {
            // Well-formedness (checked at construction) guarantees the
            // pops below succeed; the fallbacks are never taken.
            let v = match op {
                ExprOp::Const(c) => alg.constant(c),
                ExprOp::Var(i) => match inputs.get(usize::from(i)) {
                    Some(&v) => v,
                    None => alg.constant(false),
                },
                ExprOp::Not => {
                    let a = stack.pop().unwrap_or_else(|| alg.constant(false));
                    alg.not(a)
                }
                ExprOp::And | ExprOp::Or | ExprOp::Xor => {
                    let b = stack.pop().unwrap_or_else(|| alg.constant(false));
                    let a = stack.pop().unwrap_or_else(|| alg.constant(false));
                    match op {
                        ExprOp::And => alg.and(a, b),
                        ExprOp::Or => alg.or(a, b),
                        _ => alg.xor(a, b),
                    }
                }
            };
            stack.push(v);
        }
        stack.pop().unwrap_or_else(|| alg.constant(false))
    }

    /// The function as a 6-variable truth table (variable `i` is bit `i`
    /// of the minterm index, as in [`eda_ir::tt`]); variables `≥ 6` read as
    /// constant 0. A function of fewer than 6 variables comes out
    /// replicated.
    ///
    /// Complexity: `O(ops.len())`.
    #[must_use]
    pub fn truth(&self) -> u64 {
        let inputs: Vec<u64> = (0..self.num_vars as usize)
            .map(|i| VAR_MASKS.get(i).copied().unwrap_or(0))
            .collect();
        self.eval(&mut Words, &inputs)
    }

    /// Evaluates the expression with 64 patterns at once: `inputs[i]` holds
    /// the values of variable `i`.
    ///
    /// Complexity: `O(ops.len())`.
    #[must_use]
    pub fn eval_words(&self, inputs: &[u64]) -> u64 {
        self.eval(&mut Words, inputs)
    }

    /// Builds the expression in `aig` over the literals `inputs` (variable
    /// `i` = `inputs[i]`, missing ones read as constant 0) and returns the
    /// result literal.
    ///
    /// Complexity: `O(ops.len())` AIG operations.
    pub fn build(&self, aig: &mut Aig, inputs: &[AigLit]) -> AigLit {
        self.eval(&mut AigBuild(aig), inputs)
    }

    /// Writes the expression in genlib syntax, fully parenthesised, naming
    /// variable `i` by `names[i]` (`x<i>` if missing).
    ///
    /// Complexity: `O(ops.len() + output)`.
    #[must_use]
    pub fn to_genlib(&self, names: &[&str]) -> String {
        let mut stack: Vec<String> = Vec::new();
        for &op in &self.ops {
            let s = match op {
                ExprOp::Const(c) => (if c { "CONST1" } else { "CONST0" }).to_string(),
                ExprOp::Var(i) => names
                    .get(usize::from(i))
                    .map_or_else(|| format!("x{i}"), |n| (*n).to_string()),
                ExprOp::Not => format!("!{}", stack.pop().unwrap_or_default()),
                ExprOp::And | ExprOp::Or | ExprOp::Xor => {
                    let b = stack.pop().unwrap_or_default();
                    let a = stack.pop().unwrap_or_default();
                    let o = match op {
                        ExprOp::And => '*',
                        ExprOp::Or => '+',
                        _ => '^',
                    };
                    format!("({a}{o}{b})")
                }
            };
            stack.push(s);
        }
        stack.pop().unwrap_or_default()
    }
}

/// A parsed expression with its variables in order of first appearance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedExpr {
    /// The expression; variable `i` is `vars[i]`.
    pub expr: Expr,
    /// Variable names and the span of their first occurrence.
    pub vars: Vec<(String, Span)>,
}

/// Characters that end a variable name.
fn is_name_char(c: u8) -> bool {
    !matches!(
        c,
        b'!' | b'\'' | b'*' | b'&' | b'+' | b'|' | b'^' | b'(' | b')' | b';' | b'=' | b'#'
    ) && !c.is_ascii_whitespace()
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum StackOp {
    Open(u32),
    Not,
    And,
    Xor,
    Or,
}

impl StackOp {
    fn prec(self) -> u8 {
        match self {
            Self::Open(_) => 0,
            Self::Or => 1,
            Self::Xor => 2,
            Self::And => 3,
            Self::Not => 4,
        }
    }
    fn emit(self) -> Option<ExprOp> {
        match self {
            Self::Open(_) => None,
            Self::Not => Some(ExprOp::Not),
            Self::And => Some(ExprOp::And),
            Self::Xor => Some(ExprOp::Xor),
            Self::Or => Some(ExprOp::Or),
        }
    }
}

/// Maximum number of distinct variables of one expression.
pub const MAX_EXPR_VARS: usize = 256;

/// Parses a genlib expression. `text` starts at byte `base` of `file`;
/// spans in the result and in errors point there.
///
/// Iterative (shunting-yard); complexity `O(n)` time and memory for `n`
/// bytes, independent of the nesting depth.
///
/// # Errors
/// A diagnostic (code `GENLIB010`) pointing at the offending character:
/// an unexpected character, a missing operand or operator, unbalanced
/// parentheses, an empty expression, or more than [`MAX_EXPR_VARS`]
/// variables.
pub fn parse_expr(text: &str, file: FileId, base: u32) -> Result<ParsedExpr, Diagnostic> {
    let bytes = text.as_bytes();
    let span = |s: usize, e: usize| Span::new(file, base + s as u32, base + e as u32);
    let err = |s: usize, e: usize, msg: &str, label: &str| {
        Diagnostic::error(msg.to_string())
            .with_code("GENLIB010")
            .with_primary(span(s, e), label.to_string())
    };
    let mut out: Vec<ExprOp> = Vec::new();
    let mut ops: Vec<StackOp> = Vec::new();
    let mut vars: Vec<(String, Span)> = Vec::new();
    let mut expect_operand = true;
    let mut i = 0usize;
    // Pops operators of precedence `>= prec` (all are left-associative
    // except the prefix complement, which never waits for a right operand).
    let pop_while = |ops: &mut Vec<StackOp>, out: &mut Vec<ExprOp>, prec: u8| {
        while let Some(&top) = ops.last() {
            if top.prec() < prec || matches!(top, StackOp::Open(_)) {
                break;
            }
            ops.pop();
            if let Some(e) = top.emit() {
                out.push(e);
            }
        }
    };
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match c {
            b'(' | b'!' => {
                if !expect_operand {
                    // Juxtaposition: implicit AND.
                    pop_while(&mut ops, &mut out, StackOp::And.prec());
                    ops.push(StackOp::And);
                }
                ops.push(if c == b'(' {
                    StackOp::Open(i as u32)
                } else {
                    StackOp::Not
                });
                expect_operand = true;
                i += 1;
            }
            b'\'' => {
                if expect_operand {
                    return Err(err(
                        i,
                        i + 1,
                        "complement without an operand",
                        "nothing to complement",
                    ));
                }
                out.push(ExprOp::Not);
                i += 1;
            }
            b'*' | b'&' | b'+' | b'|' | b'^' => {
                if expect_operand {
                    return Err(err(
                        i,
                        i + 1,
                        "operator without a left operand",
                        "expected a variable or `(` before this",
                    ));
                }
                let op = match c {
                    b'*' | b'&' => StackOp::And,
                    b'^' => StackOp::Xor,
                    _ => StackOp::Or,
                };
                pop_while(&mut ops, &mut out, op.prec());
                ops.push(op);
                expect_operand = true;
                i += 1;
            }
            b')' => {
                if expect_operand {
                    return Err(err(
                        i,
                        i + 1,
                        "missing operand before `)`",
                        "expected a variable or `(` before this",
                    ));
                }
                pop_while(&mut ops, &mut out, 0);
                if !matches!(ops.pop(), Some(StackOp::Open(_))) {
                    return Err(err(i, i + 1, "unbalanced `)`", "no matching `(`"));
                }
                i += 1;
            }
            _ if is_name_char(c) => {
                let start = i;
                while i < bytes.len() && is_name_char(bytes[i]) {
                    i += 1;
                }
                let name = &text[start..i];
                if !expect_operand {
                    pop_while(&mut ops, &mut out, StackOp::And.prec());
                    ops.push(StackOp::And);
                }
                let op = match name {
                    "CONST0" => ExprOp::Const(false),
                    "CONST1" => ExprOp::Const(true),
                    _ => {
                        let v = if let Some(v) = vars.iter().position(|(n, _)| n == name) {
                            v
                        } else {
                            if vars.len() == MAX_EXPR_VARS {
                                return Err(err(
                                    start,
                                    i,
                                    "too many variables",
                                    "the 257th distinct variable",
                                ));
                            }
                            vars.push((name.to_string(), span(start, i)));
                            vars.len() - 1
                        };
                        ExprOp::Var(v as u8)
                    }
                };
                out.push(op);
                expect_operand = false;
            }
            _ => {
                // Only `;`, `=` and `#` reach here (they end a name but are
                // not operators). Point at the whole character.
                let len = text[i..].chars().next().map_or(1, char::len_utf8);
                return Err(err(
                    i,
                    i + len,
                    "unexpected character in an expression",
                    "not an operator or a name",
                ));
            }
        }
    }
    if expect_operand {
        let at = bytes.len();
        let msg = if out.is_empty() && ops.is_empty() {
            "empty expression"
        } else {
            "expression ends without an operand"
        };
        return Err(err(at, at, msg, "expected a variable, a constant or `(`"));
    }
    while let Some(top) = ops.pop() {
        match top {
            StackOp::Open(at) => {
                let at = at as usize;
                return Err(err(at, at + 1, "unbalanced `(`", "not closed"));
            }
            other => {
                if let Some(e) = other.emit() {
                    out.push(e);
                }
            }
        }
    }
    let num_vars = vars.len() as u32;
    let expr = Expr::from_ops(out, num_vars)
        .ok_or_else(|| err(0, bytes.len(), "malformed expression", "here"))?;
    Ok(ParsedExpr { expr, vars })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn tt(s: &str) -> (u64, Vec<String>) {
        let p = parse_expr(s, FileId::from_raw(0), 0).unwrap();
        (p.expr.truth(), p.vars.into_iter().map(|v| v.0).collect())
    }

    const A: u64 = VAR_MASKS[0];
    const B: u64 = VAR_MASKS[1];
    const C: u64 = VAR_MASKS[2];

    #[test]
    fn operators_and_precedence() {
        assert_eq!(tt("a*b").0, A & B);
        assert_eq!(tt("a&b").0, A & B);
        assert_eq!(tt("a b").0, A & B);
        assert_eq!(tt("a+b").0, A | B);
        assert_eq!(tt("a|b").0, A | B);
        assert_eq!(tt("a^b").0, A ^ B);
        assert_eq!(tt("!a").0, !A);
        assert_eq!(tt("a'").0, !A);
        assert_eq!(tt("a+b*c").0, A | (B & C));
        assert_eq!(tt("a^b*c").0, A ^ (B & C));
        assert_eq!(tt("a+b^c").0, A | (B ^ C));
        assert_eq!(tt("!(a+b)").0, !(A | B));
        assert_eq!(tt("(a+b)'").0, !(A | B));
        assert_eq!(tt("!a*b").0, !A & B);
        assert_eq!(tt("a b' c").0, A & !B & C);
        assert_eq!(tt("a(b+c)").0, A & (B | C));
        assert_eq!(tt("(a)(b)").0, A & B);
        assert_eq!(tt("a !b").0, A & !B);
        assert_eq!(tt("a''").0, A);
        assert_eq!(tt("!!a").0, A);
        assert_eq!(tt("CONST0").0, 0);
        assert_eq!(tt("CONST1").0, u64::MAX);
        assert_eq!(tt("a*CONST1").0, A);
        let (t, v) = tt("  y1 * x0 + !y1 * D[2] ");
        assert_eq!(v, ["y1", "x0", "D[2]"]);
        assert_eq!(t, (A & B) | (!A & C));
    }

    #[test]
    fn deep_nesting_is_iterative() {
        let n = 200_000;
        let s = format!("{}a{}", "(".repeat(n), ")".repeat(n));
        assert_eq!(tt(&s).0, A);
        let s = format!("{}a", "!".repeat(n));
        assert_eq!(tt(&s).0, A);
        let s = (0..n).map(|_| "a").collect::<Vec<_>>().join("^");
        assert_eq!(tt(&s).0, 0);
    }

    #[test]
    fn errors_point_at_the_problem() {
        let f = FileId::from_raw(0);
        for (s, at) in [
            ("a*", 2),
            ("*a", 0),
            ("(a+b", 0),
            ("a+b)", 3),
            ("", 0),
            ("a+;", 2),
            ("'a", 0),
            ("a+()", 3),
        ] {
            let e = parse_expr(s, f, 10).unwrap_err();
            assert_eq!(e.code.as_deref(), Some("GENLIB010"), "{s}");
            assert_eq!(e.primary_span().unwrap().start, 10 + at, "{s}: {e:?}");
        }
    }

    #[test]
    fn round_trip_through_genlib_text() {
        let p = parse_expr("!(a*b + c') ^ d", FileId::from_raw(0), 0).unwrap();
        let names: Vec<&str> = p.vars.iter().map(|v| v.0.as_str()).collect();
        let s = p.expr.to_genlib(&names);
        let q = parse_expr(&s, FileId::from_raw(0), 0).unwrap();
        assert_eq!(p.expr.truth(), q.expr.truth());
    }

    #[test]
    fn from_ops_rejects_malformed_programs() {
        assert!(Expr::from_ops(vec![ExprOp::And], 0).is_none());
        assert!(Expr::from_ops(vec![ExprOp::Var(0), ExprOp::Var(0)], 1).is_none());
        assert!(Expr::from_ops(vec![ExprOp::Var(1)], 1).is_none());
        assert!(Expr::from_ops(vec![], 0).is_none());
        let e = Expr::from_ops(vec![ExprOp::Var(0), ExprOp::Var(1), ExprOp::Xor], 2).unwrap();
        assert_eq!(e.truth(), A ^ B);
        let r = e.remap(&[1, 0], 2).unwrap();
        assert_eq!(r.truth(), A ^ B);
        let mut aig = Aig::new();
        let x = aig.add_inputs(2);
        let l = e.build(&mut aig, &x);
        aig.add_output(l);
        assert_eq!(aig.num_ands(), 3);
    }
}
