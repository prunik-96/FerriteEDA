//! Generic Liberty syntax: lexer and an iterative parser that builds a flat
//! tree of groups and attributes.
//!
//! Grammar (Liberty Reference Manual, "Library Description Syntax"):
//!
//! ```text
//! statement := group | simple_attr | complex_attr
//! group     := name '(' args ')' '{' statement* '}'
//! simple    := name ':' value ';'?
//! complex   := name '(' args ')' ';'?
//! args      := (value (','? value)*)?
//! value     := word | "string"
//! ```
//!
//! Comments are `/* ... */` and `// ...`; a backslash before a line break
//! continues the line. Words are maximal runs of characters other than
//! white space and `( ) { } : ; , " \`. The tree is stored flat (SoA):
//! the items of each group are contiguous in the global arrays, so the
//! parser needs no recursion and no per-group allocation. Time and memory
//! are linear in the input length.

use crate::error::LibertyError;
use eda_core::{FileId, Span};

/// A half-open byte range in the source text.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Range {
    pub(crate) start: u32,
    pub(crate) end: u32,
}

impl Range {
    pub(crate) fn span(self, file: FileId) -> Span {
        Span::new(file, self.start, self.end)
    }
}

/// An attribute value or group argument.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Value {
    /// Content range (without the quotes of a string).
    pub(crate) range: Range,
}

/// A simple (`name : value`) or complex (`name (values)`) attribute.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Attr {
    pub(crate) name: Range,
    /// Range into [`Ast::values`].
    pub(crate) values: (u32, u32),
    /// Span of the whole statement.
    pub(crate) range: Range,
}

/// A group `name (args) { ... }`.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Group {
    pub(crate) name: Range,
    /// Range into [`Ast::values`].
    pub(crate) args: (u32, u32),
    /// Range into [`Ast::attrs`].
    pub(crate) attrs: (u32, u32),
    /// Range into [`Ast::children`].
    pub(crate) children: (u32, u32),
    /// Span from the name to the closing brace.
    pub(crate) range: Range,
}

/// Flat syntax tree. Group 0 is a virtual root holding the top-level
/// statements.
#[derive(Debug)]
pub(crate) struct Ast<'a> {
    pub(crate) text: &'a str,
    pub(crate) file: FileId,
    pub(crate) values: Vec<Value>,
    pub(crate) attrs: Vec<Attr>,
    pub(crate) groups: Vec<Group>,
    pub(crate) children: Vec<u32>,
}

impl<'a> Ast<'a> {
    pub(crate) fn str(&self, r: Range) -> &'a str {
        self.text
            .get(r.start as usize..r.end as usize)
            .unwrap_or("")
    }

    pub(crate) fn span(&self, r: Range) -> Span {
        r.span(self.file)
    }

    pub(crate) fn group(&self, g: u32) -> &Group {
        &self.groups[g as usize]
    }

    pub(crate) fn group_name(&self, g: u32) -> &'a str {
        self.str(self.group(g).name)
    }

    pub(crate) fn group_args(&self, g: u32) -> &[Value] {
        let (a, b) = self.group(g).args;
        &self.values[a as usize..b as usize]
    }

    pub(crate) fn group_attrs(&self, g: u32) -> &[Attr] {
        let (a, b) = self.group(g).attrs;
        &self.attrs[a as usize..b as usize]
    }

    pub(crate) fn group_children(&self, g: u32) -> &[u32] {
        let (a, b) = self.group(g).children;
        &self.children[a as usize..b as usize]
    }

    pub(crate) fn attr_values(&self, a: &Attr) -> &[Value] {
        &self.values[a.values.0 as usize..a.values.1 as usize]
    }

    pub(crate) fn attr_name(&self, a: &Attr) -> &'a str {
        self.str(a.name)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Tok {
    Word,
    Str,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Colon,
    Semi,
    Comma,
    Eof,
}

/// Byte classes: 0 = word character, 1 = white space, 2 = punctuation.
const fn byte_classes() -> [u8; 256] {
    let mut t = [0u8; 256];
    t[b' ' as usize] = 1;
    t[b'\t' as usize] = 1;
    t[b'\n' as usize] = 1;
    t[b'\r' as usize] = 1;
    t[0x0b] = 1;
    t[0x0c] = 1;
    let p = b"(){}:;,\"\\";
    let mut i = 0;
    while i < p.len() {
        t[p[i] as usize] = 2;
        i += 1;
    }
    t
}
const CLASS: [u8; 256] = byte_classes();

struct Lexer<'a> {
    bytes: &'a [u8],
    pos: usize,
    file: FileId,
}

impl Lexer<'_> {
    fn range(start: usize, end: usize) -> Range {
        Range {
            start: start as u32,
            end: end as u32,
        }
    }

    fn err(&self, start: usize, end: usize, message: impl Into<String>) -> LibertyError {
        LibertyError::Syntax {
            message: message.into(),
            span: Self::range(start, end).span(self.file),
        }
    }

    /// Length of a line break at `i` (`\n`, `\r\n` or a lone `\r`), or 0.
    fn line_break(&self, i: usize) -> usize {
        match self.bytes.get(i) {
            Some(b'\n') => 1,
            Some(b'\r') => {
                if self.bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                }
            }
            _ => 0,
        }
    }

    /// Skips white space, comments and line continuations.
    fn skip_trivia(&mut self) -> Result<(), LibertyError> {
        let b = self.bytes;
        loop {
            let Some(&c) = b.get(self.pos) else {
                return Ok(());
            };
            if CLASS[c as usize] == 1 {
                self.pos += 1;
            } else if c == b'\\' {
                // Continuation: backslash, optional blanks, line break.
                let mut j = self.pos + 1;
                while matches!(b.get(j), Some(b' ' | b'\t')) {
                    j += 1;
                }
                let lb = self.line_break(j);
                if lb == 0 {
                    return Err(self.err(self.pos, self.pos + 1, "stray backslash"));
                }
                self.pos = j + lb;
            } else if c == b'/' && b.get(self.pos + 1) == Some(&b'*') {
                let start = self.pos;
                let mut j = self.pos + 2;
                loop {
                    match b.get(j) {
                        None => {
                            return Err(LibertyError::UnexpectedEof {
                                message: "unterminated comment".into(),
                                span: Self::range(start, start + 2).span(self.file),
                            });
                        }
                        Some(b'*') if b.get(j + 1) == Some(&b'/') => {
                            self.pos = j + 2;
                            break;
                        }
                        Some(_) => j += 1,
                    }
                }
            } else if c == b'/' && b.get(self.pos + 1) == Some(&b'/') {
                let mut j = self.pos + 2;
                while j < b.len() && b[j] != b'\n' && b[j] != b'\r' {
                    j += 1;
                }
                self.pos = j;
            } else {
                return Ok(());
            }
        }
    }

    /// Next token and its content range.
    fn next(&mut self) -> Result<(Tok, Range), LibertyError> {
        self.skip_trivia()?;
        let b = self.bytes;
        let start = self.pos;
        let Some(&c) = b.get(start) else {
            return Ok((Tok::Eof, Self::range(start, start)));
        };
        let punct = |me: &mut Self, t: Tok| {
            me.pos += 1;
            Ok((t, Self::range(start, start + 1)))
        };
        match c {
            b'(' => punct(self, Tok::LParen),
            b')' => punct(self, Tok::RParen),
            b'{' => punct(self, Tok::LBrace),
            b'}' => punct(self, Tok::RBrace),
            b':' => punct(self, Tok::Colon),
            b';' => punct(self, Tok::Semi),
            b',' => punct(self, Tok::Comma),
            b'"' => {
                let mut j = start + 1;
                loop {
                    match b.get(j) {
                        None => {
                            return Err(LibertyError::UnexpectedEof {
                                message: "unterminated string".into(),
                                span: Self::range(start, start + 1).span(self.file),
                            });
                        }
                        Some(b'"') => break,
                        Some(b'\\') => j += 2,
                        Some(_) => j += 1,
                    }
                }
                self.pos = j + 1;
                Ok((Tok::Str, Self::range(start + 1, j)))
            }
            _ => {
                let mut j = start;
                while j < b.len() && CLASS[b[j] as usize] == 0 {
                    // A comment start ends a word.
                    if b[j] == b'/' && matches!(b.get(j + 1), Some(b'*' | b'/')) && j > start {
                        break;
                    }
                    j += 1;
                }
                self.pos = j;
                Ok((Tok::Word, Self::range(start, j)))
            }
        }
    }
}

struct Open {
    group: u32,
    attrs_start: usize,
    children_start: usize,
}

/// Parses `text` into a flat syntax tree.
///
/// Iterative (explicit stack of open groups); O(n) time and memory.
pub(crate) fn parse(text: &str, file: FileId) -> Result<Ast<'_>, LibertyError> {
    if u32::try_from(text.len()).is_err() {
        return Err(LibertyError::TooLarge { len: text.len() });
    }
    let mut lx = Lexer {
        bytes: text.as_bytes(),
        pos: 0,
        file,
    };
    let mut ast = Ast {
        text,
        file,
        values: Vec::new(),
        attrs: Vec::new(),
        groups: Vec::new(),
        children: Vec::new(),
    };
    let root_range = Range {
        start: 0,
        end: text.len() as u32,
    };
    ast.groups.push(Group {
        name: Range { start: 0, end: 0 },
        args: (0, 0),
        attrs: (0, 0),
        children: (0, 0),
        range: root_range,
    });
    let mut tmp_attrs: Vec<Attr> = Vec::new();
    let mut tmp_children: Vec<u32> = Vec::new();
    let mut stack = vec![Open {
        group: 0,
        attrs_start: 0,
        children_start: 0,
    }];
    let mut peeked: Option<(Tok, Range)> = None;
    loop {
        let (tok, r) = match peeked.take() {
            Some(t) => t,
            None => lx.next()?,
        };
        match tok {
            Tok::Eof => {
                if stack.len() > 1 {
                    let g = stack.last().map_or(0, |o| o.group);
                    return Err(LibertyError::UnexpectedEof {
                        message: format!("group `{}` is missing its `}}`", ast.group_name(g)),
                        span: ast.span(ast.group(g).name),
                    });
                }
                close(
                    &mut ast,
                    &mut stack,
                    &mut tmp_attrs,
                    &mut tmp_children,
                    r.end,
                );
                return Ok(ast);
            }
            Tok::RBrace => {
                if stack.len() <= 1 {
                    return Err(lx.err(r.start as usize, r.end as usize, "unbalanced `}`"));
                }
                close(
                    &mut ast,
                    &mut stack,
                    &mut tmp_attrs,
                    &mut tmp_children,
                    r.end,
                );
            }
            Tok::Semi => {}
            Tok::Word => {
                let name = r;
                let (t2, r2) = lx.next()?;
                match t2 {
                    Tok::Colon => {
                        let (t3, r3) = lx.next()?;
                        if t3 == Tok::Eof {
                            return Err(LibertyError::UnexpectedEof {
                                message: format!("attribute `{}` has no value", ast.str(name)),
                                span: ast.span(name),
                            });
                        }
                        if !matches!(t3, Tok::Word | Tok::Str) {
                            return Err(lx.err(
                                r3.start as usize,
                                r3.end as usize,
                                format!("expected a value after `{}:`", ast.str(name)),
                            ));
                        }
                        let v = ast.values.len() as u32;
                        ast.values.push(Value { range: r3 });
                        let mut end = r3.end + u32::from(t3 == Tok::Str);
                        let (t4, r4) = lx.next()?;
                        if t4 == Tok::Semi {
                            end = r4.end;
                        } else {
                            peeked = Some((t4, r4));
                        }
                        tmp_attrs.push(Attr {
                            name,
                            values: (v, v + 1),
                            range: Range {
                                start: name.start,
                                end,
                            },
                        });
                    }
                    Tok::LParen => {
                        let v0 = ast.values.len() as u32;
                        let close_paren;
                        loop {
                            let (t, rr) = lx.next()?;
                            match t {
                                Tok::Word | Tok::Str => ast.values.push(Value { range: rr }),
                                Tok::Comma => {}
                                Tok::RParen => {
                                    close_paren = rr;
                                    break;
                                }
                                Tok::Eof => {
                                    return Err(LibertyError::UnexpectedEof {
                                        message: format!(
                                            "argument list of `{}` is missing its `)`",
                                            ast.str(name)
                                        ),
                                        span: ast.span(r2),
                                    });
                                }
                                _ => {
                                    return Err(lx.err(
                                        rr.start as usize,
                                        rr.end as usize,
                                        format!(
                                            "unexpected token in the arguments of `{}`",
                                            ast.str(name)
                                        ),
                                    ));
                                }
                            }
                        }
                        let v1 = ast.values.len() as u32;
                        let (t4, r4) = lx.next()?;
                        if t4 == Tok::LBrace {
                            let g = ast.groups.len() as u32;
                            ast.groups.push(Group {
                                name,
                                args: (v0, v1),
                                attrs: (0, 0),
                                children: (0, 0),
                                range: Range {
                                    start: name.start,
                                    end: r4.end,
                                },
                            });
                            tmp_children.push(g);
                            stack.push(Open {
                                group: g,
                                attrs_start: tmp_attrs.len(),
                                children_start: tmp_children.len(),
                            });
                        } else {
                            let mut end = close_paren.end;
                            if t4 == Tok::Semi {
                                end = r4.end;
                            } else {
                                peeked = Some((t4, r4));
                            }
                            tmp_attrs.push(Attr {
                                name,
                                values: (v0, v1),
                                range: Range {
                                    start: name.start,
                                    end,
                                },
                            });
                        }
                    }
                    Tok::Eof => {
                        return Err(LibertyError::UnexpectedEof {
                            message: format!("statement `{}` is incomplete", ast.str(name)),
                            span: ast.span(name),
                        });
                    }
                    _ => {
                        return Err(lx.err(
                            r2.start as usize,
                            r2.end as usize,
                            format!("expected `:` or `(` after `{}`", ast.str(name)),
                        ));
                    }
                }
            }
            _ => {
                return Err(lx.err(
                    r.start as usize,
                    r.end as usize,
                    "expected an attribute or group name",
                ));
            }
        }
    }
}

/// Closes the innermost open group: moves its items from the temporary
/// stacks into the global arrays (so they are contiguous) and records the
/// closing position.
fn close(
    ast: &mut Ast<'_>,
    stack: &mut Vec<Open>,
    tmp_attrs: &mut Vec<Attr>,
    tmp_children: &mut Vec<u32>,
    end: u32,
) {
    let Some(open) = stack.pop() else {
        return;
    };
    let a0 = ast.attrs.len() as u32;
    ast.attrs.extend(tmp_attrs.drain(open.attrs_start..));
    let c0 = ast.children.len() as u32;
    ast.children
        .extend(tmp_children.drain(open.children_start..));
    let g = &mut ast.groups[open.group as usize];
    g.attrs = (a0, ast.attrs.len() as u32);
    g.children = (c0, ast.children.len() as u32);
    if open.group != 0 {
        g.range.end = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Ast<'_>, LibertyError> {
        parse(s, FileId::from_raw(0))
    }

    #[test]
    fn nested_groups_and_attrs() {
        let ast =
            p("library (x) { a : 1; b(\"1, 2\", \\\n 3); g () { c : \"s\" } d : e }").unwrap();
        let lib = ast.group_children(0)[0];
        assert_eq!(ast.group_name(lib), "library");
        let names: Vec<_> = ast
            .group_attrs(lib)
            .iter()
            .map(|a| ast.attr_name(a))
            .collect();
        assert_eq!(names, ["a", "b", "d"]);
        let b = &ast.group_attrs(lib)[1];
        let vals: Vec<_> = ast
            .attr_values(b)
            .iter()
            .map(|v| ast.str(v.range))
            .collect();
        assert_eq!(vals, ["1, 2", "3"]);
        let g = ast.group_children(lib)[0];
        assert_eq!(ast.group_name(g), "g");
        assert_eq!(
            ast.str(ast.attr_values(&ast.group_attrs(g)[0])[0].range),
            "s"
        );
    }

    #[test]
    fn comments_and_errors() {
        assert!(p("/* c */ library (x) { // line\n a : 1 ; }").is_ok());
        let e = p("library (x) { a : 1;").unwrap_err();
        assert!(matches!(e, LibertyError::UnexpectedEof { .. }));
        assert_eq!(e.span().map(|s| (s.start, s.end)), Some((0, 7)));
        let e = p("library (x) { } }").unwrap_err();
        assert_eq!(e.span().map(|s| s.start), Some(16));
        assert!(p("a : \"x").is_err());
        assert!(p("/* x").is_err());
        assert!(p("a \\ b").is_err());
        assert!(p("a ; b").is_err());
    }
}
