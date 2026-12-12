# HANDOFF-B — texts for track A to merge (track B, milestone B1)

Each section below is ready to paste into the file it names. Source of
truth for decisions: `docs/adr/ADR-030-liberty.md`; status and numbers:
`docs/parallel/STATUS-B.md`.

## README.md

Crate table row:

```markdown
| `eda-liberty` | Liberty (`.lib`) reader: hand-written iterative lexer/parser with spans, units normalised to ps/fF/mW/V/µm², cells, pins, Boolean functions, NLDM delay/transition/constraint and internal-power tables (bilinear lookup with extrapolation), flip-flops, latches, clock gates, tri-state outputs |
```

Benchmark section (after the eda-map sections):

```markdown
### eda-liberty: reading sky130_fd_sc_hd (`cargo bench -p eda-liberty --bench liberty`)

sky130_fd_sc_hd typical corner (`sky130_fd_sc_hd__tt_025C_1v80.lib` from
OpenROAD-flow-scripts `122fe36e`, 12.8 MB, 428 cells; path in env
`SKY130_HD_LIB`), lexing + parsing + semantic layer, 4 vCPU Xeon 2.3 GHz:

| Reader | Time | Cells |
|---|---|---|
| `eda_liberty::parse_liberty` | **38.9 ms** | 428 parsed; 324 single-output combinational, 10 multi-output, 45 flip-flops, 18 latches, 6 clock gates, 13 tri-state, 12 without function |
| ABC `read_lib` | 130 ms | 334 kept (single-output view of combinational cells); skips 63 sequential, 13 tri-state, 18 without function |

The checked-in excerpt (16 cells, `crates/eda-liberty/tests/data`, SkyWater
PDK, Apache-2.0) parses in 1.19 ms.
```

## HANDOFF.md

§2 file tree, add:

```
crates/eda-liberty/src/{lib,error,syntax,expr,lut,model,semantic}.rs
crates/eda-liberty/tests/{sky130,errors,props,semantic}.rs  tests/data/{sky130_fd_sc_hd_excerpt.lib,LICENSE,NOTICE}
crates/eda-liberty/benches/liberty.rs   fuzz/fuzz_targets/liberty.rs
```

§3 Public API, new block:

```markdown
### eda-liberty
```rust
pub fn parse_liberty(text: &str, file: FileId) -> Result<Library, LibertyError>;
pub struct Library { pub name, pub cells: IndexVec<CellId, Cell>, pub nom_voltage: Volt, pub nom_temperature: f64, pub nom_process: f64,
                     pub units: LibraryUnits, pub default_max_transition: Option<Ps> }   // cell(name), combinational(), name_map()
pub struct Cell { pub name, pub area /* µm² */, pub dont_use, pub pins: Vec<Pin> /* inputs first */, pub leakage: Mw, pub sequential: Option<Sequential>,
                  pub state_vars, pub leakage_states: Vec<LeakageState>, pub footprint, pub clock_gating }  // num_inputs, pin, outputs, is_tri_state, is_combinational
pub struct Pin { pub name, pub direction: PinDirection{Input,Output,Inout,Internal}, pub capacitance: Ff, pub max_capacitance: Option<Ff>,
                 pub function: Option<BoolExpr> /* over inputs */, pub timing: Vec<TimingArc>, pub state_function, pub three_state: Option<BoolExpr>,
                 pub rise_capacitance, pub fall_capacitance: Option<Ff>, pub max_transition: Option<Ps>, pub is_clock: bool, pub internal_power: Vec<InternalPower> }
pub enum BoolExpr { Const(bool), Pin(u32), Not(Box<_>), And(Vec<_>), Or(Vec<_>), Xor(Vec<_>) }
  // truth_table(n) -> TruthTable, try_truth_table, parse(text, resolve) -> Result<_, ExprError>, eval, support, depth, as_literal, to_liberty; MAX_EXPR_DEPTH = 256
pub struct TimingArc { pub related_pin: u32, pub sense: TimingSense{Positive,Negative,NonUnate}, pub kind: TimingType /* all Liberty timing_types */,
                       pub cell_rise, cell_fall, rise_transition, fall_transition, rise_constraint, fall_constraint: Option<Lut>,
                       pub related_output_pin: Option<u32>, pub when: Option<BoolExpr> }
pub struct Lut { pub index_1 /* slew ps */, pub index_2 /* load fF | constrained slew ps */, pub values /* row-major; ps or fJ */, pub variables: [TableVariable; 2] }
  // lookup(slew: Ps, load: Ff) -> Ps, lookup_constraint(related: Ps, constrained: Ps) -> Ps, interpolate(x1, x2) -> f64, scalar(v)
pub struct Sequential { pub clock_pin, data_pin, output_pin: u32, pub edge: ClockEdge, pub reset, set: Option<(u32, bool)>, pub kind: SequentialKind{FlipFlop,Latch,Statetable},
                        pub state: Option<u32>, pub inverted_output_pin: Option<u32>, pub next_state, clocked_on, clear, preset: Option<BoolExpr>,
                        pub clear_preset_var1/2: Option<ClearPresetValue>, pub statetable: Option<Statetable> }
pub struct LibraryUnits; pub struct LeakageState { when, power: Mw }; pub struct InternalPower { related_pin, when, rise_power, fall_power, power };
pub enum LibertyError { Syntax, UnexpectedEof, Unit, UnknownPin, Expression, Number, Semantic, Unsupported, TooLarge }  // span(), code(), to_diagnostic(file)
```
```

§4 Invariants, new bullet:

```markdown
* **Liberty.** `parse_liberty` never panics and never recurses over the
  input's nesting (flat SoA syntax tree; shunting-yard expressions with a
  height limit of 256). All values are normalised at parse time: ps, fF,
  mW, V, fJ (internal power), area as written (µm²). `Cell::pins` lists
  inputs first in declaration order, then the other pins; `pg_pin` and
  `test_cell` pins are not pins. `Pin::function` is over input indices and
  set only for functions of inputs; other expressions use cell variables
  (`i < pins.len()` = pin, `pins.len() + k` = state variable `k`).
  `Lut` is normalised so `index_1` is the related-pin transition and
  `index_2` the load (or constrained transition); `lookup` is exact on
  grid points, bilinear inside, linear extrapolation outside.
  `related_pin : "A B"` gives one arc per pin. Every error carries a span.
  Liberty expression precedence is `!`/`'` > `^` > AND > OR (unlike
  genlib).
```

§5 ADR registry row:

```markdown
| 030 | `eda-liberty`: hand-written iterative lexer/parser (flat SoA tree, spans), semantic model normalised to ps/fF/mW at parse time, Liberty precedence, cell variables for state expressions, transposed NLDM tables, explicit `Unsupported` for buses/banks/3-D tables |
```

§6 dependencies: no new entries. §7: add the eda-liberty test count (23)
and the parse time (38.9 ms for sky130 hd).

## docs/algorithms.md

```markdown
## eda-liberty

`n` = bytes of the Liberty text.

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Byte-class lexer (words, strings, comments, `\` continuations) and iterative group/attribute parser into a flat SoA tree | `O(n)` | `O(n)` | Liberty Reference Manual, "Library Description Syntax" | `syntax` |
| Boolean expressions by shunting-yard with implicit AND (juxtaposition) and postfix `'`; precedence `!`/`'` > `^` > AND > OR; height limit | `O(len)` | `O(len)` | Liberty Reference Manual, "function" attribute; Dijkstra 1961; OpenSTA `LibertyExprParse.yy` | `expr` |
| Truth tables / evaluation of `BoolExpr` by iterative post-order over word vectors | `O(size · 2^max(0,k−6))` | `O(depth · 2^max(0,k−6))` | — | `expr` |
| Unit normalisation, template resolution, table transposition, pin reordering, sense from unateness | `O(n + cells · pins²)` | `O(n)` | Liberty Reference Manual, "library group", "lu_table_template" | `semantic` |
| NLDM lookup: bilinear interpolation, linear extrapolation from the boundary segment, exact on grid points | `O(log |index_1| + log |index_2|)` | `O(1)` | Liberty User Guide, "Nonlinear Delay Model" | `lut` |
```

## docs/api-contracts.md

```markdown
## eda-liberty — implemented (track B, milestone B1)

Contract of `docs/parallel-plan.md` §2, kept exactly; additions and
normalisation rules in ADR-030.

* `parse_liberty(text, file) -> Result<Library, LibertyError>`: whole
  library or one error with a span; no panics; O(n).
* Units: every time ps, capacitance fF, power mW, voltage V, internal
  power energy fJ, area µm² (as written), whatever the `*_unit`
  attributes are (`Library::units` records the factors).
* `Library::combinational()`: cells that are not `dont_use`, have no state
  group, exactly one `Output` and no `Inout` pin, and whose output has a
  `function` and no `three_state`; declaration order.
* `Cell::pins`: inputs first (declaration order), then the rest.
  `Pin::function` is over input-pin indices; `BoolExpr::truth_table(n)`
  with `n = Cell::num_inputs()` is the cell function (variables `≥ n` read
  as 0; panics only for `n > 16`).
* `Lut::lookup(slew, load)`: `index_1` slew (ps), `index_2` load (fF),
  bilinear, linear extrapolation outside, exact on grid points; empty
  index = independent of that variable. Constraint tables:
  `lookup_constraint(related, constrained)`.
* `Sequential`: §2 summary fields plus the full Liberty expressions over
  cell variables (`pins.len() + k` = `Cell::state_vars[k]`).
* `LibertyError::to_diagnostic(file)`: primary label at the error span.
```

## docs/adr/README.md

```markdown
| [030](ADR-030-liberty.md) | eda-liberty: hand-written Liberty reader with a normalised semantic model | Accepted |
```

## .github/workflows/ci.yml

Fuzz smoke matrix: add `liberty`:

```yaml
        target: [aiger_ascii, aiger_binary, blif, dimacs_solve, drat_parse, genlib, liberty]
```

(`fuzz/Cargo.toml` already has the `[[bin]] liberty` entry and the
`eda-liberty` path dependency.)

---

# HANDOFF-B — part B2 (`eda-frontend` core: preprocessor, lexer, parser, AST)

Source of truth: `docs/adr/ADR-031-verilog-frontend.md`; status and
numbers: `docs/parallel/STATUS-B.md` (section B2).

## README.md (B2)

Crate table row:

```markdown
| `eda-frontend` | Verilog-2005 + SystemVerilog-subset front end (B2: core): token-level preprocessor (macros with arguments/defaults, pasting, `ifdef`, `include`), lexer, explicit-stack parser (no recursion on any nesting), flat AST with spans, error recovery, incremental per-file parsing through `eda-query` |
```

Benchmark section:

```markdown
### eda-frontend: parsing picorv32 (`PICORV32_V=<path> cargo bench -p eda-frontend --bench frontend`)

picorv32.v (github.com/YosysHQ/picorv32 `ef203c2b`, 94.7 KB, 3,049
lines, 8 modules), preprocessing + lexing + parsing, 4 vCPU Xeon 2.3 GHz:
**2.24 ms**. The checked-in excerpt (396 lines, ISC) parses in 0.25 ms.
Corpus: picorv32 (4 files) and yosys `tests/simple` (102 `.v`/`.sv`
files) — 106/106 parse without errors.
```

## HANDOFF.md (B2)

§2 file tree, add:

```
crates/eda-frontend/src/{lib,token,lexer,preproc,diag,ast,print,query}.rs  src/parser/{mod,expr,stmt,decl,item}.rs
crates/eda-frontend/tests/{constructs,preproc,errors,props,corpus,query}.rs
crates/eda-frontend/tests/data/{counter.v,gen.v,alu.sv,legacy.v,inc/defs.vh,picorv32_excerpt.v,LICENSE.picorv32}
crates/eda-frontend/benches/frontend.rs  examples/parse_corpus.rs   fuzz/fuzz_targets/verilog.rs
```

§3 Public API, new block:

````markdown
### eda-frontend (B2: parse; elaboration API of §2 follows in B3)
```rust
pub struct PreprocessOptions { pub defines: Vec<(String, String)>, pub include_dirs: Vec<PathBuf>, pub language: Option<Language> }
pub fn parse_text(sources: &mut SourceMap, name: &str, text: &str, opts: &PreprocessOptions) -> (SourceUnit, Diagnostics);
pub fn parse_file(sources: &mut SourceMap, path: &Path, opts: &PreprocessOptions) -> (Option<SourceUnit>, Diagnostics); // None: unreadable
pub fn parse_source(file: FileId, name: &str, text: &str, opts, resolver: &mut dyn IncludeResolver) -> ParsedFile;
pub trait IncludeResolver { fn resolve(&mut self, name: &str, from: FileId) -> Option<(FileId, Arc<str>)>; }  // NoIncludes, FsIncludeResolver
pub struct ParsedFile { pub unit: SourceUnit, pub diagnostics: Vec<Diagnostic>, pub expansions: Vec<Expansion>, pub includes: Vec<FileId>, pub missing_includes }
pub struct Expansion { pub name: Symbol, pub call_site: Span, pub definition: Span, pub parent: u32 }
pub struct DirectiveState { pub default_nettype: DefaultNettype, pub timescale: Option<Symbol>, pub celldefine: bool, pub unconnected_drive: Option<bool> }
pub enum Language { Verilog2005, SystemVerilog }   // from_file_name: .sv/.svh = SV
pub struct Token { pub kind: TokenKind, pub text: Symbol, pub span: Span /* physical */, pub site: Span /* call site */, pub expansion: u32, pub flags: u8 }
pub enum FrontendError { Io { path, source }, Query(QueryError) }   // to_diagnostic()
// incremental (eda_query): inputs SourceText(FileId→SourceInput{name,text}), Options(()→Arc<PreprocessOptions>), IncludeLookup((String, FileId)→Option<FileId>); query ParseFile(FileId→Arc<ParsedFile>)
pub struct Workspace;  // new(opts), set_options, set_file(path, text) -> FileId (new id on change), load(path), file_id(path), parse(file) -> Result<Arc<ParsedFile>, FrontendError>, sources(), stats()
pub mod ast {  // flat arenas, typed u32 ids, List<T> ranges (Ast::list / push_list), names: Names (Interner with content Eq)
  SourceUnit { ast: Ast, items: List<ItemId>, file, language }  // modules(), module(name)
  Ast { exprs, stmts, items, modules, types, dims, decls, ports, conns, insts, case_items, gen_arms, attrs, events, timings, enum_members, net_assigns, delays }
  ExprKind { Ident, Number(Number{size,signed,base,based,digits}), UnbasedUnsized, Real, Str, Unary, Binary, Cond, Concat, Replicate, Index, Slice{kind: Range|PlusUp|MinusDown},
             Member, Call, SysCall, Cast{target: Expr|Type|Signed|Unsigned}, MinTypMax, Empty }
  StmtKind { Null, Block{par,label,stmts}, Decl, Assign{op,nonblocking,lhs,rhs,timing}, IncDec, If{qualifier}, Case{kind: Case|Casez|Casex, items}, For, While, DoWhile, Repeat,
             Forever, Timed{timing,body}, Wait, Trigger, Expr, Disable, Return, Break, Continue, ProcAssign, Assert }
  ItemKind { Module, Primitive, Decl(Decl{kind: Net|Var|Param|Localparam|Specparam|Genvar, ty, names, delay}), PortDecl, Typedef, ContAssign, Always{kind: Always|Comb|Ff|Latch},
             Initial, Final, Function(Subroutine), Task(Subroutine), Instance{module,params,instances}, Gate, Defparam, Generate, GenBlock, GenIf, GenCase, GenFor, Specify, Assertion }
  Module { kind, name, params: List<ItemId>, ports: List<PortId>, ansi, items, directives: DirectiveState, attrs, end_label, span }
  Port { dir, net, var, ty, name, dims, default, expr, attrs, span }  // ANSI: direction/type inherited; non-ANSI: name and/or expr
  DataType { kind: TypeKind{Implicit, Reg, Logic, Bit, Integer, Int, Shortint, Longint, Byte, Time, Real, Shortreal, Realtime, String, Event, Void, Named, Enum{base, members}}, signing, packed }
}
pub mod print { pub fn expr_to_string(ast: &Ast, e: ExprId) -> String; }   // fully parenthesised; parse ∘ print is the identity on trees
pub mod diag::code { LEX V0001, PP_* V0101–V0108, SYNTAX V0201, LABEL V0202, LITERAL V0203, SKIPPED V0301, UNSUPPORTED V0302, LIMIT V0303, IO V0401 }
pub const MAX_ERRORS = 200, MAX_EXPANSION_DEPTH = 256, MAX_INCLUDE_DEPTH = 32, MAX_EXPANSIONS = 2^20, MAX_TOKENS = 2^22;
```
````

§4 Invariants, new bullet:

```markdown
* **Verilog front end.** Never panics; nothing recurses over input
  nesting (preprocessor source stack, explicit-stack automata for
  expressions, statements and items, iterative printer, `Box`-free AST),
  so 100 k-deep nesting parses on a 2 MiB stack. Every token keeps its
  physical `span` and its call-site `site`; AST spans are sites (always in
  the compiled file or an include). Diagnostics have a code and a primary
  span; macro tokens add labels at the body and the `define`. Recovery at
  statement and item level; ≤ 200 errors per file. Operator precedence is
  1364-2005 Table 5-4 (binary left-associative, `?:` right). ANSI ports
  carry inherited direction/type; `var` follows 1800-2017 §23.2.2.3. SV
  keywords only in `.sv`/`.svh` (or `language`). Per-file compilation
  units (macros do not leak between files). `Workspace::parse` of an
  unchanged file is a memo hit; a changed file gets a new `FileId`.
```

§5 ADR registry row:

```markdown
| 031 | `eda-frontend` core: token-level preprocessor with physical/call-site spans and expansion records, recursion check through the expansion chain and size limits; explicit-stack automata for expressions (1364-2005 precedence), statements and generate items; flat `u32`-id AST; recovery at statement/item level; `ParseFile` query with include lookups as inputs |
```

§6 dependencies: no new entries (eda-core, eda-query, thiserror; dev
proptest, criterion). §7: eda-frontend 48 tests (workspace 372); parse
time picorv32 2.24 ms; corpus 106/106. §1/§8: B2 done, B3 (elaboration
to `eda_ir`, `read_verilog`, `Design`) next.

## docs/algorithms.md (B2)

```markdown
## eda-frontend

`n` = bytes of the source, `t` = preprocessed tokens, `d` = macro expansion depth.

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Byte-level lexer (longest-match punctuation, based/real literals, escaped and system identifiers, attributes, directives) | `O(n)` | `O(n)` | IEEE 1364-2005 §3, IEEE 1800-2017 §5 | `lexer` |
| Token-level preprocessor over a source stack: `define` with arguments/defaults, substitution + rescan, pasting, stringification, conditional stack, includes; recursion check along the expansion chain | `O(t · d)` | `O(t)` | IEEE 1364-2005 §19, IEEE 1800-2017 §22 | `preproc` |
| Expressions: operator-precedence parsing with explicit operator and bracket frames | `O(tokens)` | `O(nesting)` heap | IEEE 1364-2005 §5, Table 5-4; Dijkstra 1961 | `parser/expr` |
| Statements and module/generate items: push-down automata (head / reduce over frame stacks) with statement- and item-level error recovery | `O(tokens)` | `O(nesting)` heap | IEEE 1364-2005 A.1–A.6, IEEE 1800-2017 A.1–A.6 | `parser/stmt`, `parser/item` |
| Incremental per-file parse: red-green memo with include lookups as inputs | hit `O(1)` | `O(files)` | ADR-009 | `query` |
```

## docs/api-contracts.md (B2)

```markdown
## eda-frontend — B2 implemented (track B): parsing

The elaboration contract of `docs/parallel-plan.md` §2 (`read_verilog`,
`Design`, `FrontendOptions`) is delivered in B3 on top of this API
(ADR-031).

* `parse_text(sources, name, text, opts) -> (SourceUnit, Diagnostics)`,
  `parse_file(sources, path, opts) -> (Option<SourceUnit>, Diagnostics)`
  (`None` only if the file cannot be read): never panic; diagnostics in
  discovery order; includes searched in the including file's directory,
  then `include_dirs`, and registered in `sources`.
* `SourceUnit`: every module of the file, also after errors (recovery);
  AST spans are call sites; `Module::directives` is the directive state at
  `module`; ANSI ports have inherited direction/type filled in.
* Languages: Verilog-2005; SystemVerilog subset listed in ADR-031
  (`.sv`/`.svh` or `PreprocessOptions::language`). Unsupported SV
  constructs are errors `V0302`; `specify` and UDPs are skipped with
  warning `V0301`.
* `Workspace`: `set_file` returns a new `FileId` when the text changes;
  `parse(file)` re-executes only if the text, the options or an include
  (resolution or text) changed (`stats().executions` counts runs).
* `print::expr_to_string`: fully parenthesised Verilog that parses back
  to the same tree.
```

## docs/adr/README.md (B2)

```markdown
| [031](ADR-031-verilog-frontend.md) | eda-frontend: token-level preprocessor, explicit-stack parser, flat AST | Accepted |
```

## .github/workflows/ci.yml (B2)

Fuzz smoke matrix: add `verilog`:

```yaml
        target: [aiger_ascii, aiger_binary, blif, dimacs_solve, drat_parse, genlib, liberty, verilog]
```

(`fuzz/Cargo.toml` already has the `[[bin]] verilog` entry and the
`eda-frontend` path dependency.)
