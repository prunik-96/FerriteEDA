//! DRAT proof output (Wetzler, Heule & Hunt, SAT 2014).
//!
//! The solver logs every learnt, strengthened or resolved clause as an
//! addition and every removed clause as a deletion, in either the textual
//! format (`1 -2 0`, `d 1 -2 0`) or the binary format (`a`/`d` byte followed
//! by variable-length encoded `2·|l| + sign` literals and a `0` byte), both
//! accepted by `drat-trim`. Proofs can also be kept in memory for the
//! built-in checker ([`crate::drat`]).

use std::io::{self, Write};

use crate::types::Lit;

/// Encoding of a DRAT proof stream.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum ProofFormat {
    /// Human-readable DIMACS-like lines.
    #[default]
    Text,
    /// Compact binary DRAT.
    Binary,
}

/// One proof step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofStep {
    /// A clause added (must be RUP or RAT on its first literal).
    Add(Vec<Lit>),
    /// A clause deleted.
    Delete(Vec<Lit>),
}

enum Sink {
    Writer(Box<dyn Write + Send>, ProofFormat),
    Memory(Vec<ProofStep>),
}

/// Destination of proof steps.
pub struct Proof {
    sink: Sink,
    buf: Vec<u8>,
    error: Option<io::Error>,
    steps: u64,
}

impl std::fmt::Debug for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proof")
            .field("steps", &self.steps)
            .finish_non_exhaustive()
    }
}

impl Proof {
    /// Streams the proof to `writer` (wrap files in a `BufWriter`).
    #[must_use]
    pub fn to_writer(writer: Box<dyn Write + Send>, format: ProofFormat) -> Self {
        Self {
            sink: Sink::Writer(writer, format),
            buf: Vec::with_capacity(256),
            error: None,
            steps: 0,
        }
    }

    /// Keeps the proof in memory (see [`Proof::steps`]).
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            sink: Sink::Memory(Vec::new()),
            buf: Vec::new(),
            error: None,
            steps: 0,
        }
    }

    /// Recorded steps of an in-memory proof (empty for streamed proofs).
    #[must_use]
    pub fn steps(&self) -> &[ProofStep] {
        match &self.sink {
            Sink::Memory(v) => v,
            Sink::Writer(..) => &[],
        }
    }

    /// Number of steps emitted.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.steps
    }

    /// `true` if nothing was emitted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps == 0
    }

    pub(crate) fn add(&mut self, lits: &[Lit]) {
        self.emit(false, lits);
    }

    pub(crate) fn delete(&mut self, lits: &[Lit]) {
        self.emit(true, lits);
    }

    fn emit(&mut self, delete: bool, lits: &[Lit]) {
        self.steps += 1;
        match &mut self.sink {
            Sink::Memory(v) => v.push(if delete {
                ProofStep::Delete(lits.to_vec())
            } else {
                ProofStep::Add(lits.to_vec())
            }),
            Sink::Writer(w, format) => {
                if self.error.is_some() {
                    return;
                }
                self.buf.clear();
                match format {
                    ProofFormat::Text => {
                        if delete {
                            self.buf.extend_from_slice(b"d ");
                        }
                        for l in lits {
                            let _ = write!(self.buf, "{} ", l.to_dimacs());
                        }
                        self.buf.extend_from_slice(b"0\n");
                    }
                    ProofFormat::Binary => {
                        self.buf.push(if delete { b'd' } else { b'a' });
                        for l in lits {
                            let mut x =
                                2 * (u64::from(l.var().raw()) + 1) + u64::from(l.is_negated());
                            while x > 127 {
                                self.buf.push((x as u8 & 0x7f) | 0x80);
                                x >>= 7;
                            }
                            self.buf.push(x as u8);
                        }
                        self.buf.push(0);
                    }
                }
                if let Err(e) = w.write_all(&self.buf) {
                    self.error = Some(e);
                }
            }
        }
    }

    /// Flushes a streamed proof and reports the first I/O error, if any.
    ///
    /// # Errors
    /// The first error returned by the underlying writer.
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        if let Sink::Writer(w, _) = &mut self.sink {
            w.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Var;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .map_err(|_| io::Error::other("poisoned"))?
                .extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn text_and_binary_encodings() {
        let lits = [Var::new(0).pos(), Var::new(99).neg()];
        let s = Shared::default();
        let mut p = Proof::to_writer(Box::new(s.clone()), ProofFormat::Text);
        p.add(&lits);
        p.delete(&lits[..1]);
        p.flush().unwrap();
        assert_eq!(
            String::from_utf8(s.0.lock().unwrap().clone()).unwrap(),
            "1 -100 0\nd 1 0\n"
        );
        let s = Shared::default();
        let mut p = Proof::to_writer(Box::new(s.clone()), ProofFormat::Binary);
        p.add(&lits);
        p.flush().unwrap();
        // 1 → 2, -100 → 201 = 0xc9 → [0xc9 & 0x7f | 0x80, 0x01]
        assert_eq!(*s.0.lock().unwrap(), vec![b'a', 2, 0xc9, 0x01, 0]);
        let mut m = Proof::in_memory();
        m.add(&lits);
        assert_eq!(m.steps(), &[ProofStep::Add(lits.to_vec())]);
        assert_eq!(m.len(), 1);
    }
}
