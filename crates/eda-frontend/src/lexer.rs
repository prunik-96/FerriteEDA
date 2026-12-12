//! Byte-level lexer (IEEE 1364-2005 §3, IEEE 1800-2017 §5).
//!
//! Produces raw tokens (kind + byte range + whitespace flags) without
//! interpreting directives; the preprocessor consumes them. Comments and
//! whitespace are dropped (they only set [`NL_BEFORE`]/[`WS_BEFORE`]);
//! `\` followed by a line break is a line continuation (whitespace without
//! [`NL_BEFORE`]). Errors become [`TokenKind::Error`] tokens. Never panics;
//! O(n) in the text length.

use crate::token::{LexError, NL_BEFORE, P, TokenKind, WS_BEFORE};
use std::borrow::Cow;

/// A token before preprocessing: kind, byte range and flags.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawTok {
    pub kind: TokenKind,
    pub start: u32,
    pub end: u32,
    pub flags: u8,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn is_based_digit(b: u8) -> bool {
    b.is_ascii_hexdigit() || matches!(b, b'x' | b'X' | b'z' | b'Z' | b'?' | b'_')
}

/// Length of the UTF-8 character starting with byte `b` (1 for invalid
/// leading bytes, which cannot occur in a `&str`).
fn utf8_len(b: u8) -> usize {
    match b {
        0xF0..=0xF7 => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

/// Lexes `text` (offsets are relative to `text`, which must be at most
/// 4 GiB; longer inputs are truncated by the caller).
pub(crate) fn lex(text: &str) -> Vec<RawTok> {
    let b = text.as_bytes();
    let n = b.len();
    let mut out = Vec::with_capacity(n / 4 + 1);
    let mut i = 0usize;
    let mut flags = 0u8;
    let push = |out: &mut Vec<RawTok>, kind, s: usize, e: usize, flags: &mut u8| {
        out.push(RawTok {
            kind,
            start: s as u32,
            end: e as u32,
            flags: *flags,
        });
        *flags = 0;
    };
    while i < n {
        let c = b[i];
        match c {
            b'\n' => {
                flags |= NL_BEFORE | WS_BEFORE;
                i += 1;
            }
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => {
                flags |= WS_BEFORE;
                i += 1;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
                flags |= WS_BEFORE;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let s = i;
                i += 2;
                let mut closed = false;
                while i < n {
                    if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        i += 2;
                        closed = true;
                        break;
                    }
                    if b[i] == b'\n' {
                        flags |= NL_BEFORE;
                    }
                    i += 1;
                }
                flags |= WS_BEFORE;
                if !closed {
                    push(
                        &mut out,
                        TokenKind::Error(LexError::UnterminatedComment),
                        s,
                        n,
                        &mut flags,
                    );
                }
            }
            b'\\' => {
                // Line continuation or escaped identifier.
                if b.get(i + 1) == Some(&b'\n') {
                    flags |= WS_BEFORE;
                    i += 2;
                } else if b.get(i + 1) == Some(&b'\r') && b.get(i + 2) == Some(&b'\n') {
                    flags |= WS_BEFORE;
                    i += 3;
                } else if b.get(i + 1).is_some_and(|&x| x > b' ' && x != 0x7f) {
                    let s = i;
                    i += 1;
                    while i < n && !matches!(b[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
                        i += 1;
                    }
                    push(&mut out, TokenKind::Ident, s, i, &mut flags);
                } else {
                    push(
                        &mut out,
                        TokenKind::Error(LexError::BadEscape),
                        i,
                        i + 1,
                        &mut flags,
                    );
                    i += 1;
                }
            }
            b'"' => {
                let s = i;
                i += 1;
                let mut kind = TokenKind::Error(LexError::UnterminatedString);
                while i < n {
                    match b[i] {
                        b'"' => {
                            i += 1;
                            kind = TokenKind::Str;
                            break;
                        }
                        b'\\' => i += if b.get(i + 1).is_some() { 2 } else { 1 },
                        b'\n' => break,
                        _ => i += 1,
                    }
                }
                // An escape may have stepped onto a multi-byte char's tail.
                while i < n && !text.is_char_boundary(i) {
                    i += 1;
                }
                let i2 = i.min(n);
                push(&mut out, kind, s, i2, &mut flags);
                i = i2;
            }
            b'`' => {
                let s = i;
                match b.get(i + 1) {
                    Some(b'`') => {
                        i += 2;
                        push(&mut out, TokenKind::Paste, s, i, &mut flags);
                    }
                    Some(b'"') => {
                        i += 2;
                        push(&mut out, TokenKind::MacroQuote, s, i, &mut flags);
                    }
                    Some(b'\\') if b.get(i + 2) == Some(&b'`') && b.get(i + 3) == Some(&b'"') => {
                        i += 4;
                        push(&mut out, TokenKind::MacroEscQuote, s, i, &mut flags);
                    }
                    Some(&x) if is_ident_start(x) => {
                        i += 1;
                        while i < n && is_ident_char(b[i]) {
                            i += 1;
                        }
                        push(&mut out, TokenKind::Directive, s, i, &mut flags);
                    }
                    _ => {
                        i += 1;
                        push(
                            &mut out,
                            TokenKind::Error(LexError::BadChar),
                            s,
                            i,
                            &mut flags,
                        );
                    }
                }
            }
            b'$' => {
                let s = i;
                i += 1;
                if i < n && is_ident_char(b[i]) {
                    while i < n && is_ident_char(b[i]) {
                        i += 1;
                    }
                    push(&mut out, TokenKind::SysIdent, s, i, &mut flags);
                } else {
                    push(&mut out, TokenKind::P(P::Dollar), s, i, &mut flags);
                }
            }
            b'0'..=b'9' => {
                let s = i;
                while i < n && (b[i].is_ascii_digit() || b[i] == b'_') {
                    i += 1;
                }
                let mut kind = TokenKind::Number;
                if i + 1 < n && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                    i += 1;
                    while i < n && (b[i].is_ascii_digit() || b[i] == b'_') {
                        i += 1;
                    }
                    kind = TokenKind::Real;
                }
                if i < n && (b[i] == b'e' || b[i] == b'E') {
                    let mut j = i + 1;
                    if j < n && (b[j] == b'+' || b[j] == b'-') {
                        j += 1;
                    }
                    if j < n && b[j].is_ascii_digit() {
                        while j < n && (b[j].is_ascii_digit() || b[j] == b'_') {
                            j += 1;
                        }
                        i = j;
                        kind = TokenKind::Real;
                    } else if kind == TokenKind::Real {
                        i = j;
                        kind = TokenKind::Error(LexError::BadReal);
                    }
                }
                push(&mut out, kind, s, i, &mut flags);
            }
            b'\'' => {
                let s = i;
                let mut j = i + 1;
                if j < n && (b[j] == b's' || b[j] == b'S') {
                    j += 1;
                }
                if j < n && matches!(b[j], b'b' | b'B' | b'o' | b'O' | b'd' | b'D' | b'h' | b'H') {
                    j += 1;
                    while j < n && matches!(b[j], b' ' | b'\t') {
                        j += 1;
                    }
                    let ds = j;
                    while j < n && is_based_digit(b[j]) {
                        j += 1;
                    }
                    let kind = if j > ds {
                        TokenKind::BasedNumber
                    } else {
                        TokenKind::Error(LexError::MissingDigits)
                    };
                    i = j;
                    push(&mut out, kind, s, i, &mut flags);
                } else if i + 1 < n
                    && matches!(b[i + 1], b'0' | b'1' | b'x' | b'X' | b'z' | b'Z')
                    && !b.get(i + 2).is_some_and(|&x| is_ident_char(x))
                {
                    i += 2;
                    push(&mut out, TokenKind::UnbasedUnsized, s, i, &mut flags);
                } else {
                    i += 1;
                    push(&mut out, TokenKind::P(P::Apostrophe), s, i, &mut flags);
                }
            }
            _ if is_ident_start(c) => {
                let s = i;
                while i < n && is_ident_char(b[i]) {
                    i += 1;
                }
                push(&mut out, TokenKind::Ident, s, i, &mut flags);
            }
            b'(' if b.get(i + 1) == Some(&b'*') && b.get(i + 2) == Some(&b')') => {
                // `@(*)`: three tokens, never an attribute.
                let f = flags;
                out.push(RawTok {
                    kind: TokenKind::P(P::LParen),
                    start: i as u32,
                    end: i as u32 + 1,
                    flags: f,
                });
                for (k, p) in [(1, P::Star), (2, P::RParen)] {
                    out.push(RawTok {
                        kind: TokenKind::P(p),
                        start: (i + k) as u32,
                        end: (i + k + 1) as u32,
                        flags: 0,
                    });
                }
                flags = 0;
                i += 3;
            }
            _ => {
                let (p, len) = punct(&b[i..]);
                if let Some(p) = p {
                    push(&mut out, TokenKind::P(p), i, i + len, &mut flags);
                    i += len;
                } else {
                    let len = utf8_len(c).min(n - i);
                    push(
                        &mut out,
                        TokenKind::Error(LexError::BadChar),
                        i,
                        i + len,
                        &mut flags,
                    );
                    i += len;
                }
            }
        }
    }
    out
}

/// Longest-match punctuation at the start of `s`.
fn punct(s: &[u8]) -> (Option<P>, usize) {
    const TABLE: &[(&[u8], P)] = &[
        (b"<<<=", P::AShlEq),
        (b">>>=", P::AShrEq),
        (b"<<<", P::AShl),
        (b">>>", P::AShr),
        (b"<<=", P::ShlEq),
        (b">>=", P::ShrEq),
        (b"<->", P::Equiv),
        (b"===", P::CaseEq),
        (b"!==", P::CaseNotEq),
        (b"==?", P::WildEq),
        (b"!=?", P::WildNotEq),
        (b"&&&", P::AndAndAnd),
        (b"**", P::Power),
        (b"*=", P::StarEq),
        (b"*>", P::StarGt),
        (b"*)", P::AttrClose),
        (b"(*", P::AttrOpen),
        (b"==", P::EqEq),
        (b"=>", P::EqGt),
        (b"!=", P::NotEq),
        (b"~&", P::TildeAmp),
        (b"~|", P::TildePipe),
        (b"~^", P::TildeCaret),
        (b"^~", P::CaretTilde),
        (b"^=", P::CaretEq),
        (b"&&", P::AndAnd),
        (b"&=", P::AmpEq),
        (b"||", P::OrOr),
        (b"|=", P::PipeEq),
        (b"++", P::Inc),
        (b"+=", P::PlusEq),
        (b"+:", P::PlusColon),
        (b"--", P::Dec),
        (b"-=", P::MinusEq),
        (b"-:", P::MinusColon),
        (b"->", P::Arrow),
        (b"/=", P::SlashEq),
        (b"%=", P::PercentEq),
        (b"<<", P::Shl),
        (b"<=", P::Le),
        (b">>", P::Shr),
        (b">=", P::Ge),
        (b"::", P::ColonColon),
        (b".*", P::DotStar),
        (b"##", P::HashHash),
        (b"(", P::LParen),
        (b")", P::RParen),
        (b"[", P::LBracket),
        (b"]", P::RBracket),
        (b"{", P::LBrace),
        (b"}", P::RBrace),
        (b";", P::Semi),
        (b",", P::Comma),
        (b".", P::Dot),
        (b":", P::Colon),
        (b"?", P::Question),
        (b"#", P::Hash),
        (b"@", P::At),
        (b"=", P::Eq),
        (b"+", P::Plus),
        (b"-", P::Minus),
        (b"*", P::Star),
        (b"/", P::Slash),
        (b"%", P::Percent),
        (b"!", P::Bang),
        (b"~", P::Tilde),
        (b"&", P::Amp),
        (b"|", P::Pipe),
        (b"^", P::Caret),
        (b"<", P::Lt),
        (b">", P::Gt),
    ];
    for (t, p) in TABLE {
        if s.starts_with(t) {
            return (Some(*p), t.len());
        }
    }
    (None, 0)
}

/// Text of a raw token as interned: escaped identifiers without `\`,
/// strings without quotes, directives without the backtick, based
/// literals without inner whitespace; otherwise the source slice.
pub(crate) fn raw_text<'s>(src: &'s str, t: &RawTok) -> Cow<'s, str> {
    let s = t.start as usize;
    let e = t.end as usize;
    let slice = src.get(s..e).unwrap_or("");
    match t.kind {
        TokenKind::Ident if slice.starts_with('\\') => Cow::Borrowed(&slice[1..]),
        TokenKind::Str if slice.len() >= 2 => Cow::Borrowed(&slice[1..slice.len() - 1]),
        TokenKind::Directive => Cow::Borrowed(slice.get(1..).unwrap_or("")),
        TokenKind::BasedNumber if slice.contains([' ', '\t']) => {
            Cow::Owned(slice.chars().filter(|c| !matches!(c, ' ' | '\t')).collect())
        }
        _ => Cow::Borrowed(slice),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::LexError;

    fn kinds(s: &str) -> Vec<TokenKind> {
        lex(s).into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn numbers() {
        use TokenKind::*;
        assert_eq!(kinds("8'hFF"), [Number, BasedNumber]);
        assert_eq!(kinds("8 'sh 1f_x"), [Number, BasedNumber]);
        assert_eq!(kinds("1.5 2e3 3.0e-2 1_000"), [Real, Real, Real, Number]);
        assert_eq!(kinds("'0 '1 'x 'Z"), [UnbasedUnsized; 4]);
        assert_eq!(kinds("'h"), [Error(LexError::MissingDigits)]);
        assert_eq!(kinds("2'(a)")[1], P(super::P::Apostrophe));
        let t = lex("4 'b 1_0");
        assert_eq!(raw_text("4 'b 1_0", &t[1]), "'b1_0");
    }

    #[test]
    fn identifiers_and_flags() {
        let src = "\\a+b  c$d $display `define x\\\ny";
        let t = lex(src);
        assert_eq!(t[0].kind, TokenKind::Ident);
        assert_eq!(raw_text(src, &t[0]), "a+b");
        assert_eq!(raw_text(src, &t[1]), "c$d");
        assert_eq!(t[2].kind, TokenKind::SysIdent);
        assert_eq!(t[3].kind, TokenKind::Directive);
        assert_eq!(raw_text(src, &t[3]), "define");
        assert_eq!(
            t[5].flags & NL_BEFORE,
            0,
            "line continuation is not a newline"
        );
    }

    #[test]
    fn punctuation_and_attributes() {
        use super::P as Q;
        let k = kinds("(* a *) @(*) a<<<=b x+:y ~^ ^~ ===");
        assert_eq!(k[0], TokenKind::P(Q::AttrOpen));
        assert_eq!(k[2], TokenKind::P(Q::AttrClose));
        assert_eq!(
            &k[3..7],
            &[
                TokenKind::P(Q::At),
                TokenKind::P(Q::LParen),
                TokenKind::P(Q::Star),
                TokenKind::P(Q::RParen)
            ]
        );
        assert!(k.contains(&TokenKind::P(Q::AShlEq)));
        assert!(k.contains(&TokenKind::P(Q::PlusColon)));
        assert!(k.contains(&TokenKind::P(Q::CaseEq)));
    }

    #[test]
    fn errors_never_panic() {
        for s in ["\"abc", "/* x", "\\", "é", "`", "\"\\é\"", "1.5e", "\"a\\"] {
            let _ = lex(s);
        }
        assert_eq!(
            kinds("\"abc\nx")[0],
            TokenKind::Error(LexError::UnterminatedString)
        );
    }
}
