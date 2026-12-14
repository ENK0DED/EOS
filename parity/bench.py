"""Compare the release search with pinned Python on Linux. See parity/bench.md."""

import argparse
import hashlib
import json
import math
import os
import platform
import statistics
import subprocess  # noqa: S404 - local workers only
import sys
import time
from collections.abc import Iterator
from dataclasses import asdict
from pathlib import Path
from typing import Any

from parity import record, reference

CASES = {"house": "none", "many": "targets", "quarter": "thermal"}
Row = dict[str, Any]


def _inputs(problem: object, settings: object) -> None:
    """Capture the two argument values in a temporary parity case."""


def _write_inputs(folder: Path, name: str) -> Path:
    from parity import codec
    from parity.case import Case
    from parity.targets import searchscenarios as scenarios

    case = Case("inputs", _inputs, "Search benchmark inputs")
    case.call(name, scenarios.problem(name), scenarios.objective_settings(name, CASES[name]))
    path = folder / name / "inputs.json"
    path.parent.mkdir()
    path.write_text(codec.dumps(case.document(record.PINNED)))
    return path


def _python_worker(name: str, modes: list[str]) -> None:
    from akkudoktoreos.optimization.search import DeviceSearch, SearchSettings
    from parity.targets import kernelscenarios, searchscenarios

    problem = searchscenarios.problem(name)
    objective = searchscenarios.objective(name, CASES[name])
    for mode in modes:
        settings = SearchSettings(time_budget_s=None if mode == "fixed" else float(mode))
        cpu = time.process_time()
        start = time.perf_counter()
        result = DeviceSearch(problem, objective, settings=settings).solve()
        wall_s = time.perf_counter() - start
        cpu_s = time.process_time() - cpu
        status = Path("/proc/self/status").read_text()
        peak = int(status.split("VmHWM:")[1].split()[0])
        stats = result.stats
        row = {
            "wall_s": wall_s,
            "cpu_s": cpu_s,
            "peak_kib": peak,
            "phases_s": stats.seconds,
            "objective": asdict(result.objective),
            "trace": result.trace,
            "violations": len(result.violations),
            "failed_heat_sources": sorted(stats.failed_heat_sources),
            "work": {
                "starts": stats.starts,
                "passes": stats.passes,
                "stop": stats.stop,
                "full": stats.full_simulations,
                "partial": stats.partial_simulations,
                "winner": stats.winner,
            },
            "controls": {
                key: value.ravel().tolist()
                for key, value in kernelscenarios.plan_fields(result.plan).items()
            },
        }
        print(json.dumps(row, allow_nan=False), flush=True)
        del result


def _check(row: Row, fixed: Row) -> None:
    from akkudoktoreos.optimization.kernel import Plan, simulate
    from akkudoktoreos.optimization.search import check_plan
    from parity.targets import kernelscenarios, searchscenarios

    name = row["case"]
    problem = searchscenarios.problem(name)
    objective = searchscenarios.objective(name, CASES[name])
    plan = Plan.idle(problem)
    fields = kernelscenarios.plan_fields(plan)
    if row["controls"].keys() != fields.keys():
        raise ValueError(f"{name}: unexpected control fields")
    for key, array in fields.items():
        array.flat[:] = row["controls"][key]
        if array.ravel().tolist() != row["controls"][key]:
            raise ValueError(f"{name}: malformed {key}")
    violations = check_plan(problem, plan)
    if violations or row["violations"]:
        raise ValueError(f"{name}: infeasible plan {violations}")
    scores = asdict(objective.evaluate(plan, simulate(problem, plan)))
    if scores != row["objective"] or not all(map(math.isfinite, scores.values())):
        raise ValueError(f"{name}: score mismatch {scores} vs {row['objective']}")
    if row["mode"] == "fixed":
        for key in ("objective", "work", "controls", "trace", "failed_heat_sources"):
            if row[key] != fixed[key]:
                raise ValueError(f"{name}: fixed search differs in {key}")
    row["total_eur"] = scores["total_eur"]
    row["balance_eur"] = scores["balance_eur"]
    row["gap_eur"] = scores["total_eur"] - fixed["objective"]["total_eur"]
    row["simulations"] = row["work"]["full"] + row["work"]["partial"]
    row["changed_controls"] = sum(
        a != b
        for key, values in row["controls"].items()
        for a, b in zip(values, fixed["controls"][key], strict=True)
    )


def _summary(rows: list[Row]) -> list[Row]:
    groups: dict[tuple[str, ...], list[Row]] = {}
    for row in rows:
        key = (row["case"], row["engine"], row["state"], row["mode"])
        groups.setdefault(key, []).append(row)
    summary = []
    for (name, engine, state, mode), samples in groups.items():
        group: Row = dict(case=name, engine=engine, state=state, mode=mode, n=len(samples))
        group["heat_failures"] = sum(bool(sample["failed_heat_sources"]) for sample in samples)
        metrics = [
            "wall_s",
            "cpu_s",
            "peak_kib",
            "simulations",
            "total_eur",
            "balance_eur",
            "gap_eur",
            "changed_controls",
        ]
        if state != "warm":
            metrics.append("launch_to_first_s")
        for metric in metrics:
            values = [sample[metric] for sample in samples]
            group[metric] = dict(min=min(values), median=statistics.median(values), max=max(values))
        summary.append(group)
    return summary


def _measure(command: list[str], modes: list[str]) -> Iterator[Row]:
    """Require one complete report per solve, even if a worker fails partway through."""
    load = os.getloadavg()
    start = time.perf_counter()
    with subprocess.Popen(  # noqa: S603 - chosen worker, no shell
        [*command, *modes], stdout=subprocess.PIPE, text=True
    ) as worker:
        if worker.stdout is None:
            raise RuntimeError("no worker output pipe")
        for run, line in enumerate(worker.stdout):
            elapsed = time.perf_counter() - start
            row = json.loads(line)
            if not run:
                row["launch_to_first_s"] = elapsed
            if "cpu_ticks" in row:
                row["cpu_s"] = row["cpu_ticks"] / os.sysconf("SC_CLK_TCK")
            row.update(run=run, load=load)
            yield row
        if worker.wait():
            raise subprocess.CalledProcessError(worker.returncode, worker.args)


def _run(args: argparse.Namespace) -> None:
    record.check_pinned()
    reference.check()
    reference.watch_executed()
    folder = args.output
    metadata = {
        "reference": reference.describe(),
        "pinned": record.PINNED,
        "affinity": sorted(os.sched_getaffinity(0)),
        "kernel": platform.release(),
        "cpu": next(
            line.split(":", 1)[1].strip()
            for line in Path("/proc/cpuinfo").read_text().splitlines()
            if line.startswith("model name")
        ),
        "driver_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "clock_ticks": os.sysconf("SC_CLK_TCK"),
        "binary_sha256": hashlib.sha256(args.binary.read_bytes()).hexdigest(),
        "arguments": sys.argv[1:],
        "cases": CASES,
    }
    (folder / "metadata.json").write_text(json.dumps(metadata, indent=2))
    paths = {name: _write_inputs(folder, name) for name in CASES}
    rows: list[Row] = []
    with (folder / "raw.jsonl").open("x") as raw:
        for batch in range(args.batches):
            for index, (name, path) in enumerate(paths.items()):
                commands = {
                    "python": [sys.executable, "-m", "parity.bench", "--worker", name],
                    "rust": [str(args.binary.resolve()), str(path)],
                }
                modes = ["fixed"] + [str(args.budget), "fixed"] * args.repeats
                order = list(commands)
                if (batch + index) % 2:
                    order.reverse()
                for engine in order:
                    reports = _measure(commands[engine], modes)
                    for mode, row in zip(modes, reports, strict=True):
                        state = "warm" if row["run"] else ("first" if not batch else "cold")
                        row.update(case=name, engine=engine, batch=batch, state=state, mode=mode)
                        raw.write(json.dumps(row, allow_nan=False) + "\n")
                        raw.flush()
                        rows.append(row)
                        print(
                            name,
                            engine,
                            batch,
                            state,
                            mode,
                            row["wall_s"],
                            row["objective"]["total_eur"],
                            flush=True,
                        )
    for name in CASES:
        samples = [row for row in rows if row["case"] == name]
        fixed = next(row for row in samples if row["mode"] == "fixed" and row["engine"] == "python")
        for row in samples:
            _check(row, fixed)
    reference.check_loaded()
    (folder / "summary.json").write_text(json.dumps(_summary(rows), indent=2))
    print(f"Verified {len(rows)} searches")


def main() -> None:
    """Run isolated Python and Rust searches and verify both against the reference."""
    if sys.argv[1:2] == ["--worker"]:
        record.check_pinned()
        _python_worker(sys.argv[2], sys.argv[3:])
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--batches", type=int, default=3)
    parser.add_argument("--repeats", type=int, default=2)
    parser.add_argument("--budget", type=float, default=0.25)
    args = parser.parse_args()
    if min(args.batches, args.repeats) < 1 or not 0 < args.budget < math.inf:
        parser.error("batches, repeats and budget must be positive and finite")
    if not args.binary.is_file():
        parser.error("build the release example first")
    if os.environ.get("EOS_PARITY_PINNED") != "1":
        args.output.mkdir(parents=True, exist_ok=False)
        env = record.pinned_environment(os.environ)
        env["NUMBA_CACHE_DIR"] = str(args.output.resolve() / "numba")
        os.execve(  # noqa: S606 - restart under the reference environment
            sys.executable, [sys.executable, "-m", "parity.bench", *sys.argv[1:]], env
        )
    _run(args)


if __name__ == "__main__":
    main()
