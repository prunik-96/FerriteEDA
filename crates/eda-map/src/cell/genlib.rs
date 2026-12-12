//! Reader for genlib cell libraries (SIS; ABC `read_genlib`, `mioRead.c`).
//!
//! A genlib file is a list of statements; `#` starts a comment that runs
//! to the end of the line.
//!
//! ```text
//! GATE <name> <area> <output>=<expression>;
//! PIN <pin|*> <INV|NONINV|UNKNOWN> <input-load> <max-load>
//!     <rise-block-delay> <rise-fanout-delay> <fall-block-delay> <fall-fanout-delay>
//! ```
//!
//! The expression syntax is that of [`super::expr`]. The pins of a gate
//! are its `PIN` statements in order; `PIN *` gives every variable of the
//! expression the same parameters, in order of first appearance (as ABC
//! does). A gate without `PIN` statements has no inputs (constants).
//!
//! Problems are reported as [`eda_core::Diagnostic`]s with spans into the
//! file; the reader never panics on any input. Errors (a malformed
//! statement, number or expression, a variable without a pin) make
//! [`read_genlib`] fail after reading the whole file, so that all of them
//! are reported. Constructs the mapper does not use are skipped with a
//! warning: latches (`LATCH` with its `SEQ`, `CONTROL` and `CONSTRAINT`
//! statements), gates with more than six inputs, pins that do not occur in
//! the function, and repeated gate names (the first definition is kept).
//!
//! Diagnostic codes: `GENLIB001` unexpected text, `GENLIB002` unexpected
//! end of file, `GENLIB003` invalid number, `GENLIB004` invalid pin phase,
//! `GENLIB005` missing `=`, `GENLIB010` invalid expression, `GENLIB020`
//! variable without a pin, `GENLIB021` unused pin, `GENLIB022` repeated
//! pin, `GENLIB023` `PIN *` mixed with named pins, `GENLIB024` invalid
//! cell (negative number), `GENLIB030` latch skipped, `GENLIB031` too many
//! inputs, `GENLIB032` repeated gate name.

use super::expr::parse_expr;
use super::library::{Cell, CellDefError, Library, MAX_CELL_INPUTS, Pin, PinPhase};
use eda_core::{Diagnostic, Diagnostics, FileId, Span};

/// A genlib file that could not be read.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{}", first_error(.diagnostics))]
pub struct GenlibError {
    /// All diagnostics, errors and warnings, in file order.
    pub diagnostics: Diagnostics,
}

fn first_error(d: &Diagnostics) -> String {
    d.items()
        .iter()
        .find(|x| x.severity == eda_core::Severity::Error)
        .map_or_else(
            || "invalid genlib library".to_string(),
            |x| x.message.clone(),
        )
}

struct Cursor<'a> {
    text: &'a str,
    pos: usize,
    file: FileId,
}

impl<'a> Cursor<'a> {
    fn span(&self, s: usize, e: usize) -> Span {
        Span::new(self.file, s as u32, e as u32)
    }

    /// Skips whitespace and comments.
    fn skip_blank(&mut self) {
        let b = self.text.as_bytes();
        while self.pos < b.len() {
            if b[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            } else if b[self.pos] == b'#' {
                while self.pos < b.len() && b[self.pos] != b'\n' {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    /// The next whitespace-separated word (ending also at `#` and, if
    /// `stop_at_eq`, at `=`), or `None` at the end of the file.
    fn word(&mut self, stop_at_eq: bool) -> Option<(&'a str, Span)> {
        self.skip_blank();
        let b = self.text.as_bytes();
        let start = self.pos;
        while self.pos < b.len()
            && !b[self.pos].is_ascii_whitespace()
            && b[self.pos] != b'#'
            && !(stop_at_eq && b[self.pos] == b'=')
        {
            self.pos += 1;
        }
        (self.pos > start).then(|| (&self.text[start..self.pos], self.span(start, self.pos)))
    }

    /// Peeks at the next word without consuming it.
    fn peek_word(&mut self) -> Option<&'a str> {
        let save = self.pos;
        let w = self.word(false).map(|(w, _)| w);
        self.pos = save;
        w
    }

    fn at_eof(&mut self) -> bool {
        self.skip_blank();
        self.pos >= self.text.len()
    }
}

struct RawPin {
    name: String,
    span: Span,
    pin: Pin,
}

struct Reader<'a> {
    cur: Cursor<'a>,
    diags: Diagnostics,
}

impl<'a> Reader<'a> {
    fn error(&mut self, code: &str, span: Span, msg: impl Into<String>, label: impl Into<String>) {
        self.diags.push(
            Diagnostic::error(msg)
                .with_code(code)
                .with_primary(span, label),
        );
    }

    fn warning(
        &mut self,
        code: &str,
        span: Span,
        msg: impl Into<String>,
        label: impl Into<String>,
    ) {
        self.diags.push(
            Diagnostic::warning(msg)
                .with_code(code)
                .with_primary(span, label),
        );
    }

    /// Reads a required word; reports `GENLIB002` at the end of the file.
    fn field(&mut self, what: &str, stop_at_eq: bool) -> Option<(&'a str, Span)> {
        let w = self.cur.word(stop_at_eq);
        if w.is_none() {
            let at = self.cur.text.len();
            let span = self.cur.span(at, at);
            self.error(
                "GENLIB002",
                span,
                "unexpected end of file",
                format!("expected {what}"),
            );
        }
        w
    }

    fn number(&mut self, what: &str) -> Option<f64> {
        let (w, span) = self.field(what, false)?;
        match w.parse::<f64>() {
            Ok(v) if v.is_finite() => Some(v),
            _ => {
                self.error(
                    "GENLIB003",
                    span,
                    format!("invalid {what}"),
                    "expected a number",
                );
                None
            }
        }
    }

    /// Skips to the next `GATE` or `LATCH` (error recovery: the rest of
    /// the current gate, its pins included, is dropped).
    fn recover(&mut self) {
        while let Some(w) = self.cur.peek_word() {
            if matches!(w, "GATE" | "LATCH") {
                return;
            }
            let _ = self.cur.word(false);
        }
    }

    /// `PIN` after the keyword.
    fn pin(&mut self) -> Option<RawPin> {
        let (name, span) = self.field("a pin name", false)?;
        let (ph, ph_span) = self.field("a pin phase", false)?;
        let phase = match ph {
            "INV" => PinPhase::Inv,
            "NONINV" => PinPhase::NonInv,
            "UNKNOWN" => PinPhase::Unknown,
            _ => {
                self.error(
                    "GENLIB004",
                    ph_span,
                    "invalid pin phase",
                    "expected INV, NONINV or UNKNOWN",
                );
                return None;
            }
        };
        let mut v = [0.0f64; 6];
        for (x, what) in v.iter_mut().zip([
            "input load",
            "max load",
            "rise block delay",
            "rise fanout delay",
            "fall block delay",
            "fall fanout delay",
        ]) {
            *x = self.number(what)?;
        }
        Some(RawPin {
            name: name.to_string(),
            span,
            pin: Pin {
                name: name.to_string(),
                phase,
                load: v[0],
                max_load: v[1],
                rise_block: v[2],
                rise_fanout: v[3],
                fall_block: v[4],
                fall_fanout: v[5],
            },
        })
    }

    /// `GATE`/`LATCH` after the keyword, up to and including the `;`.
    /// Returns name, area, output name, expression text and its offset.
    fn header(&mut self) -> Option<(&'a str, Span, f64, &'a str, &'a str, usize)> {
        let (name, name_span) = self.field("a gate name", false)?;
        let area = self.number("area")?;
        let (out, out_span) = self.field("an output pin name", true)?;
        self.cur.skip_blank();
        let b = self.cur.text.as_bytes();
        if self.cur.pos >= b.len() || b[self.cur.pos] != b'=' {
            self.error(
                "GENLIB005",
                out_span,
                "missing `=` after the output pin",
                "expected `<output>=<expression>;`",
            );
            return None;
        }
        self.cur.pos += 1;
        let start = self.cur.pos;
        let Some(len) = self.cur.text[start..].find(';') else {
            let at = self.cur.text.len();
            let span = self.cur.span(at, at);
            self.error(
                "GENLIB002",
                span,
                "unexpected end of file",
                "expected `;` after the expression",
            );
            self.cur.pos = at;
            return None;
        };
        self.cur.pos = start + len + 1;
        Some((
            name,
            name_span,
            area,
            out,
            &self.cur.text[start..start + len],
            start,
        ))
    }

    fn gate(&mut self, lib: &mut Library) {
        let Some((name, name_span, area, out, expr_text, expr_at)) = self.header() else {
            self.recover();
            return;
        };
        let mut pins: Vec<RawPin> = Vec::new();
        while self.cur.peek_word() == Some("PIN") {
            let _ = self.cur.word(false);
            let Some(p) = self.pin() else {
                self.recover();
                return;
            };
            pins.push(p);
        }
        let parsed = match parse_expr(expr_text, self.cur.file, expr_at as u32) {
            Ok(p) => p,
            Err(d) => {
                self.diags.push(d);
                return;
            }
        };
        // Pin order: `PIN *` = variables in order of appearance.
        let star = pins.iter().position(|p| p.name == "*");
        let cell_pins: Vec<(Pin, Span)> = if let Some(s) = star {
            if pins.len() > 1 {
                let span = pins[usize::from(s == 0)].span;
                self.error(
                    "GENLIB023",
                    span,
                    "`PIN *` mixed with named pins",
                    "named pin of a gate that has `PIN *`",
                );
                return;
            }
            let p = &pins[s].pin;
            parsed
                .vars
                .iter()
                .map(|(v, sp)| {
                    (
                        Pin {
                            name: v.clone(),
                            ..p.clone()
                        },
                        *sp,
                    )
                })
                .collect()
        } else {
            let mut kept = Vec::new();
            for (i, p) in pins.iter().enumerate() {
                if pins[..i].iter().any(|q| q.name == p.name) {
                    self.error(
                        "GENLIB022",
                        p.span,
                        format!("pin `{}` is declared twice", p.name),
                        "repeated pin",
                    );
                    return;
                }
                if parsed.vars.iter().any(|(v, _)| *v == p.name) {
                    kept.push((p.pin.clone(), p.span));
                } else {
                    self.warning(
                        "GENLIB021",
                        p.span,
                        format!(
                            "pin `{}` does not occur in the function of `{name}`; it is dropped",
                            p.name
                        ),
                        "unused pin",
                    );
                }
            }
            let mut missing = false;
            for (v, sp) in &parsed.vars {
                if !kept.iter().any(|(p, _)| p.name == *v) {
                    self.error(
                        "GENLIB020",
                        *sp,
                        format!("variable `{v}` of gate `{name}` has no PIN statement"),
                        "no pin of this name",
                    );
                    missing = true;
                }
            }
            if missing {
                return;
            }
            kept
        };
        if cell_pins.len() > MAX_CELL_INPUTS {
            self.warning(
                "GENLIB031",
                name_span,
                format!("gate `{name}` has {} inputs; gates with more than {MAX_CELL_INPUTS} are skipped", cell_pins.len()),
                "skipped",
            );
            return;
        }
        // Variables are numbered by first appearance; renumber them by pin.
        let map: Vec<u8> = parsed
            .vars
            .iter()
            .map(|(v, _)| {
                cell_pins
                    .iter()
                    .position(|(p, _)| p.name == *v)
                    .unwrap_or(0) as u8
            })
            .collect();
        let Some(expr) = parsed.expr.remap(&map, cell_pins.len() as u32) else {
            return;
        };
        let cell = Cell {
            name: name.to_string(),
            area,
            output: out.to_string(),
            pins: cell_pins.into_iter().map(|(p, _)| p).collect(),
            expr,
            truth: 0,
        };
        match lib.push(cell) {
            Ok(_) => {}
            Err(CellDefError::Duplicate(n)) => self.warning(
                "GENLIB032",
                name_span,
                format!("gate `{n}` is defined twice; the first definition is kept"),
                "repeated gate",
            ),
            Err(e) => self.error("GENLIB024", name_span, e.to_string(), "invalid gate"),
        }
    }

    /// `LATCH` after the keyword, with its trailing statements.
    fn latch(&mut self, kw_span: Span) {
        let _ = self.header();
        while let Some(w) = self.cur.peek_word() {
            if matches!(w, "GATE" | "LATCH") {
                break;
            }
            let _ = self.cur.word(false);
        }
        self.warning(
            "GENLIB030",
            kw_span,
            "latches are not supported by the combinational mapper; skipped",
            "latch",
        );
    }
}

/// Reads a genlib library from `text`, the contents of `file`.
///
/// Returns the library and the warnings. The library is named after
/// nothing (`name` is empty); set [`Library::name`] as needed.
///
/// Complexity: `O(n + g²)` for `n` bytes and `g` gates (the duplicate-name
/// check is linear per gate); never recursive.
///
/// # Errors
/// [`GenlibError`] with all diagnostics if the file has at least one
/// error (see the module documentation for the codes).
pub fn read_genlib(text: &str, file: FileId) -> Result<(Library, Diagnostics), GenlibError> {
    let mut r = Reader {
        cur: Cursor { text, pos: 0, file },
        diags: Diagnostics::new(),
    };
    let mut lib = Library::new("");
    while !r.cur.at_eof() {
        let Some((w, span)) = r.cur.word(false) else {
            break;
        };
        match w {
            "GATE" => r.gate(&mut lib),
            "LATCH" => r.latch(span),
            "PIN" => {
                r.error(
                    "GENLIB001",
                    span,
                    "PIN outside a gate",
                    "expected GATE before this",
                );
                r.recover();
            }
            _ => {
                r.error(
                    "GENLIB001",
                    span,
                    "unexpected text",
                    "expected GATE or LATCH",
                );
                r.recover();
            }
        }
    }
    if r.diags.has_errors() {
        return Err(GenlibError {
            diagnostics: r.diags,
        });
    }
    Ok((lib, r.diags))
}

/// Writes `lib` in genlib syntax: one `GATE` per cell with one `PIN` per
/// input, in pin order. Reading the text back with [`read_genlib`] gives
/// the same cells (names, areas, pins, functions).
///
/// Complexity: `O(output size)`.
#[must_use]
pub fn write_genlib(lib: &Library) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for (_, c) in lib.cells().iter_enumerated() {
        let names: Vec<&str> = c.pins.iter().map(|p| p.name.as_str()).collect();
        let _ = writeln!(
            out,
            "GATE {} {} {}={};",
            c.name,
            c.area,
            c.output,
            c.expr.to_genlib(&names)
        );
        for p in &c.pins {
            let phase = match p.phase {
                PinPhase::Inv => "INV",
                PinPhase::NonInv => "NONINV",
                PinPhase::Unknown => "UNKNOWN",
            };
            let _ = writeln!(
                out,
                "    PIN {} {phase} {} {} {} {} {} {}",
                p.name,
                p.load,
                p.max_load,
                p.rise_block,
                p.rise_fanout,
                p.fall_block,
                p.fall_fanout
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::tt::VAR_MASKS;

    const A: u64 = VAR_MASKS[0];
    const B: u64 = VAR_MASKS[1];
    const C: u64 = VAR_MASKS[2];

    fn read(s: &str) -> Result<(Library, Diagnostics), GenlibError> {
        read_genlib(s, FileId::from_raw(0))
    }

    fn codes(d: &Diagnostics) -> Vec<&str> {
        d.items().iter().filter_map(|x| x.code.as_deref()).collect()
    }

    const SMALL: &str = "\
# a small library
GATE zero 0 Y=CONST0;
GATE one  0 Y=CONST1;
GATE inv1 1 Y=!a;          PIN * INV 1 999 1 0.2 1 0.2
GATE inv2 2 Y=a';          PIN * INV 2 999 0.5 0.1 0.5 0.1
GATE buf  2 Y=a;           PIN * NONINV 1 999 1.5 0.2 1.5 0.2
GATE nand2 2 Y=!(a*b);
    PIN a INV 1 999 1.0 0.2 1.1 0.2
    PIN b INV 1 999 1.2 0.2 1.3 0.2
GATE aoi21 3 Y = !(a b + c) ; PIN * INV 1 999 1.6 0.2 1.6 0.2
GATE mux 4 Y=s*b+s'*a;
    PIN a NONINV 1 999 2 0 2 0
    PIN b NONINV 1 999 2 0 2 0
    PIN s UNKNOWN 1 999 2.5 0 2.5 0
";

    #[test]
    fn reads_gates_pins_and_specials() {
        let (lib, w) = read(SMALL).unwrap();
        assert!(w.items().is_empty(), "{w:?}");
        assert_eq!(lib.len(), 8);
        let nand = lib.cell(lib.cell_by_name("nand2").unwrap());
        assert_eq!(nand.truth, !(A & B));
        assert_eq!(nand.pins[1].name, "b");
        assert!((nand.pins[1].delay() - 1.3).abs() < 1e-12);
        assert!((nand.area - 2.0).abs() < 1e-12);
        let aoi = lib.cell(lib.cell_by_name("aoi21").unwrap());
        assert_eq!(aoi.truth, !((A & B) | C));
        assert_eq!(aoi.pins.len(), 3);
        // Pin order of a named gate is the PIN order, not appearance.
        let mux = lib.cell(lib.cell_by_name("mux").unwrap());
        assert_eq!(mux.truth, (C & B) | (!C & A));
        assert_eq!(lib.inverter(), lib.cell_by_name("inv1"));
        assert_eq!(lib.buffer(), lib.cell_by_name("buf"));
        assert_eq!(lib.const0(), lib.cell_by_name("zero"));
        assert_eq!(lib.const1(), lib.cell_by_name("one"));
        assert!(mux.has_full_support());
    }

    #[test]
    fn skips_latches_wide_gates_unused_pins_and_duplicates() {
        let text = "\
GATE and2 1 Y=a*b; PIN * NONINV 1 9 1 0 1 0
LATCH dff 5 Q=D; PIN D NONINV 1 9 1 0 1 0
  SEQ Q ANY ACTIVE_HIGH
  CONTROL CLK 1 9 1 0 1 0
  CONSTRAINT D 0.1 0.1
GATE and7 1 Y=a*b*c*d*e*f*g; PIN * NONINV 1 9 1 0 1 0
GATE weird 1 Y=a; PIN a NONINV 1 9 1 0 1 0 PIN z NONINV 1 9 1 0 1 0
GATE and2 3 Y=a*b; PIN * NONINV 1 9 1 0 1 0
";
        let (lib, w) = read(text).unwrap();
        assert_eq!(
            codes(&w),
            ["GENLIB030", "GENLIB031", "GENLIB021", "GENLIB032"]
        );
        assert_eq!(lib.len(), 2);
        assert!((lib.cell(lib.cell_by_name("and2").unwrap()).area - 1.0).abs() < 1e-12);
        assert_eq!(lib.cell(lib.cell_by_name("weird").unwrap()).pins.len(), 1);
    }

    #[test]
    fn errors_are_collected_with_spans() {
        let text = "\
GATE g1 x Y=a; PIN * NONINV 1 9 1 0 1 0
GATE g2 1 Y=a*; PIN * NONINV 1 9 1 0 1 0
GATE g3 1 Y=a*b; PIN a NONINV 1 9 1 0 1 0
GATE g4 1 Y=a; PIN a FOO 1 9 1 0 1 0
GATE g5 1 Y a;
PIN a NONINV 1 9 1 0 1 0
GATE g6 -1 Y=a; PIN * NONINV 1 9 1 0 1 0
GATE g7 1 Y=a; PIN * NONINV 1 9 1 0
";
        let e = read(text).unwrap_err();
        let c = codes(&e.diagnostics);
        assert_eq!(
            c,
            [
                "GENLIB003",
                "GENLIB010",
                "GENLIB020",
                "GENLIB004",
                "GENLIB005",
                "GENLIB024",
                "GENLIB002"
            ],
            "{:?}",
            e.diagnostics
        );
        let first = e.diagnostics.items()[0].primary_span().unwrap();
        assert_eq!(&text[first.start as usize..first.end as usize], "x");
        let third = e.diagnostics.items()[2].primary_span().unwrap();
        assert_eq!(&text[third.start as usize..third.end as usize], "b");
        assert!(e.to_string().contains("invalid area"));
    }

    #[test]
    fn write_then_read_gives_the_same_cells() {
        let (lib, _) = read(SMALL).unwrap();
        let text = write_genlib(&lib);
        let (again, w) = read(&text).unwrap();
        assert!(w.items().is_empty(), "{w:?}");
        assert_eq!(lib.cells().as_slice(), again.cells().as_slice());
    }

    #[test]
    fn empty_and_comment_only_files() {
        let (lib, w) = read("").unwrap();
        assert!(lib.is_empty() && w.items().is_empty());
        let (lib, _) = read("# nothing\n   # here\n").unwrap();
        assert!(lib.is_empty());
        assert!(read("GATE").is_err());
        assert!(read("GATE a 1 Y=b").is_err());
        let e = read("foo bar\nGATE a 1 Y=CONST0;\nPIN x INV 1 1 1 1 1 1").unwrap_err();
        assert_eq!(codes(&e.diagnostics), ["GENLIB001", "GENLIB021"]);
        let e = read("PIN x INV 1 1 1 1 1 1").unwrap_err();
        assert_eq!(codes(&e.diagnostics), ["GENLIB001"]);
    }
}
