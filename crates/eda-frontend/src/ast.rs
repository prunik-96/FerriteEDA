//! Abstract syntax tree.
//!
//! Flat arenas indexed by typed `u32` ids (ADR-002): every node kind lives
//! in one `IndexVec` of [`Ast`], children are ids, and child lists are
//! [`List`]s — ranges into one pool per element type. The tree has no
//! `Box`es, so building, cloning, comparing and dropping it never recurse,
//! whatever the input's nesting. Names are [`Symbol`]s of [`Ast::names`].
//! Every node has a [`Span`] at its user-visible location (macro call
//! sites for expanded text; see [`crate::Token`]).
//!
//! Grammar references are IEEE 1364-2005 (Annex A) and IEEE 1800-2017
//! (Annex A) section numbers.

use crate::preproc::DirectiveState;
use crate::token::Language;
use eda_core::{FileId, Idx, IndexVec, Interner, Span, Symbol};
use std::fmt;
use std::marker::PhantomData;

eda_core::define_index! {
    /// An expression.
    pub struct ExprId;
}
eda_core::define_index! {
    /// A statement.
    pub struct StmtId;
}
eda_core::define_index! {
    /// A module item, generate item or top-level item.
    pub struct ItemId;
}
eda_core::define_index! {
    /// A module.
    pub struct ModuleId;
}
eda_core::define_index! {
    /// A data type.
    pub struct TypeId;
}
eda_core::define_index! {
    /// A packed or unpacked dimension.
    pub struct DimId;
}
eda_core::define_index! {
    /// One declared name (with dimensions and initialiser).
    pub struct DeclId;
}
eda_core::define_index! {
    /// A port of a module, function or task header.
    pub struct PortId;
}
eda_core::define_index! {
    /// A port connection or parameter assignment of an instance.
    pub struct ConnId;
}
eda_core::define_index! {
    /// One instance of a module or gate instantiation.
    pub struct InstId;
}
eda_core::define_index! {
    /// A `case` item of a statement.
    pub struct CaseItemId;
}
eda_core::define_index! {
    /// A `case` arm of a generate `case`.
    pub struct GenArmId;
}
eda_core::define_index! {
    /// An attribute `(* name = value *)`.
    pub struct AttrId;
}
eda_core::define_index! {
    /// One event expression of an event control.
    pub struct EventId;
}
eda_core::define_index! {
    /// A timing control (`#delay`, `@event`).
    pub struct TimingId;
}
eda_core::define_index! {
    /// An `enum` member.
    pub struct EnumMemberId;
}
eda_core::define_index! {
    /// One `lhs = rhs` of a continuous assignment.
    pub struct NetAssignId;
}
eda_core::define_index! {
    /// A delay `#d` / `#(d1, d2, d3)` of a net, gate or continuous assignment.
    pub struct DelayId;
}

/// A list of ids stored contiguously in the pool of `T` (see
/// [`Ast::list`]).
pub struct List<T> {
    start: u32,
    len: u32,
    _t: PhantomData<fn() -> T>,
}

impl<T> List<T> {
    /// The empty list.
    pub const EMPTY: Self = Self {
        start: 0,
        len: 0,
        _t: PhantomData,
    };

    /// Number of elements.
    #[must_use]
    pub fn len(self) -> usize {
        self.len as usize
    }

    /// `true` if empty.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.len == 0
    }
}

impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for List<T> {}
impl<T> PartialEq for List<T> {
    fn eq(&self, o: &Self) -> bool {
        self.start == o.start && self.len == o.len
    }
}
impl<T> Eq for List<T> {}
impl<T> std::hash::Hash for List<T> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.start.hash(h);
        self.len.hash(h);
    }
}
impl<T> fmt::Debug for List<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "List[{}..+{}]", self.start, self.len)
    }
}
impl<T> Default for List<T> {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// An identifier with its location.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Ident {
    /// Name (escaped identifiers without the `\`).
    pub name: Symbol,
    /// Location.
    pub span: Span,
}

// ------------------------------------------------------------ expressions

/// Unary operators (1364-2005 §5.1, Table 5-1).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `!`
    LogNot,
    /// `~`
    BitNot,
    /// `&` (reduction)
    RedAnd,
    /// `~&`
    RedNand,
    /// `|`
    RedOr,
    /// `~|`
    RedNor,
    /// `^`
    RedXor,
    /// `~^` or `^~`
    RedXnor,
}

impl UnaryOp {
    /// Source text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plus => "+",
            Self::Minus => "-",
            Self::LogNot => "!",
            Self::BitNot => "~",
            Self::RedAnd => "&",
            Self::RedNand => "~&",
            Self::RedOr => "|",
            Self::RedNor => "~|",
            Self::RedXor => "^",
            Self::RedXnor => "~^",
        }
    }
}

/// Binary operators (1364-2005 §5.1, Table 5-1; SV wildcard equality).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// `**`
    Pow,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `%`
    Mod,
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `<<`
    Shl,
    /// `>>`
    Shr,
    /// `<<<`
    AShl,
    /// `>>>`
    AShr,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `===`
    CaseEq,
    /// `!==`
    CaseNe,
    /// `==?`
    WildEq,
    /// `!=?`
    WildNe,
    /// `&`
    BitAnd,
    /// `^`
    BitXor,
    /// `~^` or `^~`
    BitXnor,
    /// `|`
    BitOr,
    /// `&&`
    LogAnd,
    /// `||`
    LogOr,
}

impl BinaryOp {
    /// Binding strength, higher binds tighter (1364-2005 Table 5-4; all
    /// binary operators associate left). Unary operators bind tighter
    /// than every binary operator; the conditional operator (precedence 1)
    /// is lowest and right-associative.
    #[must_use]
    pub fn precedence(self) -> u8 {
        match self {
            Self::Pow => 12,
            Self::Mul | Self::Div | Self::Mod => 11,
            Self::Add | Self::Sub => 10,
            Self::Shl | Self::Shr | Self::AShl | Self::AShr => 9,
            Self::Lt | Self::Le | Self::Gt | Self::Ge => 8,
            Self::Eq | Self::Ne | Self::CaseEq | Self::CaseNe | Self::WildEq | Self::WildNe => 7,
            Self::BitAnd => 6,
            Self::BitXor | Self::BitXnor => 5,
            Self::BitOr => 4,
            Self::LogAnd => 3,
            Self::LogOr => 2,
        }
    }

    /// Source text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pow => "**",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Mod => "%",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::AShl => "<<<",
            Self::AShr => ">>>",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::CaseEq => "===",
            Self::CaseNe => "!==",
            Self::WildEq => "==?",
            Self::WildNe => "!=?",
            Self::BitAnd => "&",
            Self::BitXor => "^",
            Self::BitXnor => "~^",
            Self::BitOr => "|",
            Self::LogAnd => "&&",
            Self::LogOr => "||",
        }
    }
}

/// Radix of a literal.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Base {
    /// `'b`
    Binary,
    /// `'o`
    Octal,
    /// `'d` or a plain decimal number
    Decimal,
    /// `'h`
    Hex,
}

/// An integer literal (1364-2005 §3.5.1).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Number {
    /// Explicit size in bits (`8'h…`), checked to be in `1..=2^24`.
    pub size: Option<u32>,
    /// `'s` given, or a plain decimal number (which is signed).
    pub signed: bool,
    /// Radix.
    pub base: Base,
    /// `false` for a plain decimal number (`42`): 32-bit signed integer.
    pub based: bool,
    /// Digits as written (underscores kept, `x`/`z`/`?` allowed, checked
    /// against the base).
    pub digits: Symbol,
}

/// Kind of a part-select (1364-2005 §5.2.1).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SliceKind {
    /// `[msb:lsb]`
    Range,
    /// `[base+:width]`
    PlusUp,
    /// `[base-:width]`
    MinusDown,
}

/// Target of a cast `t'(e)` (1800-2017 §6.24).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CastTarget {
    /// A size or type name given as an expression (`8'(x)`, `W'(x)`,
    /// `my_t'(x)`): constant or type, resolved at elaboration.
    Expr(ExprId),
    /// A built-in type (`logic'(x)`, `int'(x)`).
    Type(TypeId),
    /// `signed'(x)`
    Signed,
    /// `unsigned'(x)`
    Unsigned,
}

/// Expression kinds (1364-2005 §5, A.8).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExprKind {
    /// Simple identifier.
    Ident(Symbol),
    /// Integer literal.
    Number(Number),
    /// `'0`, `'1`, `'x`, `'z` (the character, lower case).
    UnbasedUnsized(u8),
    /// Real literal (text as written).
    Real(Symbol),
    /// String literal (raw contents).
    Str(Symbol),
    /// Unary operation.
    Unary {
        /// Operator.
        op: UnaryOp,
        /// Operand.
        operand: ExprId,
    },
    /// Binary operation.
    Binary {
        /// Operator.
        op: BinaryOp,
        /// Left operand.
        lhs: ExprId,
        /// Right operand.
        rhs: ExprId,
    },
    /// `cond ? then : else`.
    Cond {
        /// Condition.
        cond: ExprId,
        /// Value if true.
        then_e: ExprId,
        /// Value if false.
        else_e: ExprId,
    },
    /// `{a, b, …}`.
    Concat(List<ExprId>),
    /// `{count{a, b, …}}`; `value` is the inner [`ExprKind::Concat`].
    Replicate {
        /// Replication count.
        count: ExprId,
        /// Replicated concatenation.
        value: ExprId,
    },
    /// `base[index]`.
    Index {
        /// Indexed expression.
        base: ExprId,
        /// Index.
        index: ExprId,
    },
    /// `base[left:right]`, `base[left+:right]`, `base[left-:right]`.
    Slice {
        /// Selected expression.
        base: ExprId,
        /// Kind.
        kind: SliceKind,
        /// MSB or base index.
        left: ExprId,
        /// LSB or width.
        right: ExprId,
    },
    /// `base.name` (hierarchical name or generate-scope member).
    Member {
        /// Scope.
        base: ExprId,
        /// Member.
        name: Ident,
    },
    /// User function call `callee(args)`; `callee` is an identifier or
    /// member expression.
    Call {
        /// Called function.
        callee: ExprId,
        /// Arguments ([`ExprKind::Empty`] for omitted ones).
        args: List<ExprId>,
    },
    /// System function call `$name(args)` or `$name` without parentheses.
    SysCall {
        /// Name with `$`.
        name: Symbol,
        /// Arguments.
        args: List<ExprId>,
        /// `true` if written with parentheses.
        parens: bool,
    },
    /// Cast `target'(expr)`.
    Cast {
        /// Cast target.
        target: CastTarget,
        /// Operand.
        expr: ExprId,
    },
    /// `min:typ:max` (1364-2005 §5.3).
    MinTypMax {
        /// Minimum.
        min: ExprId,
        /// Typical.
        typ: ExprId,
        /// Maximum.
        max: ExprId,
    },
    /// An omitted argument (`f(a, , b)`).
    Empty,
}

/// An expression node.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Expr {
    /// Kind.
    pub kind: ExprKind,
    /// Location.
    pub span: Span,
}

// ------------------------------------------------------------------ types

/// Signedness given explicitly.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Signing {
    /// `signed`
    Signed,
    /// `unsigned`
    Unsigned,
}

/// Data type kinds (1364-2005 A.2.2.1, 1800-2017 §6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TypeKind {
    /// No type keyword (nets, ports and parameters with only signing or
    /// ranges).
    Implicit,
    /// `reg`
    Reg,
    /// `logic`
    Logic,
    /// `bit`
    Bit,
    /// `integer`
    Integer,
    /// `int`
    Int,
    /// `shortint`
    Shortint,
    /// `longint`
    Longint,
    /// `byte`
    Byte,
    /// `time`
    Time,
    /// `real`
    Real,
    /// `shortreal`
    Shortreal,
    /// `realtime`
    Realtime,
    /// `string`
    String,
    /// `event`
    Event,
    /// `void` (function return type)
    Void,
    /// A `typedef` name.
    Named(Ident),
    /// `enum [base] { members }`.
    Enum {
        /// Base type, `TypeId::INVALID` for the default `int`.
        base: TypeId,
        /// Members.
        members: List<EnumMemberId>,
    },
}

/// A data type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct DataType {
    /// Kind.
    pub kind: TypeKind,
    /// Explicit `signed`/`unsigned`.
    pub signing: Option<Signing>,
    /// Packed dimensions, outermost first.
    pub packed: List<DimId>,
    /// Location (zero-width for implicit types).
    pub span: Span,
}

/// Dimension kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DimKind {
    /// `[left:right]`
    Range {
        /// Left bound.
        left: ExprId,
        /// Right bound.
        right: ExprId,
    },
    /// `[size]` (unpacked, SystemVerilog: `[0:size-1]`).
    Size(ExprId),
}

/// A packed or unpacked dimension.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Dimension {
    /// Kind.
    pub kind: DimKind,
    /// Location.
    pub span: Span,
}

/// An `enum` member `name [= value]`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EnumMember {
    /// Name.
    pub name: Ident,
    /// Explicit value.
    pub init: Option<ExprId>,
    /// Location.
    pub span: Span,
}

// ----------------------------------------------------------- declarations

/// Net types (1364-2005 §4.6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NetKind {
    /// `wire`
    Wire,
    /// `tri`
    Tri,
    /// `tri0`
    Tri0,
    /// `tri1`
    Tri1,
    /// `wand`
    Wand,
    /// `wor`
    Wor,
    /// `triand`
    Triand,
    /// `trior`
    Trior,
    /// `trireg`
    Trireg,
    /// `supply0`
    Supply0,
    /// `supply1`
    Supply1,
    /// `uwire`
    Uwire,
}

/// Declaration kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DeclKind {
    /// Net.
    Net(NetKind),
    /// Variable (`reg`, `integer`, `logic`, ..., or `var`).
    Var,
    /// `parameter`
    Param,
    /// `localparam`
    Localparam,
    /// `specparam`
    Specparam,
    /// `genvar`
    Genvar,
}

/// One declared name.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Declarator {
    /// Name.
    pub name: Ident,
    /// Unpacked dimensions.
    pub dims: List<DimId>,
    /// Initialiser or parameter value.
    pub init: Option<ExprId>,
    /// Location.
    pub span: Span,
}

/// A net, variable, parameter or genvar declaration.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Decl {
    /// Kind.
    pub kind: DeclKind,
    /// Data type (shared by all names).
    pub ty: TypeId,
    /// Declared names.
    pub names: List<DeclId>,
    /// Net delay.
    pub delay: Option<DelayId>,
}

/// Port direction.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PortDir {
    /// `input`
    Input,
    /// `output`
    Output,
    /// `inout`
    Inout,
}

/// A port declaration in a module body, function or task (non-ANSI style).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PortDecl {
    /// Direction.
    pub dir: PortDir,
    /// Explicit net type.
    pub net: Option<NetKind>,
    /// `true` if the port is a variable (`reg`, `logic`, a variable type or `var`).
    pub var: bool,
    /// Data type.
    pub ty: TypeId,
    /// Declared names.
    pub names: List<DeclId>,
}

/// A port in a module/function/task header.
///
/// ANSI ports (1364-2005 §12.3.4) have `dir`/`ty` set, with omitted
/// direction and type already inherited from the previous port. Non-ANSI
/// ports have `dir = None`, `ty = TypeId::INVALID` and either a `name`
/// (simple port), an `expr` (port expression such as `a[3:0]` or
/// `{a, b}`), or both (`.name(expr)`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Port {
    /// Direction (ANSI).
    pub dir: Option<PortDir>,
    /// Explicit net type (ANSI).
    pub net: Option<NetKind>,
    /// Variable port (ANSI).
    pub var: bool,
    /// Data type (ANSI), else `TypeId::INVALID`.
    pub ty: TypeId,
    /// Port name.
    pub name: Option<Ident>,
    /// Unpacked dimensions (ANSI).
    pub dims: List<DimId>,
    /// Default value `= expr` (ANSI, SystemVerilog).
    pub default: Option<ExprId>,
    /// Port expression (non-ANSI).
    pub expr: Option<ExprId>,
    /// Attributes.
    pub attrs: List<AttrId>,
    /// Location.
    pub span: Span,
}

// ------------------------------------------------------------------ items

/// `module` or `macromodule`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ModuleKind {
    /// `module`
    Module,
    /// `macromodule`
    Macromodule,
}

/// A module declaration (1364-2005 §12.1).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Module {
    /// `module` or `macromodule`.
    pub kind: ModuleKind,
    /// Name.
    pub name: Ident,
    /// Header parameters `#(...)`: [`ItemKind::Decl`] items.
    pub params: List<ItemId>,
    /// Header ports.
    pub ports: List<PortId>,
    /// `true` for an ANSI-style header.
    pub ansi: bool,
    /// Body items.
    pub items: List<ItemId>,
    /// Directive state at the `module` keyword.
    pub directives: DirectiveState,
    /// Attributes.
    pub attrs: List<AttrId>,
    /// `endmodule : label`.
    pub end_label: Option<Ident>,
    /// Location from `module` to `endmodule`.
    pub span: Span,
}

/// `always` flavours (1800-2017 §9.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum AlwaysKind {
    /// `always`
    Always,
    /// `always_comb`
    Comb,
    /// `always_ff`
    Ff,
    /// `always_latch`
    Latch,
}

/// A function or task declaration (1364-2005 §10).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Subroutine {
    /// Name.
    pub name: Ident,
    /// `automatic`.
    pub automatic: bool,
    /// Return type (functions), `TypeId::INVALID` for tasks.
    pub ret: TypeId,
    /// ANSI-style ports.
    pub ports: List<PortId>,
    /// Declarations before the statements (incl. non-ANSI `input`…).
    pub decls: List<ItemId>,
    /// Statements.
    pub body: List<StmtId>,
    /// `endfunction : label`.
    pub end_label: Option<Ident>,
}

/// Port connection / parameter assignment kinds (1364-2005 §12.3.6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ConnKind {
    /// By position (`expr` is `None` for an empty slot).
    Ordered,
    /// `.name(expr)` (`expr` is `None` for `.name()`).
    Named,
    /// `.name` (SystemVerilog implicit, equivalent to `.name(name)`).
    Implicit,
    /// `.*` (SystemVerilog wildcard).
    Wildcard,
}

/// A port connection or parameter value.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Conn {
    /// Kind.
    pub kind: ConnKind,
    /// Port or parameter name.
    pub name: Option<Ident>,
    /// Connected expression.
    pub expr: Option<ExprId>,
    /// Attributes.
    pub attrs: List<AttrId>,
    /// Location.
    pub span: Span,
}

/// One instance `name [dims] (connections)`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Instance {
    /// Instance name (optional for gates).
    pub name: Option<Ident>,
    /// Instance array dimensions.
    pub dims: List<DimId>,
    /// Connections.
    pub conns: List<ConnId>,
    /// Location.
    pub span: Span,
}

/// Built-in gate and switch primitives (1364-2005 §7).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum GateKind {
    /// `and`
    And,
    /// `nand`
    Nand,
    /// `or`
    Or,
    /// `nor`
    Nor,
    /// `xor`
    Xor,
    /// `xnor`
    Xnor,
    /// `buf`
    Buf,
    /// `not`
    Not,
    /// `bufif0`
    Bufif0,
    /// `bufif1`
    Bufif1,
    /// `notif0`
    Notif0,
    /// `notif1`
    Notif1,
    /// `pullup`
    Pullup,
    /// `pulldown`
    Pulldown,
    /// MOS and bidirectional switches (`nmos`, `cmos`, `tran`, …).
    Switch(crate::token::Kw),
}

/// A delay `#d` or `#(d1, d2, d3)`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Delay {
    /// One to three delay values.
    pub values: List<ExprId>,
    /// Location.
    pub span: Span,
}

/// One `lhs = rhs` of a continuous assignment.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct NetAssign {
    /// Target.
    pub lhs: ExprId,
    /// Value.
    pub rhs: ExprId,
    /// Location.
    pub span: Span,
}

/// Assignment operators (1800-2017 §11.4.1); `Eq` is plain `=`/`<=`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum AssignOp {
    /// `=` or `<=`
    Eq,
    /// `+=`
    Add,
    /// `-=`
    Sub,
    /// `*=`
    Mul,
    /// `/=`
    Div,
    /// `%=`
    Mod,
    /// `&=`
    And,
    /// `|=`
    Or,
    /// `^=`
    Xor,
    /// `<<=`
    Shl,
    /// `>>=`
    Shr,
    /// `<<<=`
    AShl,
    /// `>>>=`
    AShr,
}

impl AssignOp {
    /// The binary operator of a compound assignment.
    #[must_use]
    pub fn binary(self) -> Option<BinaryOp> {
        Some(match self {
            Self::Eq => return None,
            Self::Add => BinaryOp::Add,
            Self::Sub => BinaryOp::Sub,
            Self::Mul => BinaryOp::Mul,
            Self::Div => BinaryOp::Div,
            Self::Mod => BinaryOp::Mod,
            Self::And => BinaryOp::BitAnd,
            Self::Or => BinaryOp::BitOr,
            Self::Xor => BinaryOp::BitXor,
            Self::Shl => BinaryOp::Shl,
            Self::Shr => BinaryOp::Shr,
            Self::AShl => BinaryOp::AShl,
            Self::AShr => BinaryOp::AShr,
        })
    }
}

/// The step of a generate `for` loop.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct GenStep {
    /// Assigned genvar.
    pub var: Ident,
    /// `=`, a compound operator, or `None` for `++`/`--`.
    pub op: Option<AssignOp>,
    /// Value (`None` for `++`/`--`).
    pub value: Option<ExprId>,
    /// `true` for `++` (only meaningful when `op` is `None`).
    pub inc: bool,
}

/// One arm of a generate `case`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct GenArm {
    /// Labels; empty for `default`.
    pub labels: List<ExprId>,
    /// Generated item.
    pub item: ItemId,
    /// Location.
    pub span: Span,
}

/// Assertion kinds (1800-2017 §16).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum AssertKind {
    /// `assert`
    Assert,
    /// `assume`
    Assume,
    /// `cover`
    Cover,
    /// `restrict`
    Restrict,
}

/// Module, generate and top-level item kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    /// A module (top level only).
    Module(ModuleId),
    /// A user-defined primitive; its body is skipped with a warning.
    Primitive(Ident),
    /// Net, variable, parameter or genvar declaration.
    Decl(Decl),
    /// Port declaration.
    PortDecl(PortDecl),
    /// `typedef type name [dims];`
    Typedef {
        /// Defined type.
        ty: TypeId,
        /// New name.
        name: Ident,
        /// Unpacked dimensions.
        dims: List<DimId>,
    },
    /// `assign [delay] lhs = rhs, …;`
    ContAssign {
        /// Delay.
        delay: Option<DelayId>,
        /// Assignments.
        assigns: List<NetAssignId>,
    },
    /// `always*` process.
    Always {
        /// Flavour.
        kind: AlwaysKind,
        /// Body.
        body: StmtId,
    },
    /// `initial` process.
    Initial(StmtId),
    /// `final` process.
    Final(StmtId),
    /// Function.
    Function(Subroutine),
    /// Task.
    Task(Subroutine),
    /// Module instantiation.
    Instance {
        /// Module name.
        module: Ident,
        /// Parameter values `#(...)`.
        params: List<ConnId>,
        /// Instances.
        instances: List<InstId>,
    },
    /// Gate instantiation.
    Gate {
        /// Primitive.
        kind: GateKind,
        /// Delay.
        delay: Option<DelayId>,
        /// Instances (ordered terminals).
        instances: List<InstId>,
    },
    /// `defparam target = value;`
    Defparam {
        /// Hierarchical parameter name.
        target: ExprId,
        /// Value.
        value: ExprId,
    },
    /// `generate … endgenerate`.
    Generate(List<ItemId>),
    /// Generate block `begin [: label] … end`.
    GenBlock {
        /// Label.
        label: Option<Ident>,
        /// Items.
        items: List<ItemId>,
    },
    /// Generate `if`.
    GenIf {
        /// Condition.
        cond: ExprId,
        /// Item if true.
        then_item: ItemId,
        /// Item if false.
        else_item: Option<ItemId>,
    },
    /// Generate `case`.
    GenCase {
        /// Selector.
        expr: ExprId,
        /// Arms.
        arms: List<GenArmId>,
    },
    /// Generate `for`.
    GenFor {
        /// Loop genvar.
        genvar: Ident,
        /// `for (genvar i = …)`.
        declares_genvar: bool,
        /// Initial value.
        init: ExprId,
        /// Condition.
        cond: ExprId,
        /// Step.
        step: GenStep,
        /// Body.
        body: ItemId,
    },
    /// `specify … endspecify` (skipped with a warning).
    Specify,
    /// Concurrent assertion `assert property (expr);`.
    Assertion {
        /// Kind.
        kind: AssertKind,
        /// Property expression (clocking event dropped).
        expr: ExprId,
    },
}

/// An item.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Item {
    /// Kind.
    pub kind: ItemKind,
    /// Attributes.
    pub attrs: List<AttrId>,
    /// Location.
    pub span: Span,
}

/// An attribute `name [= value]` (1364-2005 §3.8).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Attr {
    /// Name.
    pub name: Ident,
    /// Value.
    pub value: Option<ExprId>,
}

// ------------------------------------------------------------- statements

/// Event edge (1364-2005 §9.7.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    /// Any change.
    Any,
    /// `posedge`
    Pos,
    /// `negedge`
    Neg,
    /// `edge`
    Both,
}

/// One event expression `[edge] expr [iff cond]`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EventExpr {
    /// Edge.
    pub edge: Edge,
    /// Signal.
    pub expr: ExprId,
    /// `iff` guard.
    pub iff: Option<ExprId>,
    /// Location.
    pub span: Span,
}

/// Timing control kinds (1364-2005 §9.7).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TimingKind {
    /// `#delay`.
    Delay(ExprId),
    /// `@(e1 or e2, …)` or `@name`.
    Event(List<EventId>),
    /// `@*` or `@(*)`.
    Star,
    /// `repeat (n) @(…)` (intra-assignment).
    Repeat {
        /// Count.
        count: ExprId,
        /// Event list.
        events: List<EventId>,
    },
}

/// A timing control.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Timing {
    /// Kind.
    pub kind: TimingKind,
    /// Location.
    pub span: Span,
}

/// `unique`/`priority` qualifiers (1800-2017 §12.4.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Qualifier {
    /// `unique`
    Unique,
    /// `unique0`
    Unique0,
    /// `priority`
    Priority,
}

/// `case`, `casez`, `casex`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CaseKind {
    /// `case`
    Case,
    /// `casez`
    Casez,
    /// `casex`
    Casex,
}

/// `fork` join kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum JoinKind {
    /// `join`
    All,
    /// `join_any`
    Any,
    /// `join_none`
    None,
}

/// Procedural continuous assignment kinds (1364-2005 §9.3).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcAssignKind {
    /// `assign`
    Assign,
    /// `deassign`
    Deassign,
    /// `force`
    Force,
    /// `release`
    Release,
}

/// A `case` item.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct CaseItem {
    /// Labels; empty for `default`.
    pub labels: List<ExprId>,
    /// Statement.
    pub body: StmtId,
    /// Location.
    pub span: Span,
}

/// Statement kinds (1364-2005 §9, A.6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum StmtKind {
    /// `;`
    Null,
    /// `begin … end` (`par = None`) or `fork … join*`.
    Block {
        /// `fork` join kind.
        par: Option<JoinKind>,
        /// Label.
        label: Option<Ident>,
        /// Statements, declarations included as [`StmtKind::Decl`].
        stmts: List<StmtId>,
    },
    /// Block-local declaration.
    Decl(ItemId),
    /// Blocking (`=`), non-blocking (`<=`) or compound assignment.
    Assign {
        /// Operator.
        op: AssignOp,
        /// `<=`.
        nonblocking: bool,
        /// Target.
        lhs: ExprId,
        /// Value.
        rhs: ExprId,
        /// Intra-assignment timing control.
        timing: Option<TimingId>,
    },
    /// `x++`, `--x`, ….
    IncDec {
        /// Target.
        target: ExprId,
        /// `++`.
        inc: bool,
        /// Prefix form.
        prefix: bool,
    },
    /// `if`.
    If {
        /// Qualifier.
        qualifier: Option<Qualifier>,
        /// Condition.
        cond: ExprId,
        /// Then branch.
        then_s: StmtId,
        /// Else branch.
        else_s: Option<StmtId>,
    },
    /// `case`/`casez`/`casex`.
    Case {
        /// Qualifier.
        qualifier: Option<Qualifier>,
        /// Kind.
        kind: CaseKind,
        /// Selector.
        expr: ExprId,
        /// Items.
        items: List<CaseItemId>,
    },
    /// `for (init; cond; step) body`.
    For {
        /// Initialisations (assignments or declarations).
        init: List<StmtId>,
        /// Condition.
        cond: Option<ExprId>,
        /// Steps.
        step: List<StmtId>,
        /// Body.
        body: StmtId,
    },
    /// `while (cond) body`.
    While {
        /// Condition.
        cond: ExprId,
        /// Body.
        body: StmtId,
    },
    /// `do body while (cond);`.
    DoWhile {
        /// Body.
        body: StmtId,
        /// Condition.
        cond: ExprId,
    },
    /// `repeat (count) body`.
    Repeat {
        /// Count.
        count: ExprId,
        /// Body.
        body: StmtId,
    },
    /// `forever body`.
    Forever(StmtId),
    /// `@(…) body` or `#d body`.
    Timed {
        /// Control.
        timing: TimingId,
        /// Body ([`StmtKind::Null`] for `@(e);`).
        body: StmtId,
    },
    /// `wait (cond) body`.
    Wait {
        /// Condition.
        cond: ExprId,
        /// Body.
        body: StmtId,
    },
    /// `-> event;`.
    Trigger(ExprId),
    /// Task or function call, system task call.
    Expr(ExprId),
    /// `disable name;`.
    Disable(ExprId),
    /// `return [expr];`.
    Return(Option<ExprId>),
    /// `break;`.
    Break,
    /// `continue;`.
    Continue,
    /// `assign`/`deassign`/`force`/`release`.
    ProcAssign {
        /// Kind.
        kind: ProcAssignKind,
        /// Target.
        lhs: ExprId,
        /// Value (`assign`/`force`).
        rhs: Option<ExprId>,
    },
    /// Immediate assertion `assert (expr) [pass] [else fail]`.
    Assert {
        /// Kind.
        kind: AssertKind,
        /// Condition.
        expr: ExprId,
        /// Pass action.
        pass: Option<StmtId>,
        /// Fail action.
        fail: Option<StmtId>,
    },
}

/// A statement.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Stmt {
    /// Kind.
    pub kind: StmtKind,
    /// Attributes.
    pub attrs: List<AttrId>,
    /// Location.
    pub span: Span,
}

// -------------------------------------------------------------------- Ast

/// Interned names of an [`Ast`] (an [`Interner`] with equality by
/// content, so that ASTs can be compared).
#[derive(Clone, Debug, Default)]
pub struct Names(pub(crate) Interner);

impl Names {
    /// The text of `sym` (`""` for invalid symbols).
    #[must_use]
    pub fn resolve(&self, sym: Symbol) -> &str {
        self.0.try_resolve(sym).unwrap_or("")
    }

    /// Looks up an existing symbol.
    #[must_use]
    pub fn get(&self, s: &str) -> Option<Symbol> {
        self.0.get(s)
    }

    /// The underlying interner.
    #[must_use]
    pub fn interner(&self) -> &Interner {
        &self.0
    }
}

impl PartialEq for Names {
    fn eq(&self, o: &Self) -> bool {
        self.0.len() == o.0.len() && self.0.iter().zip(o.0.iter()).all(|(a, b)| a == b)
    }
}
impl Eq for Names {}

macro_rules! arenas {
    ($( $field:ident / $pool:ident : $id:ty => $node:ty ),* $(,)?) => {
        /// All nodes of a parsed file.
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        pub struct Ast {
            /// Interned names.
            pub names: Names,
            $(
                #[doc = concat!("`", stringify!($node), "` nodes.")]
                pub $field: IndexVec<$id, $node>,
                $pool: Vec<$id>,
            )*
        }

        /// Element types of [`List`]s.
        pub trait ListElem: Idx {
            /// The pool holding lists of `Self`.
            fn pool(ast: &Ast) -> &Vec<Self>;
            /// Mutable pool.
            #[doc(hidden)]
            fn pool_mut(ast: &mut Ast) -> &mut Vec<Self>;
        }

        $(
            impl ListElem for $id {
                fn pool(ast: &Ast) -> &Vec<Self> { &ast.$pool }
                fn pool_mut(ast: &mut Ast) -> &mut Vec<Self> { &mut ast.$pool }
            }
        )*
    };
}

arenas! {
    exprs / expr_lists: ExprId => Expr,
    stmts / stmt_lists: StmtId => Stmt,
    items / item_lists: ItemId => Item,
    modules / module_lists: ModuleId => Module,
    types / type_lists: TypeId => DataType,
    dims / dim_lists: DimId => Dimension,
    decls / decl_lists: DeclId => Declarator,
    ports / port_lists: PortId => Port,
    conns / conn_lists: ConnId => Conn,
    insts / inst_lists: InstId => Instance,
    case_items / case_item_lists: CaseItemId => CaseItem,
    gen_arms / gen_arm_lists: GenArmId => GenArm,
    attrs / attr_lists: AttrId => Attr,
    events / event_lists: EventId => EventExpr,
    timings / timing_lists: TimingId => Timing,
    enum_members / enum_member_lists: EnumMemberId => EnumMember,
    net_assigns / net_assign_lists: NetAssignId => NetAssign,
    delays / delay_lists: DelayId => Delay,
}

impl Ast {
    /// Elements of `list`.
    #[must_use]
    pub fn list<T: ListElem>(&self, list: List<T>) -> &[T] {
        let s = list.start as usize;
        T::pool(self).get(s..s + list.len as usize).unwrap_or(&[])
    }

    /// Stores `elems` as a new list. O(len).
    pub fn push_list<T: ListElem>(&mut self, elems: &[T]) -> List<T> {
        if elems.is_empty() {
            return List::EMPTY;
        }
        let pool = T::pool_mut(self);
        let start = eda_core::index::len_u32(pool.len(), "AST list pool");
        pool.extend_from_slice(elems);
        List {
            start,
            len: eda_core::index::len_u32(elems.len(), "AST list"),
            _t: PhantomData,
        }
    }

    /// Text of a name.
    #[must_use]
    pub fn name(&self, sym: Symbol) -> &str {
        self.names.resolve(sym)
    }
}

/// The AST of one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceUnit {
    /// Node arenas.
    pub ast: Ast,
    /// Top-level items in source order.
    pub items: List<ItemId>,
    /// The parsed file.
    pub file: FileId,
    /// Language the file was parsed as.
    pub language: Language,
}

impl SourceUnit {
    /// Modules in source order.
    pub fn modules(&self) -> impl Iterator<Item = &Module> + '_ {
        self.ast
            .list(self.items)
            .iter()
            .filter_map(|&i| match self.ast.items[i].kind {
                ItemKind::Module(m) => Some(&self.ast.modules[m]),
                _ => None,
            })
    }

    /// The module named `name`.
    #[must_use]
    pub fn module(&self, name: &str) -> Option<&Module> {
        self.modules().find(|m| self.ast.name(m.name.name) == name)
    }
}
