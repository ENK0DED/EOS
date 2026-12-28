//! Empty arrays of shapes numpy has none of: compiled code makes them (a product of the
//! dimensions beyond 64 bits, one of them 0), and the crate takes every `NdArray`
//! (`rust/PORTING.md`, "Two kinds of array"). Python cannot hand such an array to the
//! reference (`ValueError("array is too big")` when it boxes one), so these calls are
//! not recorded; the expected results are those of compiled code, which looks at no
//! element of an empty array.

mod support;

use eos_numeric::NdArray;
use eos_objective::tailvalue::{TailInputs, solve_tail, tail_diagnostics};
use support::Setups;

/// An action table of no rows whose parts `actions[i, 3]` hold 2^64 elements: no export
/// action, as compiled `np.any(actions[:, 3] > 0.0)` finds.
#[test]
fn an_empty_action_table_beyond_64_bits_sells_nothing() -> Result<(), eos_parity::Error> {
    let mut setups = Setups::load()?;
    let mut curve = setups.objective("many+tail", "lookahead")?.curve().clone();
    let trace = curve.trace.as_mut().expect("a lookahead curve");
    trace.actions =
        NdArray::try_filled_compiled(&[0, 4, 1 << 32, 1 << 32], 0.0).expect("an empty array");
    let diagnostics = tail_diagnostics(&curve)
        .expect("diagnostics")
        .expect("a tail");
    assert_eq!(diagnostics.positive_battery_export_slots, 0);
    Ok(())
}

/// A value table of one row whose part `(2^32, 2^32, 0)` has no element: the
/// continuation of one value writes nothing, as the compiled reference does for the
/// transposed `np.empty((0, 2**32, 2**32, 1))`.
#[test]
fn an_empty_value_table_beyond_64_bits_takes_the_continuation() -> Result<(), eos_parity::Error> {
    let mut setups = Setups::load()?;
    let curve = setups.objective("many+tail", "lookahead")?.curve();
    let trace = curve.trace.as_ref().expect("a lookahead curve");
    let tail = TailInputs {
        prices: &[],
        ..trace.inputs()
    };
    let mut table =
        NdArray::from_vec_compiled(&[1, 1 << 32, 1 << 32, 0], Vec::new()).expect("empty");
    solve_tail(
        &tail,
        &[],
        &[1.0],
        &mut [],
        &mut [],
        &mut [],
        &mut table,
        0.0,
    )
    .expect("solved");
    assert_eq!(table.shape(), &[1, 1 << 32, 1 << 32, 0]);
    Ok(())
}
