//! Script language: ABC's command syntax for the implemented passes.
//!
//! A script is a sequence of commands separated by `;` or line breaks;
//! `#` starts a comment that runs to the end of the line. A command is a
//! pass mnemonic followed by flags:
//!
//! | Flag | Meaning | Field |
//! |---|---|---|
//! | `-l` | toggle level preservation (on by default, as in ABC) | [`PassOptions::keep_levels`] |
//! | `-z` | accept zero-gain replacements | [`PassOptions::zero_cost`] |
//! | `-K n` | cut size | [`PassOptions::cut_size`] |
//! | `-N n` | node count (e.g. resubstitution depth) | [`PassOptions::max_nodes`] |
//! | `-C n` | conflict limit | [`PassOptions::conflicts`] |
//!
//! A pass rejects flags it does not use ([`crate::Pass::flags`]). Numbers
//! may follow the letter directly (`-K6`) or as the next word (`-K 6`).
//! Parsing is linear in the script length.

use crate::{PassId, SynthError};
use std::fmt;

/// Options of one pass invocation (see the module documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassOptions {
    /// Preserve (or, for balancing, minimise) the number of levels.
    pub keep_levels: bool,
    /// Accept replacements that do not reduce the cost.
    pub zero_cost: bool,
    /// Cut size (`-K`).
    pub cut_size: Option<u32>,
    /// Node count (`-N`).
    pub max_nodes: Option<u32>,
    /// Conflict limit (`-C`).
    pub conflicts: Option<u64>,
}

impl Default for PassOptions {
    fn default() -> Self {
        Self {
            keep_levels: true,
            zero_cost: false,
            cut_size: None,
            max_nodes: None,
            conflicts: None,
        }
    }
}

/// One script command: a pass with its options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The pass.
    pub pass: PassId,
    /// Its options.
    pub options: PassOptions,
}

impl Step {
    /// The pass with default options.
    #[must_use]
    pub fn new(pass: PassId) -> Self {
        Self {
            pass,
            options: PassOptions::default(),
        }
    }
}

impl fmt::Display for Step {
    /// The command in script syntax, e.g. `b -l`; parsing it gives the
    /// same step back.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let o = &self.options;
        f.write_str(self.pass.pass().name())?;
        if !o.keep_levels {
            f.write_str(" -l")?;
        }
        if o.zero_cost {
            f.write_str(" -z")?;
        }
        if let Some(k) = o.cut_size {
            write!(f, " -K {k}")?;
        }
        if let Some(n) = o.max_nodes {
            write!(f, " -N {n}")?;
        }
        if let Some(c) = o.conflicts {
            write!(f, " -C {c}")?;
        }
        Ok(())
    }
}

/// Command names: mnemonic, pass, and whether the name implies `-z`.
const NAMES: &[(&str, PassId, bool)] = &[
    ("b", PassId::Balance, false),
    ("balance", PassId::Balance, false),
    ("rw", PassId::Rewrite, false),
    ("rewrite", PassId::Rewrite, false),
    ("rwz", PassId::Rewrite, true),
    ("rf", PassId::Refactor, false),
    ("refactor", PassId::Refactor, false),
    ("rfz", PassId::Refactor, true),
    ("rs", PassId::Resub, false),
    ("resub", PassId::Resub, false),
    ("fraig", PassId::Fraig, false),
    ("eg", PassId::Egraph, false),
    ("dch", PassId::Dch, false),
];

/// ABC's standard scripts, usable as commands (without flags).
pub const ALIASES: &[(&str, &str)] = &[
    ("resyn", "b; rw; rwz; b; rwz; b"),
    ("resyn2", "b; rw; rf; b; rw; rwz; b; rfz; rwz; b"),
    (
        "resyn2rs",
        "b; rs -K 6; rw; rs -K 6 -N 2; rf; rs -K 8; b; rs -K 8 -N 2; rw; rs -K 10; rwz; \
         rs -K 10 -N 2; b; rs -K 12; rfz; rs -K 12 -N 2; rwz; b",
    ),
    (
        "compress2rs",
        "b -l; rs -K 6 -l; rw -l; rs -K 6 -N 2 -l; rf -l; rs -K 8 -l; b -l; rs -K 8 -N 2 -l; \
         rw -l; rs -K 10 -l; rwz -l; rs -K 10 -N 2 -l; b -l; rs -K 12 -l; rfz -l; \
         rs -K 12 -N 2 -l; rwz -l; b -l",
    ),
];

/// Parses a script.
///
/// # Errors
/// [`SynthError::Script`] with the byte offset of the offending word: an
/// unknown command, a flag the pass does not accept, or a missing or
/// malformed number.
pub fn parse_script(text: &str) -> Result<Vec<Step>, SynthError> {
    let err = |position: usize, message: String| SynthError::Script { position, message };
    let mut steps = Vec::new();
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let code = line.split('#').next().unwrap_or("");
        let mut cmd_start = line_start;
        for cmd in code.split(';') {
            let words = words(cmd, cmd_start);
            cmd_start += cmd.len() + 1;
            let Some(&(name_at, name)) = words.first() else {
                continue;
            };
            if let Some(&(_, body)) = ALIASES.iter().find(|a| a.0 == name) {
                if let Some(&(at, _)) = words.get(1) {
                    return Err(err(at, format!("`{name}` takes no flags")));
                }
                steps.extend(parse_script(body)?);
                continue;
            }
            let &(_, pass, zero) = NAMES
                .iter()
                .find(|e| e.0 == name)
                .ok_or_else(|| err(name_at, format!("unknown command `{name}`")))?;
            let accepted = pass.pass().flags();
            let mut options = PassOptions {
                zero_cost: zero,
                ..PassOptions::default()
            };
            let mut i = 1;
            while i < words.len() {
                let (at, w) = words[i];
                i += 1;
                let Some(flag) = w.strip_prefix('-') else {
                    return Err(err(at, format!("expected a flag, found `{w}`")));
                };
                let mut chars = flag.chars();
                let Some(letter) = chars.next() else {
                    return Err(err(at, "empty flag `-`".into()));
                };
                if !accepted.contains(letter) {
                    return Err(err(at, format!("`{name}` does not take `-{letter}`")));
                }
                let attached = chars.as_str();
                match letter {
                    'l' | 'z' if !attached.is_empty() => {
                        return Err(err(at, format!("unexpected text after `-{letter}`")));
                    }
                    'l' => options.keep_levels = !options.keep_levels,
                    'z' => options.zero_cost = !options.zero_cost,
                    'K' | 'N' | 'C' => {
                        let (num_at, num) = if attached.is_empty() {
                            let &(a, n) = words
                                .get(i)
                                .ok_or_else(|| err(at, format!("`-{letter}` needs a number")))?;
                            i += 1;
                            (a, n)
                        } else {
                            (at + 2, attached)
                        };
                        let v: u64 = num
                            .parse()
                            .map_err(|_| err(num_at, format!("`{num}` is not a number")))?;
                        let small = || {
                            u32::try_from(v).map_err(|_| err(num_at, format!("{v} is too large")))
                        };
                        match letter {
                            'K' => options.cut_size = Some(small()?),
                            'N' => options.max_nodes = Some(small()?),
                            _ => options.conflicts = Some(v),
                        }
                    }
                    _ => return Err(err(at, format!("unknown flag `-{letter}`"))),
                }
            }
            steps.push(Step { pass, options });
        }
        line_start += line.len();
    }
    Ok(steps)
}

/// Whitespace-separated words of `s` with their byte offsets (`base` is
/// the offset of `s` in the script).
fn words(s: &str, base: usize) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        if c.is_whitespace() {
            if let Some(b) = start.take() {
                out.push((base + b, &s[b..i]));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(b) = start {
        out.push((base + b, &s[b..]));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn scripts_parse_and_print() {
        let s = parse_script("b; balance -l\n  # comment ; b -K 3\nb -l -l").unwrap();
        assert_eq!(s.len(), 3);
        assert!(s[0].options.keep_levels);
        assert!(!s[1].options.keep_levels);
        assert!(s[2].options.keep_levels, "-l toggles");
        let text: Vec<String> = s.iter().map(ToString::to_string).collect();
        assert_eq!(text, ["b", "b -l", "b"]);
        for t in &text {
            assert_eq!(&parse_script(t).unwrap()[0].to_string(), t);
        }
        assert!(parse_script(" ;; \n# only a comment\n").unwrap().is_empty());
    }

    #[test]
    fn errors_point_at_the_offending_word() {
        let pos = |t: &str| match parse_script(t) {
            Err(SynthError::Script { position, .. }) => position,
            other => panic!("{other:?}"),
        };
        assert_eq!(pos("b; xyz"), 3);
        assert_eq!(pos("b -q"), 2);
        assert_eq!(pos("b\nb -K 4"), 4, "balance takes no -K");
        assert_eq!(pos("b -lx"), 2);
        assert_eq!(pos("b x"), 2);
    }
}
