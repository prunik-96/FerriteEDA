# ADR-031 — eda-frontend: token-level preprocessor, explicit-stack parser, flat AST

**Context.** Milestone B2 (`docs/parallel-plan.md` §3) needs the core of
the Verilog front end: preprocessor, lexer, parser and AST with spans,
for Verilog-2005 (IEEE 1364-2005) plus the SystemVerilog subset that
open-source RTL uses (IEEE 1800-2017: `logic`, `always_ff/comb/latch`,
`typedef enum`, packed arrays, `int/bit/byte`, `'0/'1`, casts).
Elaboration (B3, `read_verilog` → `Design`, §2 contract) builds on the
AST. Requirements: never panic, never overflow the stack on any input
nesting, diagnostics through `eda_core::diag` with error recovery,
per-file parsing as an incremental `eda_query` query, deterministic. No
third-party parser crate: `sv-parser` (nom, recursive descent over the
full 1800 grammar, ~100 k lines generated) recurses on nesting and its
AST is far from what elaboration needs; `tree-sitter-verilog` is a C
dependency with an untyped CST; slang is C++.

**Decision.**

* **Pipeline.** Byte-table lexer → token-level preprocessor →
  parser → `SourceUnit`. The lexer keeps directives as tokens and drops
  comments, recording only `NL_BEFORE`/`WS_BEFORE` flags per token
  (newline ends a directive; `\`+newline is a continuation). Lexical
  errors are `Error` tokens, reported only when they survive
  preprocessing, so garbage in an inactive `` `ifdef `` branch is
  never an error.
* **Keywords by language.** 1364-2005 keywords in every file, except
  the configuration keywords (`cell`, `config`, `design`, `library`,
  `use`, ...) and charge strengths (`small`, `medium`, `large`), which
  are identifiers (yosys `tests/simple` uses them as names). SV keywords
  only in SystemVerilog files (`.sv`/`.svh`, or
  `PreprocessOptions::language`); `memory.v` uses `bit` as a port name.
  `assert`/`assume`/`cover`/`restrict`/`property` are keywords in both
  (as in Yosys), since Verilog designs contain immediate assertions.
* **Preprocessor** (1364-2005 §19, 1800-2017 §22), iterative over a
  stack of token sources (files and expansions). `` `define `` with
  formal arguments and SV defaults (`` `define F(a, b = 2) ``),
  `` `undef ``, `` `undefineall ``, the `` `ifdef `` family (nested,
  `elsif`), `` `include "f" `` / `<f>` through an `IncludeResolver`
  trait, pasting `` `` ``, stringification `` `"…`" `` with `` `\`" ``.
  Arguments are substituted unexpanded and rescanned. Recursion is
  detected through the expansion chain: a token produced by the *body* of
  `M` cannot expand `M` again, while argument tokens keep their origin,
  so `` `F(`F(1)) `` works and `` `define A `A `` is an error. Limits
  (errors, never loops or memory exhaustion): expansion depth 256,
  include depth 32, 2²⁰ expansions and 2²² tokens per file.
  `` `timescale ``, `` `default_nettype ``, `` `celldefine `` /
  `` `endcelldefine ``, `` `(no)unconnected_drive `` and `` `resetall ``
  become `DirectiveState` changes keyed by token index; each `Module`
  stores the state at its `module` keyword. `` `line ``, `` `pragma ``,
  `` `protect `` and `` `end_keywords `` are skipped to the end of the
  line; `` `begin_keywords `` likewise, with a warning (the keyword set
  follows the language). `` `__FILE__ ``/`` `__LINE__ `` are not
  predefined. Command-line defines (`PreprocessOptions::defines`) get a
  zero-width span at the start of the main file.
* **Span model.** Every token carries `span` (where its text physically
  is: the file, or the macro body) and `site` (where it appears in the
  compiled file: the outermost macro call `` `NAME(…) ``, or `span`), plus
  the index of its `Expansion` (name, call site, definition span,
  parent). AST spans are built from sites, so they always lie in the
  compiled file or its includes and can be joined. Diagnostics put the
  primary label at the site and secondary labels at the macro-body token
  ("in expansion of macro `X`") and at the `` `define `` ("macro `X`
  defined here"). Macro arguments keep their own spans.
* **No recursion anywhere.** Three push-down automata with explicit
  frame stacks: expressions (operator-precedence parsing; operator
  frames `Unary`/`Binary`/`Colon` reduced by 1364-2005 Table 5-4
  precedence — unary > `**` > `* / %` > `+ -` > shifts > relational >
  equality > `&` > `^ ~^` > `|` > `&&` > `||` > `?:`, binary operators
  left-associative, `?:` right-associative; bracket frames for
  parentheses incl. `min:typ:max`, concatenation, replication, calls,
  selects `[i]`/`[a:b]`/`[a+:w]`/`[a-:w]`, casts, and the `?` of a
  conditional), statements (`begin`/`fork`, `if`/`else`, `case` items,
  loops, timing controls, `wait`, assertion actions), and module /
  generate items (container frames for the module body, `generate`
  regions, generate blocks and generate `case`; single-item frames for
  `if`/`else`, `for` and case arms). A `<=` at bracket depth 0 ends the
  left-hand side of a statement. The AST printer is iterative too, and
  the AST has no `Box`, so clone/compare/drop never recurse: 100 000
  nested parentheses, unary operators, concatenations, conditionals,
  `begin`/`end`, `if`/`else`, generate blocks and `` `ifdef ``s parse in
  tests on the default 2 MiB test-thread stack.
* **AST** (`eda_frontend::ast`): one `IndexVec` per node kind with
  typed `u32` ids (`ExprId`, `StmtId`, `ItemId`, `ModuleId`, `TypeId`,
  `DimId`, `DeclId`, `PortId`, `ConnId`, `InstId`, `CaseItemId`,
  `GenArmId`, `AttrId`, `EventId`, `TimingId`, `EnumMemberId`,
  `NetAssignId`, `DelayId`); child lists are `List<T>` ranges into one
  pool per element type (`Ast::list`). Names are `Symbol`s of the file's
  interner. Choices made for elaboration: ANSI ports have direction and
  type *already inherited* from the previous port (1364-2005 §12.3.4);
  `Port::var`/`PortDecl::var` follow 1800-2017 §23.2.2.3 (net unless
  `var`, or an output with a data type); compound assignments keep their
  operator (`AssignOp`); unsized decimals are `Number { based: false }`
  (32-bit signed); literal sizes are checked to 1..=2²⁴ and digits against
  the base; parentheses leave no node; `t'(e)` casts keep the target as
  an expression (`CastTarget::Expr`) because `W'(x)` and `my_t'(x)` are
  only distinguishable during elaboration; hierarchical names are
  `Member` chains.
* **Diagnostics and recovery.** Codes `V0001` (lexical), `V01xx`
  (preprocessor), `V02xx` (syntax, labels, literals), `V0301`
  (skipped, warning), `V0302` (unsupported), `V0303` (limits), `V0401`
  (I/O). Statement-level recovery skips to after the next `;` or to a
  block end / process keyword, item-level recovery to the next `;` or
  item keyword, ignoring bracket depth (a missing `)` must not swallow
  the rest of the file). Missing `end`/`endcase`/`endgenerate`/
  `endmodule` close their construct with an error that also labels the
  opening keyword. At most 200 errors per file are reported.
* **Constructs outside the synthesizable subset.** Parsed into the AST:
  delays (`#d`, `#(r, f, z)`, intra-assignment `a = #d b`, `repeat (n)
  @(…)`), `wait`, `fork`/`join*`, `forever`, `disable`, event triggers,
  `force`/`release`/procedural `assign`, system tasks and functions,
  immediate assertions, `assert property (expr)` (clocking event
  dropped), `defparam`, gate and switch primitives, attributes on
  modules, items, statements and ports (attributes on operators are
  accepted and dropped). Skipped with warning `V0301`: `specify`
  blocks, user-defined primitives (body skipped, `ItemKind::Primitive`
  kept), `wait fork`. Drive and charge strengths are accepted and
  dropped. Errors `V0302`: `struct`/`union`, assignment patterns `'{…}`,
  dynamic/queue/associative arrays, package scopes `::`, type
  parameters, nested modules, enum name ranges.
* **Incremental query.** Inputs `SourceText` (`FileId` → name, text),
  `Options` (`()` → `PreprocessOptions`), `IncludeLookup` ((name,
  including file) → `Option<FileId>`); query `ParseFile` (`FileId` →
  `Arc<ParsedFile>`). The query is pure: lookups it cannot answer are
  listed in `ParsedFile::missing_includes`; `Workspace::parse` resolves
  them on disk (including file's directory, then include dirs), sets the
  inputs and asks again. `SourceMap` is append-only, so a changed file
  gets a new `FileId` (old spans stay renderable); include lookups that
  pointed to the old id are re-pointed, which invalidates exactly the
  includers. Macros do not leak between files (each file is its own
  compilation unit; shared macros go through `PreprocessOptions::defines`
  or `` `include ``).

**Measurements** (4 vCPU Xeon 2.3 GHz, release, criterion
`cargo bench -p eda-frontend --bench frontend`): picorv32.v
(94.7 KB, 3 049 lines, 8 modules) lexes, preprocesses and parses in
**2.24 ms**; the checked-in 396-line excerpt in 0.25 ms. Corpus:
picorv32 (4 files) and yosys `tests/simple` (102 `.v`/`.sv` files):
106 of 106 parse without errors (warnings only for `specify` in
`specify.v`).

**Consequences.** B3 elaborates from `SourceUnit`s: modules with
inherited ANSI port attributes, parameter declarations from the header
as ordinary `Decl` items, generate constructs as items, statements with
explicit operators. The `Workspace` query layer is the place to add
`Elaborate` queries on top of `ParseFile`. Supporting `struct` packed
types, assignment patterns or packages means extending `data_type` and
the expression automaton; nothing in the architecture assumes their
absence.
