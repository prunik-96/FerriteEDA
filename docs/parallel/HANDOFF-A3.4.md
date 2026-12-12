# HANDOFF A3.4 — Liberty libraries and NLDM timing in `eda_map::cell`

Branch `claude/a3-4-sky130`; status, numbers and conventions:
`docs/parallel/STATUS-A3.4.md`; decision record:
`docs/adr/ADR-021-liberty-mapping.md`. Texts below are for the shared
documents (the coordinator owns them). No change to `ci.yml` is needed
(the full-library test reads `SKY130_HD_LIB` and skips when it is unset).

## 1. README section (after "eda-map: standard-cell mapping")

### eda-map: sky130 mapping with NLDM timing (`--example epfl_cell --liberty`)

`eda_map::cell::from_liberty` turns an `eda_liberty::Library` into the
mapper's library exactly as ABC's `read_lib` does: single-output
combinational cells with their Liberty names, pin order and functions;
by default ABC's unit-delay library (every cell, pin delay 1); with
`--gain 250` (ABC `read_lib -G 250`, the library ABC's `map` always
derives) one gate per function class with delays from the NLDM tables
(linear model at slew `index_1[n/3]` of the inverter and a load of 250 %
of the pin capacitance) — all 82 gates equal ABC's `dump_genlib`.
`nldm_timing` times a mapped netlist with ABC `stime` conventions;
ABC's `topo; stime` on our mapped BLIFs reproduces our delay and area on
all designs. sky130_fd_sc_hd tt 025C 1v80 (ORFS 122fe36e), 15 EPFL
designs, ABC `ff1075f`, area µm² / NLDM delay ps (sums); every result is
proven equivalent with `eda_verify::cec` and ABC's `cec`.

| Flow (`-G 250` library) | Area | NLDM delay |
|---|---:|---:|
| ABC `&nf` | 341,592.6 | 146,018.4 |
| ABC `&nf -p` | 340,673.0 | 146,165.4 |
| ABC `map` | 342,606.1 | 145,515.9 |
| ABC `amap` | 292,671.9 | 208,726.4 |
| ours, default | 345,642.7 | 142,240.4 |
| ours, `--relax 0.5` | 342,200.7 | 141,551.6 |
| ours, `--supergates --relax 2` | **325,846.3** | **135,708.5** |
| ours, `--area` | 286,957.7 | 226,864.1 |
| ABC `&dch; &nf` | 335,654.4 | 121,114.8 |
| ABC `dch; map` | 327,923.2 | 119,115.5 |
| ours, `--dch` | **325,704.9** | **114,911.1** |

With the default unit-delay library (ABC `read_lib` without `-G`):
ours 278,255.6 / 275,163.0, ABC `&nf` 279,513.1 / 253,207.9; with
choices ours 262,749.5 / 182,722.1, ABC `&dch; &nf` 268,555.1 /
196,012.5. Against `&nf`: with the NLDM-derived library our default is
2.6 % faster at +1.2 % area, and with supergates or choices below `&nf`
in both; with unit delays our area is 0.4 % smaller but the NLDM delay
8.7 % larger (unit delays do not model real delay; level-equal choices
break differently). The mapping is load-independent in both tools (no
sizing or buffering). Mapping time 3.8 s for the 15 designs; matcher
179,256 variants in ~30 ms.

## 2. HANDOFF.md §2 file tree (eda-map additions)

```
crates/eda-map/src/cell/liberty.rs   Liberty → mapper library, NLDM-derived delays (ADR-021)
crates/eda-map/src/cell/nldm.rs      NLDM static timing of a CellNetlist (ABC stime conventions)
crates/eda-map/tests/cell_liberty.rs adapter, derived delays, STA vs hand computation; SKY130_HD_LIB test
```

## 3. HANDOFF.md §3 public API lines

```rust
// eda_map::cell — Liberty (A3.4)
pub struct DeriveOptions { slew: Option<f64> /*None = ABC*/, gain: f64 /*0 = ABC unit delay; 250 = read_lib -G 250*/, classes: bool /*true*/ }
pub fn from_liberty(&eda_liberty::Library, &DeriveOptions) -> Result<LibertyCells, CellDefError>;
pub struct LibertyCells { library: Library, sources: IndexVec<CellId, Option<CellSource>>, slew, gain, skipped: SkipCounts }
pub struct CellSource { cell, inputs: Vec<u32>, output: u32, class: Vec<eda_liberty::CellId>, caps, merged: Vec<PinTiming>, arcs: Vec<Vec<PinTiming>> }
pub struct PinTiming { sense, cell_rise, cell_fall, rise_transition, fall_transition: Lut }   // from_arc, merge (ABC worst case), propagate
pub fn expr_from_liberty(&BoolExpr, num_vars) -> Option<Expr>;   pub const CONST0_NAME / CONST1_NAME ("_const0_"/"_const1_")
pub struct StaOptions { input_slew: 0.0, output_load: 0.0, wire_load: Option<WireLoad>, merge_arcs: true }   pub struct WireLoad { capacitance, slope, fanout_length }
pub fn nldm_timing(&CellNetlist, &LibertyCells, &StaOptions) -> Result<NldmTiming, StaError>;
pub struct NldmTiming { arrival, slew, load: Vec<[f64; 2]>, delay, critical_output }   // critical_path(net, cells, opts)
```

## 4. HANDOFF.md §4 invariants

* **Liberty mapping.** `from_liberty` keeps Liberty cell names, pin names
  and input order; functions come from `BoolExpr` (never genlib text);
  multi-output, `dont_use`, sequential, tri-state, >6-input and 0-input
  cells are skipped and counted; constants are ABC's `_const0_`/`_const1_`
  (area 0). Derivation = ABC `read_lib` (unit delay by default, `-G`
  NLDM-derived per function class), equal to ABC's genlib. `nldm_timing`
  follows ABC `stime` conventions (merged worst-case arc per input, PI
  slew 0, PO load 0, no wire load; ADR-021) and equals ABC's `stime` on
  our BLIFs; ps, fF, µm².

## 5. HANDOFF.md §5 ADR row / docs/adr/README.md row

| ADR-021 | eda-map: Liberty libraries, NLDM-derived delays and NLDM timing | accepted |

## 6. docs/algorithms.md rows (section "eda-map — cell mapping")

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Liberty → mapper library: unit delays, or function classes with linear-model delays from NLDM at a reference slew and gain-based load; worst-case arc merging | `O(cells · (pins + arcs · table))` | `O(cells · tables)` | ABC `Abc_SclProduceGenlibStrSimple`, `Abc_SclDeriveGenlib`, `Scl_LibertyComputeWorstCase` | `cell::liberty` |
| NLDM static timing: pin-cap and wire loads, slew/arrival propagation by unateness, bilinear tables | `O(cells + Σ fanins · arcs · log table)` | `O(cells)` | Liberty User Guide (NLDM); ABC `stime` (`sclSize.c`, `sclLoad.c`) | `cell::nldm` |

## 7. docs/api-contracts.md text (section "eda-map — cell mapping", add)

* `from_liberty(&lib, &opts)` builds the mapper library from an
  `eda_liberty::Library` (ADR-021): single-output combinational cells
  with 1–6 inputs and an arc from every input; Liberty names and input
  order; ABC's unit-delay library by default, or with `gain > 0` one cell
  per function class with ABC's derived delays; pseudo constants
  `_const0_`/`_const1_`; `skipped` counts every cell left out. It fails
  only on a negative or non-finite derived number.
* `nldm_timing(&net, &cells, &opts)` requires `net` to use the cells of
  `cells.library`; it returns `StaError` (never panics) on unknown cells
  or shapes. Conventions: ADR-021 (ABC `stime`): merged worst-case arc
  per input unless `merge_arcs` is off, PI arrival 0 / slew `input_slew`,
  PO load `output_load`, optional wire load.
