//! Optimizer kernel: fast, algorithm neutral simulation of a plan.
//!
//! Port of the Python package `akkudoktoreos.optimization.kernel`. One module per Python
//! module, with the same names, parameters and arithmetic, so that every function gives the
//! same bits as its original. Each function is replayed against golden cases of the
//! reference in `tests/`.
//!
//! - [`problem`]: [`PlanningProblem`] (what is given) and [`Plan`] (what is decided)
//! - [`simulate`](mod@simulate): [`simulate()`] a plan, optionally from a later slot, and
//!   [`simulate_batch`]; the thermal devices (heat pumps with a room model) are simulated
//!   first and add their electricity to the load
//! - [`core`]: the slot loop; [`selfconsumption`]: the direct consumption table
//!
//! The failures of the reference are [`eos_models::Error`]: its `Display` is the message of
//! the Python exception. The functions of `core` and `selfconsumption` are compiled code in
//! the reference: they raise only for a division by zero, and they index their arrays
//! without a check. An index outside its array reads or writes at the offset
//! [`eos_numeric::unchecked`] describes; where that is outside the memory of the array the
//! result is [`eos_models::Error::Undefined`].

pub mod core;
pub mod problem;
pub mod selfconsumption;
pub mod simulate;

pub use problem::{GridConnection, Plan, PlanningProblem, PlanningProblemArgs};
pub use simulate::{
    BatchResult, SimulationResult, ThermalResult, ThermalResultArgs, ThermalResultError,
    ThermalStart, initial_state, simulate, simulate_batch,
};
