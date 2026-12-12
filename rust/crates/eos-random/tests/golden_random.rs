//! Replays the golden cases of numpy's random number generator (`parity/targets/numpyrandom.py`).

use eos_parity::{Array, Call, Case, DType, Error, Report, Value};
use eos_random::distributions::random_standard_normal;
use eos_random::seedsequence::int_to_uint32_words;
use eos_random::ziggurat::ZIGGURAT_NOR_R;
use eos_random::{Generator, Pcg64, SeedSequence, default_rng};

/// Returns a value of a uint32 array.
fn u32s(values: &[u32]) -> Value {
    let bytes = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    Value::Array(Array::from_bytes(DType::U32, &[values.len()], bytes).expect("an array"))
}

/// Returns a value of a uint64 array.
fn u64s(values: &[u64]) -> Value {
    let bytes = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    Value::Array(Array::from_bytes(DType::U64, &[values.len()], bytes).expect("an array"))
}

/// Returns `[high, low]` of a 128-bit word, as the target records it.
fn halves(value: u128) -> Value {
    u64s(&[(value >> 64) as u64, value as u64])
}

/// Returns the 32-bit words of a seed in hex, lowest first, as `_int_to_uint32_array` does.
fn hex_words(hex: &str) -> Vec<u32> {
    let digits: Vec<char> = hex.trim_start_matches('0').chars().collect();
    if digits.is_empty() {
        return vec![0];
    }
    digits
        .rchunks(8)
        .map(|chunk| u32::from_str_radix(&chunk.iter().collect::<String>(), 16).expect("hex"))
        .collect()
}

/// Returns the int argument of a call as a seed.
fn seed(call: &Call) -> Result<u128, Error> {
    Ok(u128::try_from(call.arg("seed")?.as_i64()?).expect("a non-negative seed"))
}

#[test]
fn seeding() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("random/seeding")?.calls {
        let hex = call.arg("seed_hex")?.as_str()?;
        let words = hex_words(hex);
        let sequence = SeedSequence::new(&words);
        let mut pcg = Pcg64::new(&sequence);
        // A seed that fits 128 bits gives the same through the int constructors.
        if let Ok(seed) = u128::from_str_radix(hex, 16) {
            assert_eq!(int_to_uint32_words(seed), words, "{}", call.label);
            assert_eq!(default_rng(seed).bit_generator(), &pcg, "{}", call.label);
        }
        let actual = Value::map([
            ("bit_generator", Value::from("PCG64")),
            ("pool", u32s(&sequence.pool())),
            ("generate_state", u64s(&sequence.generate_state_u64(4))),
            ("state", halves(pcg.state())),
            ("inc", halves(pcg.inc())),
            ("random_raw", u64s(&pcg.random_raw(16))),
        ]);
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn generate_state_u32_is_the_first_half_of_the_u64_words() {
    // generate_state(8, uint32) and generate_state(4, uint64) read the same words.
    let sequence = SeedSequence::from_int(12345);
    let words = sequence.generate_state_u32(8);
    let pairs: Vec<u64> = words
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[low, high]| u64::from(low) | (u64::from(high) << 32))
        .collect();
    assert_eq!(pairs, sequence.generate_state_u64(4));
}

#[test]
fn random_raw() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("random/random_raw")?.calls {
        let mut rng = default_rng(seed(call)?);
        let raw = rng
            .bit_generator_mut()
            .random_raw(call.arg("size")?.as_usize()?);
        report.add(call.compare_result(u64s(&raw)));
    }
    report.finish();
    Ok(())
}

#[test]
fn standard_normal() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("random/standard_normal")?.calls {
        let draws = default_rng(seed(call)?).standard_normal(call.arg("size")?.as_usize()?);
        report.add(call.compare_result(draws));
    }
    report.finish();
    Ok(())
}

#[test]
fn standard_normal_tail() -> Result<(), Error> {
    let mut report = Report::new();
    let mut tail_draws = 0;
    for call in &Case::load("random/standard_normal_tail")?.calls {
        let draws = default_rng(seed(call)?).standard_normal(call.arg("size")?.as_usize()?);
        let (index, value): (Vec<i64>, Vec<f64>) = draws
            .iter()
            .enumerate()
            .filter(|(_, x)| x.abs() >= ZIGGURAT_NOR_R)
            .map(|(i, &x)| (i64::try_from(i).expect("an index"), x))
            .unzip();
        tail_draws += index.len();
        let actual = Value::map([
            ("index", Value::from(index)),
            ("value", Value::from(value)),
            ("last", Value::from(&draws[draws.len() - 64..])),
        ]);
        report.add(call.compare_result(actual));
    }
    report.finish();
    // Each tail draw calls log1p at least twice.
    assert!(tail_draws > 2000, "only {tail_draws} draws from the tail");
    Ok(())
}

#[test]
fn standard_normal_from_state() -> Result<(), Error> {
    // Draws that start on a boundary of the ziggurat. The first is a wedge that accepts
    // with the uniform as a double and not as a float of 32 bits, the second a mantissa
    // equal to the bound of box 0, which must go to the tail. The last state has an even
    // increment, and its first draw is a wedge that is refused only with all 53 bits of
    // the uniform double.
    let mut report = Report::new();
    let mut tail_first = 0;
    for call in &Case::load("random/standard_normal_from_state")?.calls {
        let state = u128::from_str_radix(call.arg("state_hex")?.as_str()?, 16).expect("hex");
        let inc = u128::from_str_radix(call.arg("inc_hex")?.as_str()?, 16).expect("hex");
        let mut rng = Generator::new(Pcg64::from_state(state, inc));
        assert_eq!(rng.bit_generator().state(), state, "{}", call.label);
        assert_eq!(rng.bit_generator().inc(), inc, "{}", call.label);
        let draws = rng.standard_normal(call.arg("size")?.as_usize()?);
        tail_first += usize::from(draws[0].abs() >= ZIGGURAT_NOR_R);
        report.add(call.compare_result(draws));
    }
    report.finish();
    assert_eq!(tail_first, 1, "one call starts with a draw from the tail");
    Ok(())
}

#[test]
fn standard_normal_sequence() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("random/standard_normal_sequence")?.calls {
        let mut rng = default_rng(seed(call)?);
        let mut draws = Vec::new();
        for size in call.arg("sizes")?.as_list()? {
            draws.push(Value::from(rng.standard_normal(size.as_usize()?)));
        }
        report.add(call.compare_result(Value::list(draws)));
    }
    report.finish();
    Ok(())
}

#[test]
fn the_normal_cases_reach_every_path_of_the_ziggurat() -> Result<(), Error> {
    // Replays the draws of the standard_normal case one by one and counts the raw outputs
    // each takes: 1 when the box accepts at once, more in a wedge (exp) or the tail (log1p).
    let mut boxes = [0_usize; 256];
    let mut slow = 0;
    let mut tail = 0;
    let mut draws = 0;
    for call in &Case::load("random/standard_normal")?.calls {
        let mut rng = default_rng(seed(call)?);
        for _ in 0..call.arg("size")?.as_usize()? {
            let before = rng.bit_generator().clone();
            let x = random_standard_normal(rng.bit_generator_mut());
            let mut replay = before.clone();
            boxes[(replay.next_u64() & 0xff) as usize] += 1;
            let mut outputs = 1;
            while &replay != rng.bit_generator() {
                replay.next_u64();
                outputs += 1;
            }
            slow += usize::from(outputs > 1);
            tail += usize::from(x.abs() >= ZIGGURAT_NOR_R);
            draws += 1;
        }
    }
    assert!(draws > 36_000);
    assert!(
        boxes.iter().all(|&n| n >= 50),
        "a box drawn less than 50 times"
    );
    assert!(slow > 200, "only {slow} draws past the first output");
    assert!(tail > 5, "only {tail} draws from the tail");
    Ok(())
}

#[test]
fn log1p_and_exp_are_those_of_the_c_library() -> Result<(), Error> {
    let mut report = Report::new();
    for (name, function) in [
        ("random/log1p_each", f64::ln_1p as fn(f64) -> f64),
        ("random/exp_each", f64::exp),
    ] {
        for call in &Case::load(name)?.calls {
            let x = call.arg("x")?.to_f64s()?;
            let actual: Vec<f64> = (0..call.sweep_count()?)
                .map(|element| function(x[element]))
                .collect();
            report.add(call.compare_result(actual));
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn vehicle_rule_plan_rng_calls() -> Result<(), Error> {
    // Replays the generator calls vehicle_rule_plan made: default_rng(seed), then
    // standard_normal(size) with the recorded sizes.
    //
    // This proves the generator only. The methods and sizes are read from the case and the
    // price and the plan are copied from it, so a port that draws for the wrong vehicles or
    // in another order passes here. The port of vehicle_rule_plan (eos-search) has to
    // replay this case from the problem: make the same calls itself and return the recorded
    // vehicle_charge. The calls "vehicle 1 inactive" (no draw) and "vehicle 1 unplugged"
    // (a draw, then skipped) tell the two orders apart.
    let mut report = Report::new();
    for call in &Case::load("random/vehicle_rule_plan_rng_calls")?.calls {
        let recorded = call
            .result()
            .expect("a result")
            .get("rng_calls")?
            .as_list()?;
        let mut rng: Option<Generator> = None;
        let mut actual = Vec::new();
        for entry in recorded {
            let method = entry.get("method")?.as_str()?;
            let args = entry.get("args")?.as_list()?;
            let mut replayed = vec![
                ("method", Value::from(method)),
                ("args", Value::list(args.iter().cloned())),
                ("kwargs", Value::map::<&str, Value>([])),
            ];
            match method {
                "default_rng" => {
                    let seed = u128::try_from(args[0].as_i64()?).expect("a seed");
                    assert_eq!(
                        seed,
                        u128::try_from(call.arg("seed")?.as_i64()?).expect("a seed")
                    );
                    rng = Some(default_rng(seed));
                }
                "standard_normal" => {
                    let size = args[0].as_usize()?;
                    let draws = rng.as_mut().expect("a generator").standard_normal(size);
                    replayed.push(("result", Value::from(draws)));
                }
                other => panic!("{}: method {other} is not ported", call.label),
            }
            actual.push(Value::map(replayed));
        }
        let expected = Value::list(actual);
        report.add(
            call.compare_result(Value::map([
                ("rng_calls", expected),
                (
                    "import_price_per_wh",
                    call.result()
                        .expect("a result")
                        .get("import_price_per_wh")?
                        .clone(),
                ),
                (
                    "vehicle_charge",
                    call.result()
                        .expect("a result")
                        .get("vehicle_charge")?
                        .clone(),
                ),
            ])),
        );
    }
    report.finish();
    Ok(())
}
