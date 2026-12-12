//! Token kinds, keywords and punctuation.
//!
//! Keyword set: IEEE 1364-2005 Annex B (reserved keywords) without the
//! configuration keywords (`cell`, `config`, `design`, `endconfig`,
//! `incdir`, `include`, `instance`, `liblist`, `library`, `use`), which are
//! only reserved inside configuration source text and are common signal
//! names, and without the charge strengths `small`/`medium`/`large`. The
//! SystemVerilog keywords of the supported subset (IEEE 1800-2017 Annex B)
//! are keywords only in [`Language::SystemVerilog`] files; immediate and
//! concurrent assertion keywords (`assert`, `assume`, `cover`, `restrict`,
//! `property`) are keywords in both languages, as in Yosys.

use eda_core::{Span, Symbol};

/// Source language of a file; selects the keyword set.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum Language {
    /// IEEE 1364-2005.
    #[default]
    Verilog2005,
    /// The SystemVerilog subset of IEEE 1800-2017 described in ADR-031.
    SystemVerilog,
}

impl Language {
    /// Language implied by a file name: `.sv`/`.svh` are SystemVerilog,
    /// everything else Verilog-2005.
    #[must_use]
    pub fn from_file_name(name: &str) -> Self {
        let ext = std::path::Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if matches!(ext.as_deref(), Some("sv" | "svh")) {
            Self::SystemVerilog
        } else {
            Self::Verilog2005
        }
    }
}

macro_rules! keywords {
    ($( $variant:ident = $text:literal $(, $sv:ident)? ; )*) => {
        /// A reserved keyword.
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Kw { $( #[doc = concat!("`", $text, "`")] $variant, )* }

        impl Kw {
            /// Source text of the keyword.
            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self { $( Self::$variant => $text, )* }
            }
        }

        /// `(text, keyword, systemverilog_only)`, sorted by text.
        const KEYWORDS: &[(&str, Kw, bool)] = &[ $( ($text, Kw::$variant, keywords!(@sv $($sv)?)), )* ];
    };
    (@sv) => { false };
    (@sv sv) => { true };
}

keywords! {
    Always = "always";
    AlwaysComb = "always_comb", sv;
    AlwaysFf = "always_ff", sv;
    AlwaysLatch = "always_latch", sv;
    And = "and";
    Assert = "assert";
    Assign = "assign";
    Assume = "assume";
    Automatic = "automatic";
    Begin = "begin";
    Bit = "bit", sv;
    Break = "break", sv;
    Buf = "buf";
    Bufif0 = "bufif0";
    Bufif1 = "bufif1";
    Byte = "byte", sv;
    Case = "case";
    Casex = "casex";
    Casez = "casez";
    Cmos = "cmos";
    Const = "const", sv;
    Continue = "continue", sv;
    Cover = "cover";
    Deassign = "deassign";
    Default = "default";
    Defparam = "defparam";
    Disable = "disable";
    Do = "do", sv;
    Edge = "edge";
    Else = "else";
    End = "end";
    Endcase = "endcase";
    Endfunction = "endfunction";
    Endgenerate = "endgenerate";
    Endmodule = "endmodule";
    Endprimitive = "endprimitive";
    Endspecify = "endspecify";
    Endtable = "endtable";
    Endtask = "endtask";
    Enum = "enum", sv;
    Event = "event";
    Final = "final", sv;
    For = "for";
    Force = "force";
    Forever = "forever";
    Fork = "fork";
    Function = "function";
    Generate = "generate";
    Genvar = "genvar";
    Highz0 = "highz0";
    Highz1 = "highz1";
    If = "if";
    Iff = "iff", sv;
    Ifnone = "ifnone";
    Initial = "initial";
    Inout = "inout";
    Input = "input";
    Int = "int", sv;
    Integer = "integer";
    Join = "join";
    JoinAny = "join_any", sv;
    JoinNone = "join_none", sv;
    Localparam = "localparam";
    Logic = "logic", sv;
    Longint = "longint", sv;
    Macromodule = "macromodule";
    Module = "module";
    Nand = "nand";
    Negedge = "negedge";
    Nmos = "nmos";
    Nor = "nor";
    Noshowcancelled = "noshowcancelled";
    Not = "not";
    Notif0 = "notif0";
    Notif1 = "notif1";
    Or = "or";
    Output = "output";
    Packed = "packed", sv;
    Parameter = "parameter";
    Pmos = "pmos";
    Posedge = "posedge";
    Primitive = "primitive";
    Priority = "priority", sv;
    Property = "property";
    Pull0 = "pull0";
    Pull1 = "pull1";
    Pulldown = "pulldown";
    Pullup = "pullup";
    PulsestyleOndetect = "pulsestyle_ondetect";
    PulsestyleOnevent = "pulsestyle_onevent";
    Rcmos = "rcmos";
    Real = "real";
    Realtime = "realtime";
    Reg = "reg";
    Release = "release";
    Repeat = "repeat";
    Restrict = "restrict";
    Return = "return", sv;
    Rnmos = "rnmos";
    Rpmos = "rpmos";
    Rtran = "rtran";
    Rtranif0 = "rtranif0";
    Rtranif1 = "rtranif1";
    Scalared = "scalared";
    Shortint = "shortint", sv;
    Shortreal = "shortreal", sv;
    Showcancelled = "showcancelled";
    Signed = "signed";
    Specify = "specify";
    Specparam = "specparam";
    Static = "static", sv;
    String = "string", sv;
    Strong0 = "strong0";
    Strong1 = "strong1";
    Struct = "struct", sv;
    Supply0 = "supply0";
    Supply1 = "supply1";
    Table = "table";
    Task = "task";
    Time = "time";
    Tran = "tran";
    Tranif0 = "tranif0";
    Tranif1 = "tranif1";
    Tri = "tri";
    Tri0 = "tri0";
    Tri1 = "tri1";
    Triand = "triand";
    Trior = "trior";
    Trireg = "trireg";
    Typedef = "typedef", sv;
    Union = "union", sv;
    Unique = "unique", sv;
    Unique0 = "unique0", sv;
    Unsigned = "unsigned";
    Uwire = "uwire";
    Var = "var", sv;
    Vectored = "vectored";
    Void = "void", sv;
    Wait = "wait";
    Wand = "wand";
    Weak0 = "weak0";
    Weak1 = "weak1";
    While = "while";
    Wire = "wire";
    Wor = "wor";
    Xnor = "xnor";
    Xor = "xor";
}

/// Looks up a keyword for `lang`. O(log K).
#[must_use]
pub fn keyword(text: &str, lang: Language) -> Option<Kw> {
    let i = KEYWORDS.binary_search_by(|(t, _, _)| (*t).cmp(text)).ok()?;
    let (_, kw, sv) = KEYWORDS[i];
    (!sv || lang == Language::SystemVerilog).then_some(kw)
}

macro_rules! puncts {
    ($( $variant:ident = $text:literal; )*) => {
        /// An operator or punctuation token.
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        pub enum P { $( #[doc = concat!("`", $text, "`")] $variant, )* }
        impl P {
            /// Source text.
            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self { $( Self::$variant => $text, )* }
            }
        }
    };
}

puncts! {
    LParen = "("; RParen = ")"; LBracket = "["; RBracket = "]"; LBrace = "{"; RBrace = "}";
    Semi = ";"; Comma = ","; Dot = "."; Colon = ":"; Question = "?"; Hash = "#"; HashHash = "##";
    At = "@"; Eq = "="; Apostrophe = "'"; Dollar = "$";
    Plus = "+"; Minus = "-"; Star = "*"; Slash = "/"; Percent = "%"; Power = "**";
    Bang = "!"; Tilde = "~"; Amp = "&"; Pipe = "|"; Caret = "^";
    TildeAmp = "~&"; TildePipe = "~|"; TildeCaret = "~^"; CaretTilde = "^~";
    AndAnd = "&&"; OrOr = "||"; AndAndAnd = "&&&";
    EqEq = "=="; NotEq = "!="; CaseEq = "==="; CaseNotEq = "!=="; WildEq = "==?"; WildNotEq = "!=?";
    Lt = "<"; Le = "<="; Gt = ">"; Ge = ">=";
    Shl = "<<"; Shr = ">>"; AShl = "<<<"; AShr = ">>>";
    Arrow = "->"; Equiv = "<->"; EqGt = "=>"; StarGt = "*>";
    PlusColon = "+:"; MinusColon = "-:";
    PlusEq = "+="; MinusEq = "-="; StarEq = "*="; SlashEq = "/="; PercentEq = "%=";
    AmpEq = "&="; PipeEq = "|="; CaretEq = "^="; ShlEq = "<<="; ShrEq = ">>="; AShlEq = "<<<="; AShrEq = ">>>=";
    Inc = "++"; Dec = "--"; ColonColon = "::"; DotStar = ".*";
    AttrOpen = "(*"; AttrClose = "*)";
}

/// Lexical error kinds (carried by [`TokenKind::Error`] tokens so that
/// errors in inactive preprocessor branches are never reported).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum LexError {
    /// A byte that cannot start a token.
    BadChar,
    /// String literal without closing quote on the same line.
    UnterminatedString,
    /// `/*` without `*/`.
    UnterminatedComment,
    /// Based literal (`'h`, ...) without digits.
    MissingDigits,
    /// Real literal with a malformed exponent or fraction.
    BadReal,
    /// `\` not followed by an identifier character.
    BadEscape,
}

impl LexError {
    /// Human-readable message.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::BadChar => "unexpected character",
            Self::UnterminatedString => "unterminated string literal",
            Self::UnterminatedComment => "unterminated block comment",
            Self::MissingDigits => "based literal without digits",
            Self::BadReal => "malformed real literal",
            Self::BadEscape => "`\\` must start an escaped identifier",
        }
    }
}

/// Kind of a token.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// End of input (always the last token).
    Eof,
    /// Simple or escaped identifier (text without the `\`).
    Ident,
    /// System task/function name such as `$display` (text with `$`).
    SysIdent,
    /// Compiler directive or macro use `` `name `` (text = name, without the
    /// backtick). Never reaches the parser.
    Directive,
    /// Unsigned decimal number without base (`42`, `1_000`).
    Number,
    /// Based literal part `'[s]<base><digits>` (whitespace removed), e.g.
    /// `'sh1F`; a preceding [`TokenKind::Number`] is its size.
    BasedNumber,
    /// `'0`, `'1`, `'x`, `'z` (text = the character).
    UnbasedUnsized,
    /// Real literal (`1.5`, `2e-3`).
    Real,
    /// String literal (text = raw contents between the quotes).
    Str,
    /// Keyword.
    Kw(Kw),
    /// Operator or punctuation.
    P(P),
    /// `` `` `` token pasting (macro bodies only).
    Paste,
    /// `` `" `` (macro bodies only).
    MacroQuote,
    /// `` `\`" `` (macro bodies only).
    MacroEscQuote,
    /// A lexical error.
    Error(LexError),
}

/// Flag: a newline precedes the token (backslash-newline excluded).
pub const NL_BEFORE: u8 = 1;
/// Flag: whitespace or a comment precedes the token.
pub const WS_BEFORE: u8 = 2;

/// A preprocessed token.
///
/// `span` is where the token's text physically is (a file, or the body of
/// the macro that produced it); `site` is where it appears in the file
/// being compiled (the outermost macro call site for expanded tokens,
/// otherwise equal to `span`). `expansion` indexes
/// [`crate::ParsedFile::expansions`] (`u32::MAX` for none).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Token {
    /// Kind.
    pub kind: TokenKind,
    /// Interned text (see [`TokenKind`] for what is included).
    pub text: Symbol,
    /// Physical location.
    pub span: Span,
    /// User-visible location.
    pub site: Span,
    /// Innermost macro expansion that produced the token, or `u32::MAX`.
    pub expansion: u32,
    /// [`NL_BEFORE`] | [`WS_BEFORE`].
    pub flags: u8,
}

impl Token {
    /// `true` if the token is the keyword `kw`.
    #[must_use]
    pub fn is_kw(&self, kw: Kw) -> bool {
        self.kind == TokenKind::Kw(kw)
    }

    /// `true` if the token is the punctuation `p`.
    #[must_use]
    pub fn is_p(&self, p: P) -> bool {
        self.kind == TokenKind::P(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_table_is_sorted_and_language_aware() {
        assert!(KEYWORDS.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(keyword("module", Language::Verilog2005), Some(Kw::Module));
        assert_eq!(keyword("logic", Language::Verilog2005), None);
        assert_eq!(keyword("logic", Language::SystemVerilog), Some(Kw::Logic));
        assert_eq!(keyword("cell", Language::SystemVerilog), None);
        assert_eq!(Language::from_file_name("a/b.SV"), Language::SystemVerilog);
        assert_eq!(Language::from_file_name("a/b.v"), Language::Verilog2005);
    }
}
