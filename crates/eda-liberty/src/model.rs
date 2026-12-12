//! The semantic model of a Liberty library (contract:
//! `docs/parallel-plan.md` §2; additions: ADR-030).

use crate::expr::BoolExpr;
use crate::lut::Lut;
use eda_core::{Ff, IndexVec, Mw, Ps, Volt};
pub use eda_ir::ClockEdge;

eda_core::define_index! {
    /// Index of a cell in [`Library::cells`].
    pub struct CellId;
}

/// Scale factors from the library's `*_unit` attributes to the units of
/// this model (Liberty Reference Manual, "library group": `time_unit`,
/// `capacitive_load_unit`, `leakage_power_unit`, `voltage_unit`,
/// `current_unit`, `pulling_resistance_unit`). Informational: every value
/// in the model is already scaled.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LibraryUnits {
    /// Picoseconds per library time unit.
    pub time_ps: f64,
    /// Femtofarads per library capacitance unit.
    pub capacitance_ff: f64,
    /// Milliwatts per library leakage-power unit.
    pub leakage_mw: f64,
    /// Volts per library voltage unit.
    pub voltage_v: f64,
    /// Milliamperes per library current unit.
    pub current_ma: f64,
    /// Kilo-ohms per library resistance unit.
    pub resistance_kohm: f64,
    /// Femtojoules per internal-power table unit (voltage unit² ×
    /// capacitance unit).
    pub energy_fj: f64,
}

/// A Liberty library.
#[derive(Clone, Debug, PartialEq)]
pub struct Library {
    /// Library name (the argument of the `library` group).
    pub name: String,
    /// Cells in declaration order.
    pub cells: IndexVec<CellId, Cell>,
    /// `nom_voltage`.
    pub nom_voltage: Volt,
    /// `nom_temperature` (°C).
    pub nom_temperature: f64,
    /// `nom_process`.
    pub nom_process: f64,
    /// Unit scale factors used during parsing.
    pub units: LibraryUnits,
    /// `default_max_transition`, if given.
    pub default_max_transition: Option<Ps>,
}

impl Library {
    /// Cell called `name`. O(cells) (linear scan, so that the public
    /// `cells` field can be edited freely; build a map with
    /// [`Self::name_map`] for many lookups).
    #[must_use]
    pub fn cell(&self, name: &str) -> Option<CellId> {
        self.cells
            .iter_enumerated()
            .find(|(_, c)| c.name == name)
            .map(|(id, _)| id)
    }

    /// Map from cell name to id. O(cells).
    #[must_use]
    pub fn name_map(&self) -> eda_core::hash::FxHashMap<&str, CellId> {
        self.cells
            .iter_enumerated()
            .map(|(id, c)| (c.name.as_str(), id))
            .collect()
    }

    /// Cells usable as single-output combinational gates, in declaration
    /// order: see [`Cell::is_combinational`]. O(cells · pins).
    pub fn combinational(&self) -> impl Iterator<Item = CellId> + '_ {
        self.cells
            .iter_enumerated()
            .filter(|(_, c)| c.is_combinational())
            .map(|(id, _)| id)
    }
}

/// Pin direction.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PinDirection {
    /// `direction : input`.
    Input,
    /// `direction : output`.
    Output,
    /// `direction : inout`.
    Inout,
    /// `direction : internal` (statetable nodes).
    Internal,
}

/// A cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    /// Cell name.
    pub name: String,
    /// `area`, µm².
    pub area: f64,
    /// `dont_use : true`.
    pub dont_use: bool,
    /// Pins: inputs first, in declaration order, then the other pins in
    /// declaration order. `pg_pin` groups and the pins of `test_cell`
    /// groups are not pins.
    pub pins: Vec<Pin>,
    /// `cell_leakage_power` (or `default_cell_leakage_power`).
    pub leakage: Mw,
    /// The `ff`, `latch` or `statetable` group, if any.
    pub sequential: Option<Sequential>,
    /// Names of the state variables (the first name of the `ff`/`latch`
    /// group, e.g. `IQ`). The second name (`IQ_N`) denotes the complement
    /// and is resolved to `Not(state)` in expressions. Cell variable
    /// `pins.len() + k` is `state_vars[k]`.
    pub state_vars: Vec<String>,
    /// `leakage_power` groups (state-dependent leakage).
    pub leakage_states: Vec<LeakageState>,
    /// `cell_footprint`.
    pub footprint: Option<String>,
    /// `clock_gating_integrated_cell` (e.g. `latch_posedge`).
    pub clock_gating: Option<String>,
}

impl Cell {
    /// Number of input pins (they are `pins[..num_inputs()]`). O(pins).
    #[must_use]
    pub fn num_inputs(&self) -> u32 {
        self.pins
            .iter()
            .take_while(|p| p.direction == PinDirection::Input)
            .count() as u32
    }

    /// Index of the pin called `name`. O(pins).
    #[must_use]
    pub fn pin(&self, name: &str) -> Option<u32> {
        self.pins
            .iter()
            .position(|p| p.name == name)
            .map(|i| i as u32)
    }

    /// Indices of the output pins (direction `Output`). O(pins).
    pub fn outputs(&self) -> impl Iterator<Item = u32> + '_ {
        self.pins
            .iter()
            .enumerate()
            .filter(|(_, p)| p.direction == PinDirection::Output)
            .map(|(i, _)| i as u32)
    }

    /// Whether some output has a `three_state` condition.
    #[must_use]
    pub fn is_tri_state(&self) -> bool {
        self.pins.iter().any(|p| p.three_state.is_some())
    }

    /// Single-output combinational gate: not `dont_use`, no `sequential`
    /// group, exactly one `Output` pin and no `Inout` pin, that output has
    /// a `function` over the inputs and no `three_state`. Constant cells
    /// (no inputs) qualify; multi-output cells (`fa`, `ha`, `conb`) do not.
    #[must_use]
    pub fn is_combinational(&self) -> bool {
        if self.dont_use || self.sequential.is_some() {
            return false;
        }
        let mut out = None;
        for p in &self.pins {
            match p.direction {
                PinDirection::Output if out.is_none() => out = Some(p),
                PinDirection::Output | PinDirection::Inout => return false,
                _ => {}
            }
        }
        out.is_some_and(|p| p.function.is_some() && p.three_state.is_none())
    }
}

/// A pin.
#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    /// Pin name.
    pub name: String,
    /// Direction.
    pub direction: PinDirection,
    /// `capacitance` (or the library default for the direction).
    pub capacitance: Ff,
    /// `max_capacitance`.
    pub max_capacitance: Option<Ff>,
    /// `function` when it depends on input pins only; over input-pin
    /// indices. Outputs whose function reads a state variable or a
    /// non-input pin have `None` here and the function in
    /// [`Self::state_function`].
    pub function: Option<BoolExpr>,
    /// Arcs ending at this pin (one per related pin).
    pub timing: Vec<TimingArc>,
    /// The function over cell variables when it reads state variables or
    /// non-input pins (`function : "IQ"`), or the Liberty `state_function`
    /// attribute.
    pub state_function: Option<BoolExpr>,
    /// `three_state` over cell variables: the output is high-impedance
    /// while it is true.
    pub three_state: Option<BoolExpr>,
    /// `rise_capacitance`.
    pub rise_capacitance: Option<Ff>,
    /// `fall_capacitance`.
    pub fall_capacitance: Option<Ff>,
    /// `max_transition` (or `default_max_transition` for outputs).
    pub max_transition: Option<Ps>,
    /// `clock : true`.
    pub is_clock: bool,
    /// `internal_power` groups of this pin.
    pub internal_power: Vec<InternalPower>,
}

/// `timing_sense`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TimingSense {
    /// `positive_unate`.
    Positive,
    /// `negative_unate`.
    Negative,
    /// `non_unate`.
    NonUnate,
}

/// `timing_type` (Liberty Reference Manual, "timing group").
#[allow(missing_docs)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TimingType {
    Combinational,
    CombinationalRise,
    CombinationalFall,
    ThreeStateEnable,
    ThreeStateEnableRise,
    ThreeStateEnableFall,
    ThreeStateDisable,
    ThreeStateDisableRise,
    ThreeStateDisableFall,
    RisingEdge,
    FallingEdge,
    Preset,
    Clear,
    SetupRising,
    SetupFalling,
    HoldRising,
    HoldFalling,
    RecoveryRising,
    RecoveryFalling,
    RemovalRising,
    RemovalFalling,
    SkewRising,
    SkewFalling,
    NonSeqSetupRising,
    NonSeqSetupFalling,
    NonSeqHoldRising,
    NonSeqHoldFalling,
    NochangeHighHigh,
    NochangeHighLow,
    NochangeLowHigh,
    NochangeLowLow,
    MinPulseWidth,
    MinimumPeriod,
    MaxClockTreePath,
    MinClockTreePath,
}

impl TimingType {
    /// Parses a Liberty `timing_type` value.
    #[must_use]
    pub fn from_liberty(s: &str) -> Option<Self> {
        Some(match s {
            "combinational" => Self::Combinational,
            "combinational_rise" => Self::CombinationalRise,
            "combinational_fall" => Self::CombinationalFall,
            "three_state_enable" => Self::ThreeStateEnable,
            "three_state_enable_rise" => Self::ThreeStateEnableRise,
            "three_state_enable_fall" => Self::ThreeStateEnableFall,
            "three_state_disable" => Self::ThreeStateDisable,
            "three_state_disable_rise" => Self::ThreeStateDisableRise,
            "three_state_disable_fall" => Self::ThreeStateDisableFall,
            "rising_edge" => Self::RisingEdge,
            "falling_edge" => Self::FallingEdge,
            "preset" => Self::Preset,
            "clear" => Self::Clear,
            "setup_rising" => Self::SetupRising,
            "setup_falling" => Self::SetupFalling,
            "hold_rising" => Self::HoldRising,
            "hold_falling" => Self::HoldFalling,
            "recovery_rising" => Self::RecoveryRising,
            "recovery_falling" => Self::RecoveryFalling,
            "removal_rising" => Self::RemovalRising,
            "removal_falling" => Self::RemovalFalling,
            "skew_rising" => Self::SkewRising,
            "skew_falling" => Self::SkewFalling,
            "non_seq_setup_rising" => Self::NonSeqSetupRising,
            "non_seq_setup_falling" => Self::NonSeqSetupFalling,
            "non_seq_hold_rising" => Self::NonSeqHoldRising,
            "non_seq_hold_falling" => Self::NonSeqHoldFalling,
            "nochange_high_high" => Self::NochangeHighHigh,
            "nochange_high_low" => Self::NochangeHighLow,
            "nochange_low_high" => Self::NochangeLowHigh,
            "nochange_low_low" => Self::NochangeLowLow,
            "min_pulse_width" => Self::MinPulseWidth,
            "minimum_period" => Self::MinimumPeriod,
            "max_clock_tree_path" => Self::MaxClockTreePath,
            "min_clock_tree_path" => Self::MinClockTreePath,
            _ => return None,
        })
    }

    /// Delay arcs (combinational, three-state, edge, preset/clear): the
    /// arc has `cell_*`/`*_transition` tables rather than constraints.
    #[must_use]
    pub fn is_delay(self) -> bool {
        matches!(
            self,
            Self::Combinational
                | Self::CombinationalRise
                | Self::CombinationalFall
                | Self::ThreeStateEnable
                | Self::ThreeStateEnableRise
                | Self::ThreeStateEnableFall
                | Self::ThreeStateDisable
                | Self::ThreeStateDisableRise
                | Self::ThreeStateDisableFall
                | Self::RisingEdge
                | Self::FallingEdge
                | Self::Preset
                | Self::Clear
        )
    }
}

/// A timing arc from `related_pin` to the pin that holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct TimingArc {
    /// Index of the related (start) pin in [`Cell::pins`].
    pub related_pin: u32,
    /// `timing_sense`; when absent, derived from the function's unateness
    /// in the related pin (non-unate if there is no combinational
    /// function).
    pub sense: TimingSense,
    /// `timing_type` (default `Combinational`).
    pub kind: TimingType,
    /// `cell_rise` delay table (ps).
    pub cell_rise: Option<Lut>,
    /// `cell_fall` delay table (ps).
    pub cell_fall: Option<Lut>,
    /// `rise_transition` table (ps).
    pub rise_transition: Option<Lut>,
    /// `fall_transition` table (ps).
    pub fall_transition: Option<Lut>,
    /// `rise_constraint` (setup/hold/recovery/removal/min pulse width), ps.
    pub rise_constraint: Option<Lut>,
    /// `fall_constraint`, ps.
    pub fall_constraint: Option<Lut>,
    /// `related_output_pin`.
    pub related_output_pin: Option<u32>,
    /// `when` condition over cell variables.
    pub when: Option<BoolExpr>,
}

/// Kind of a sequential element.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SequentialKind {
    /// `ff` group: edge-triggered.
    FlipFlop,
    /// `latch` group: level-sensitive.
    Latch,
    /// `statetable` group (e.g. integrated clock gates); the table is kept
    /// as text in [`Sequential::statetable`].
    Statetable,
}

/// `clear_preset_var1`/`clear_preset_var2`: state when clear and preset
/// are both active.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClearPresetValue {
    /// `L`.
    Low,
    /// `H`.
    High,
    /// `N` (no change).
    NoChange,
    /// `T` (toggle).
    Toggle,
    /// `X` (unknown).
    Unknown,
}

/// A raw `statetable` group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statetable {
    /// Input names (first argument).
    pub inputs: Vec<String>,
    /// Internal node names (second argument).
    pub internal: Vec<String>,
    /// The `table` attribute as written.
    pub table: String,
}

/// A flip-flop, latch or state table.
///
/// The §2 fields summarise the element: `clock_pin` is the pin of
/// `clocked_on` (flip-flop) or `enable` (latch; for a clock gate, the pin
/// marked `clock_gate_clock_pin`), `edge` its active edge (latch: `Rising`
/// = transparent while the enable is high), `data_pin` the data input
/// (the pin marked `nextstate_type : data`, else the literal of
/// `next_state`/`data_in`, else the first input of its support; clock
/// gate: `clock_gate_enable_pin`), `output_pin` the output whose function
/// is the state (clock gate: `clock_gate_out_pin`), `reset`/`set` the pin
/// and active level of `clear`/`preset` when that is a literal. The full
/// expressions (for scan and enable flops such as
/// `(D&DE) | (IQ&!DE)`) are in the added fields, over cell variables.
#[derive(Clone, Debug, PartialEq)]
pub struct Sequential {
    /// Clock or enable pin.
    pub clock_pin: u32,
    /// Data pin.
    pub data_pin: u32,
    /// Output pin carrying the state.
    pub output_pin: u32,
    /// Active edge (latch: active level).
    pub edge: ClockEdge,
    /// `(pin, active level)` of a literal `clear`.
    pub reset: Option<(u32, bool)>,
    /// `(pin, active level)` of a literal `preset`.
    pub set: Option<(u32, bool)>,
    /// Kind of element.
    pub kind: SequentialKind,
    /// Index of the state variable in [`Cell::state_vars`] (flip-flops and
    /// latches).
    pub state: Option<u32>,
    /// Output whose function is the complemented state, if any.
    pub inverted_output_pin: Option<u32>,
    /// `next_state` (flip-flop) or `data_in` (latch).
    pub next_state: Option<BoolExpr>,
    /// `clocked_on` (flip-flop) or `enable` (latch).
    pub clocked_on: Option<BoolExpr>,
    /// `clear`.
    pub clear: Option<BoolExpr>,
    /// `preset`.
    pub preset: Option<BoolExpr>,
    /// `clear_preset_var1`.
    pub clear_preset_var1: Option<ClearPresetValue>,
    /// `clear_preset_var2`.
    pub clear_preset_var2: Option<ClearPresetValue>,
    /// The raw state table (kind `Statetable`).
    pub statetable: Option<Statetable>,
}

/// A `leakage_power` group.
#[derive(Clone, Debug, PartialEq)]
pub struct LeakageState {
    /// `when` over cell variables (`None`: unconditional).
    pub when: Option<BoolExpr>,
    /// `value`.
    pub power: Mw,
}

/// An `internal_power` group (energy tables in fJ, indexed like timing
/// tables: input transition in ps, output load in fF).
#[derive(Clone, Debug, PartialEq)]
pub struct InternalPower {
    /// `related_pin` (`None` for input-pin power without one).
    pub related_pin: Option<u32>,
    /// `when` over cell variables.
    pub when: Option<BoolExpr>,
    /// `rise_power`.
    pub rise_power: Option<Lut>,
    /// `fall_power`.
    pub fall_power: Option<Lut>,
    /// `power` (both edges).
    pub power: Option<Lut>,
}
