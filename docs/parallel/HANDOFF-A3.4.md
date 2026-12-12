# HANDOFF A3.4 — Liberty libraries and NLDM timing in `eda_map::cell`

Branch `claude/a3-4-sky130`; status, numbers and conventions:
`docs/parallel/STATUS-A3.4.md`; decision record:
`docs/adr/ADR-021-liberty-mapping.md`. Texts below are for the shared
documents (the coordinator owns them). No change to `ci.yml` is needed
(the full-library test reads `SKY130_HD_LIB` and skips when it is unset).

## 1. README section (after "eda-map: standard-cell mapping")

### eda-map: sky130 mapping with NLDM timing (`--example epfl_cell --liberty`)

`eda_map::cell::from_liberty` turns an `eda_liberty::Library` into the
mapper's library: single-output combinational cells with their Liberty
names, pin order and functions, one cell per function class (smallest
area) with load-independent pin delays derived from the NLDM tables as
ABC's `read_lib` does (input slew `index_1[n/3]` of the smallest
inverter, load 250 % of the cell's input capacitance, mean of rise and
fall, class average). `nldm_timing` times a mapped netlist with the NLDM
tables under ABC `stime` conventions (pin-cap loads, slews by unateness,
PI slew 0, PO load 0, optional wire load). On sky130_fd_sc_hd (tt 025C
1v80; 324 combinational cells → 80 classes; matcher 179k variants in
~30 ms) all 15 EPFL designs map in 3.9 s and are proven equivalent with
`eda_verify::cec`; the mapped BLIF names sky130 cells and pins.

| Flow (15 EPFL designs) | Area (µm²) | NLDM delay (ps) |
|---|---:|---:|
| ours, default | 365,184.0 | 162,516.4 |
| ours, `--no-perm` | 355,450.9 | 157,048.4 |
| ours, `--relax 5` | 344,995.9 | 159,488.1 |
| ours, `--area` | 282,267.0 | 227,213.5 |
| ours, `--supergates` | 367,540.0 | 144,966.9 |
| ours, `--dch` | 344,606.8 | 119,032.3 |
| ours, `--all-cells` | 377,339.4 | 143,073.4 |
| ABC `ff1075f` flows (`read_lib; …; topo; stime`) | (to be filled) | |

(The ABC rows come from `epfl_cell --liberty LIB --abc PATH/abc`, which
runs `&nf`, `&nf -p`, `map`, `amap` (and with `--dch` `&dch; &nf`) and
`read_blif; topo; stime; cec -n` on our BLIFs.)

## 2. HANDOFF.md §2 file tree (eda-map additions)

```
crates/eda-map/src/cell/liberty.rs   Liberty → mapper library, NLDM-derived delays (ADR-021)
crates/eda-map/src/cell/nldm.rs      NLDM static timing of a CellNetlist (ABC stime conventions)
crates/eda-map/tests/cell_liberty.rs adapter, derived delays, STA vs hand computation; SKY130_HD_LIB test
```

## 3. HANDOFF.md §3 public API lines

```rust
// eda_map::cell — Liberty (A3.4)
pub struct DeriveOptions { slew: Option<f64> /*None = ABC*/, gain: f64 /*250*/, classes: bool /*true*/ }
pub fn from_liberty(&eda_liberty::Library, &DeriveOptions) -> Result<LibertyCells, CellDefError>;
pub struct LibertyCells { library: Library, sources: IndexVec<CellId, Option<CellSource>>, slew, gain, skipped: SkipCounts }
pub struct CellSource { cell: eda_liberty::CellId, inputs: Vec<u32>, output: u32, class: Vec<eda_liberty::CellId> }
pub fn expr_from_liberty(&BoolExpr, num_vars) -> Option<Expr>;   pub const CONST0_NAME / CONST1_NAME ("_const0_"/"_const1_")
pub struct StaOptions { input_slew: 0.0, output_load: 0.0, wire_load: Option<WireLoad> }   pub struct WireLoad { capacitance, slope, fanout_length }
pub fn nldm_timing(&CellNetlist, &LibertyCells, &eda_liberty::Library, &StaOptions) -> Result<NldmTiming, StaError>;
pub struct NldmTiming { arrival, slew, load: Vec<[f64; 2]>, delay, critical_output }   // critical_path(net, cells, liberty)
```

## 4. HANDOFF.md §4 invariants

* **Liberty mapping.** `from_liberty` keeps Liberty cell names, pin names
  and input order; functions come from `BoolExpr` (never genlib text);
  multi-output, `dont_use`, sequential, tri-state, >6-input and 0-input
  cells are skipped and counted; constants are ABC's `_const0_`/`_const1_`
  (area 0). Default derivation = ABC `read_lib` defaults. `nldm_timing`
  follows ABC `stime` conventions (ADR-021); ps, fF, µm².

## 5. HANDOFF.md §5 ADR row / docs/adr/README.md row

| ADR-021 | eda-map: Liberty libraries, NLDM-derived delays and NLDM timing | accepted |

## 6. docs/algorithms.md rows (section "eda-map — cell mapping")

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Liberty → mapper library: function classes, load-independent delays from NLDM at a reference slew and gain-based load | `O(cells · (pins + arcs · log table))` | `O(cells)` | ABC `Abc_SclDeriveGenlib` (`sclLibUtil.c`) | `cell::liberty` |
| NLDM static timing: pin-cap and wire loads, slew/arrival propagation by unateness, bilinear tables | `O(cells + Σ fanins · arcs · log table)` | `O(cells)` | Liberty User Guide (NLDM); ABC `stime` (`sclSize.c`, `sclLoad.c`) | `cell::nldm` |

## 7. docs/api-contracts.md text (section "eda-map — cell mapping", add)

* `from_liberty(&lib, &opts)` builds the mapper library from an
  `eda_liberty::Library` (ADR-021): single-output combinational cells
  with 1–6 inputs and an arc from every input; Liberty names and input
  order; one cell per function class by default with ABC's derived
  delays; pseudo constants `_const0_`/`_const1_`; `skipped` counts every
  cell left out. It fails only on a negative or non-finite derived number.
* `nldm_timing(&net, &cells, &liberty, &opts)` requires `net` to use the
  cells of `cells.library` and `liberty` to be the library `cells` was
  derived from; it returns `StaError` (never panics) on unknown cells or
  shapes. Conventions: ADR-021 (ABC `stime`): PI arrival 0 / slew
  `input_slew`, PO load `output_load`, optional wire load.
