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

## Local results on 2026-12-14

Pinned Python 3.13.13 at `4b3ac889` and optimized Rust on a Linux x86-64 VM
with an i9-13900K. Each run comprised 90 searches. The 250 ms run had all 22
virtual CPUs available and a one-minute load of 3.3–4.3 at worker launch.
The supplementary 1 s run had CPUs 6–21 and concurrent tests (load 7.1–14.7).
Compare the engines **within** a run. These are local results with six warm
samples per cell, unsuitable for predicting latency on a Home Assistant board.

### Equal work

Warm medians from the first run. Each pair is Python / Rust. Peak memory is
the process high-water mark including imports. CPU time includes all threads.

| Case | Wall seconds | CPU seconds | Peak MiB | Simulations each | Objective each, EUR |
| --- | ---: | ---: | ---: | ---: | ---: |
| house | 0.517 / 0.227 | 0.862 / 0.450 | 258.9 / 10.4 | 294 | −2.22020 |
| many | 3.344 / 2.628 | 16.965 / 13.195 | 265.8 / 14.8 | 5,821 | 43.94755 |
| quarter | 2.228 / 1.442 | 4.070 / 2.645 | 277.0 / 16.4 | 870 | −0.33509 |

The first house solve with an empty Numba cache took 10.17 s in Python and
0.22 s in Rust. This includes first-use compilation in Python. In the second
run the warm fixed medians were 0.540 / 0.366, 3.954 / 3.209 and 2.870 / 1.938 s.
All 180 plans passed the Python feasibility and objective replay. Every fixed
search matched controls, work, trace and score exactly. The Rust kernel keeps
14 short simulation buffers inline for lengths up to eight, avoiding repeated
heap allocation during search. In an earlier alternating three-pair probe the
many-device Rust median fell from 3.775 to 2.957 s after that change.

### Real time budgets

Warm medians, again Python / Rust. The gap is the total objective minus the
fixed reference for the same problem, including penalties. It is not a
prediction of savings on an electricity bill.

| Budget | Case | Actual seconds | Gap, EUR | Simulations |
| --- | --- | ---: | ---: | ---: |
| 250 ms | house | 0.337 / 0.225 | 0 / 0 | 247 / 294 |
| 250 ms | many | 0.336 / 0.294 | 0.41798 / 0.14124 | 82.5 / 419 |
| 250 ms | quarter | 0.273 / 0.282 | 0.25978 / 0.00377 | 29 / 231.5 |
| 1 s | house | 0.540 / 0.365 | 0 / 0 | 294 / 294 |
| 1 s | many | 1.059 / 1.066 | 0.06858 / 0.03195 | 1,864 / 2,367.5 |
| 1 s | quarter | 1.047 / 1.089 | 0.00073 / 0.00073 | 501 / 661 |

A budget stops new moves. An active move can still finish late. Rust took
9 ms longer and used 0.535 versus 0.509 CPU seconds on the 250 ms thermal
case. It also took longer in the two larger 1 s cases. In the 250 ms thermal
case four Python and two Rust searches reported a failed heat move. The
previous feasible controls survived. The worst Rust gap was EUR 0.133 on
this case, with up to 35 scalar control differences from the fixed reference.
Neither engine reported failed heat moves in the 1 s run. Time-limited plans
are variable. Better or equal median scores here do not guarantee a better
plan on every run. When identical decisions matter, use fixed work.

### Storage measurements

A separate release probe on the same VM alternated ten fresh runs per mode
on CPU 11. The workload used 40,000 UTC timestamp keys with 256-byte values,
4,000 pages of 96 records, 20,000 reverse lookups and 40,000 adaptive PV
upserts. Both modes used bundled SQLite 3.54.1 with full synchronization.
This isolates the journal choice, excluding serialization and model fitting.

| Median per second | Rollback journal | Native WAL |
| --- | ---: | ---: |
| Records written in batches of 100 | 23,237 | 61,525 |
| Pages read | 21,444 | 21,839 |
| Single-record lookups | 183,675 | 274,535 |
| PV upserts in batches of 1,000 | 186,738 | 344,196 |

Before enabling WAL, changing the driver alone improved lookup throughput
by 91%, page throughput by 16% and PV upserts by 20% in a separate run,
but slowed batch writes by 11% (1.7% in a write-only repeat). WAL is a
local-filesystem optimization. A lock preventing the change can leave the
durable rollback journal active. Disk load and checkpoint timing affect
throughput. No comparison across all Rust SQLite bindings is implied.

## Price extrapolation window (`eos-pricefeed`)

The default uses the most recent **35 elapsed days** of available prices.
In two evaluations this had the lowest mean absolute error of the five
windows tested. The choice is independent of historical storage.

| Days used | 2024 MAE (€/MWh) | 2025 validation MAE (€/MWh) |
| ---: | ---: | ---: |
| 35 | 25.357 | 25.997 |
| 56 | 26.603 | 28.388 |
| 90 | 28.263 | 30.226 |
| 180 | 29.840 | 30.022 |
| 365 | 30.131 | 30.315 |

Source data from Bundesnetzagentur / SMARD.de via Fraunhofer ISE
[Energy-Charts](https://api.energy-charts.info/), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
Download [2023–24](https://api.energy-charts.info/price?bzn=DE-LU&start=2023-01-01&end=2024-12-31)
and [2 January 2024 through 30 September 2025](https://api.energy-charts.info/price?bzn=DE-LU&start=2024-01-02&end=2025-09-30).
From `rust/`, run the following for each downloaded JSON file.

```sh
cargo run --locked --release -p eos-pricefeed --example lookback -- /path/to/prices.json > forecasts.csv
```

The example checks for a continuous hourly series and converts €/MWh to
€/Wh before calling the production price extrapolator. After 365 days for
initial history, each fit sees only observations before the next 48-hour
block. The five forecasts cover the same timestamps. We scored all 183
complete blocks in 2024 (8,784 hours), then 136 in the independent 2025
period (6,528 hours). The last incomplete block is excluded. No future
prices are used to estimate model parameters. The dashboard shows the
2024 results as a reproducible reference. This tests wholesale extrapolation
alone. A live provider normally knows some future prices and uses them
directly. Errors for another market, quarter-hour data, a household tariff
or a residual-load forecast may differ.
