# Measure the optimizer against pinned Python

Run on an otherwise idle Linux host that meets the [reference requirements](README.md#the-reference).
Use an existing external environment with the locked libraries and Python 3.13.
Start at the repository root. Choose a new output directory for each run.

```fish
set -gx UV_PROJECT_ENVIRONMENT "$HOME/.cache/eos-venv"
set -gx CARGO_TARGET_DIR "$HOME/.cache/eos-bench-target"
set -gx CARGO_BUILD_JOBS 3
set -gx CARGO_PROFILE_DEV_DEBUG 0
pushd rust
ulimit -v 12000000
cargo build --locked --release -p eos-optimization --example bench_search
popd
uv run --frozen --no-sync python -m parity.bench \
    --binary "$CARGO_TARGET_DIR/release/examples/bench_search" \
    --output .scratch/bench-run
```

The driver restarts under the parity recorder's pinned environment. It checks the
imported checkout, lock, versions and platform, generates each scenario from
the seeded Python constructors, and passes its problem and objective settings
to the release example through a fresh parity case. It does not read or modify
golden recordings. There are no server, network or device dependencies.

| Scenario | Horizon | Equipment and objective |
| --- | --- | --- |
| house | 48 hourly slots | PV, one 10.24 kWh battery with efficiency curves, one appliance, default objective |
| many | 48 hourly slots | Three batteries, two EVs, four inverters, two appliances with two cycles each, direct marketing, grid limits, charge and reserve targets |
| quarter | 96 quarter-hour slots | Two batteries, an EV with availability windows, one appliance, two thermal loads, 4.5 kW import limit, comfort and protection penalties |

These synthetic cases exercise specific combinations of constraints. First slots
are shortened in many and quarter. The generated targets and weights can produce
large penalties. Compare the objective and energy balance in EUR separately.

## Sampling and interpretation

- By default three batches start a fresh process for each scenario and engine,
  one at a time, alternating engine order across scenarios and batches. Each
  worker runs a fixed search, then two repetitions of a timed and a fixed search.
  Use `--batches`, `--repeats` and `--budget` (seconds, default 0.25) to vary this.
- Both engines construct a new DeviceSearch and call its production solve method
  with default settings and native search threads. Fixed work means no deadline
  and identical convergence settings. Timed runs change only the real time budget.
  A move already started can finish after the deadline. Thermal solves may time
  out and keep the previous plan. No artificial clock or sequential executor is used.
- `first` is the first call for that case in batch zero. The run starts with an
  empty private Numba disk cache, shared across cases, so later cases may reuse
  previously compiled functions. `cold` is the first call in a later process
  with the cache retained. `warm` means subsequent calls in the same process.
  No search gets a previous plan. The OS page cache is left alone.
- `wall_s` and `cpu_s` cover construction of DeviceSearch and solve. They exclude
  imports, fixture setup, objective construction, JSON output and verification.
  CPU sums all threads, measured with Python process time or Linux process
  user and system ticks for Rust (resolution in metadata). Concurrent phase
  times can sum to more than wall time. `launch_to_first_s` includes process
  creation through receipt of the first JSON line, including Python imports
  and input generation or Rust input decoding. It measures worker startup,
  which differs from application startup.
- `peak_kib` is Linux VmHWM at the end of each search, the worker's lifetime
  high-water mark including imports, setup and previous solves. It cannot
  isolate the memory of just one solve. The driver and build are excluded.

## Evidence

`metadata.json` records the reference, environment, CPU affinity and hashes.
Each scenario directory contains its `inputs.json`. `raw.jsonl` retains all
samples including work counts, phase times, all objective components, search
trace and flattened controls. Load averages are sampled at worker launch.
The run's private `numba/` cache is disposable.

The driver replays **every** plan with Python's check_plan, simulate and
Objective.evaluate. Infeasible controls, nonfinite costs or unequal reported
and recomputed objective components fail the run. Fixed searches must also
match the first fixed Python run in controls, score, trace, work counts, stop
reason, winner and failed heat sources. Comparisons use numeric equality.
Soft penalties can be nonzero on a valid plan.

Only a successful check produces `summary.json`. It groups by case, engine,
state and mode, retaining minimum, median and maximum without discarding
outliers. A positive `gap_eur` means a worse objective than fixed Python.
That plan is a reference point, with no claim of global optimality.
`changed_controls` counts unequal scalar entries against it. `simulations`
adds full and partial simulation counts, whose individual costs differ.
`heat_failures` counts searches with at least one reported failed heat source.
Inspect timed quality, work and actual elapsed time together. These timings
depend on the machine and other workloads and are unsuitable as CI thresholds.
