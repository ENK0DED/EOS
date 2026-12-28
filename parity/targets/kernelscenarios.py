"""Planning problems and plans for the golden cases of the kernel.

Not a target: the kernel targets build their problems here, directly from the dataclasses
of the reference and without a server (``tests/test_kernel*.py`` build theirs the same way).

``scenarios()`` returns the problems by name:

- ``house``: one battery with efficiency curves and limits by state of charge, one inverter
  with curves, an appliance. Hour slots, two days.
- ``many``: three batteries (one shaves peaks, has charge power steps and a reserve), two
  vehicles with windows, four inverters (one without battery), two appliances with two
  cycles each, direct marketing with negative tariffs, a grid import and a feed-in limit,
  a shorter first slot.
- ``quarter``: quarter hour slots over a day with a shorter first slot, two batteries, a
  vehicle, a tight grid import limit, and two thermal devices as a server builds them.
- ``heated``: hour slots, a battery, and two thermal devices (direct heating, air).
- ``pvonly``: no battery; an inverter, a vehicle, an appliance and a small feed-in limit.
- ``derated``: two inverters without power (nothing passes them), a battery.
- ``moment``: a single slot of which a quarter is left.
- ``rough``: devices and forecasts from random numbers that use all bits of a double,
  direct marketing, both limits.
- ``uneven``: slots of 0.3 h (energy over hours and back does not give the same number),
  a battery and an inverter that lose more than half of the energy, inverters much smaller
  than the PV plant and the batteries (their capacity binds), feed-in tariffs of 0.0, -0.0
  and below, an import price of 0, both limits, direct marketing.
- ``hollow``: forecasts with NaN, infinite and -0.0 values, batteries and inverters without
  curves and tables (a NaN never becomes an index); its last plans hold NaN, infinite and
  -0.0 values too. Not what a planner gives, but it shows which operand a ``min`` or
  ``max`` of the kernel returns.
- ``flat``: two batteries that shave peaks behind inverters whose AC to DC curve is nearly
  flat (a rise of 1e-6 and of 1e-8 over the whole range). The AC energy solved for a grid
  charge that was cut to the import limit is then some 1e-10 or 1e-8 off the limit, on both
  sides of the 1e-9 within which the kernel takes the limit itself.
- ``small``: six hour slots, one battery, one inverter (the base of the cases that change
  one argument of a problem).
- ``standby``: slots of 0.75 h over 30 hours with a shorter first slot, so that half of them
  have no PV. Four inverters with standby powers that use all bits of a double (one without
  battery, one with a standby of 0), three batteries of which two shave peaks, a grid import
  limit near the night load (the standby of the idle inverters decides whether it is kept), a
  feed-in limit, direct marketing (a battery that exports at night supplies the standby), a
  battery that starts above its maximum state of charge, and a load margin. Its plans hold PV
  charge ceilings between 0 and 1.
- ``nothing``: a horizon without slots.

and problems that are not valid, to record how the kernel fails:

- ``stalled``: a battery with a discharging efficiency of 0 (a division by zero in a slot
  in which it discharges).
- ``tables``: a battery with a limit table of two values (the arrays cannot be built).
- ``stepless``: a grid import limit and a battery with a charge power step of 0 W (the
  arrays cannot be built).
- ``nanstep``, ``nantable``: a battery with the charge rates NaN and 1 (the order of its
  levels does not follow from the values), and behind it a battery the arrays cannot be
  built for: a charge power step of 0 W with a grid import limit, a limit table of two
  values. The error of the second battery does not depend on that order.
- ``nanrange``: a grid import limit and one battery with the charge rates NaN, 0.5 and 1 and
  a charge power step of 2**-65 W at 1 W. Whichever of the two positive rates comes first,
  the multiples of the step between them are more than an array can have (the arrays
  cannot be built).

and problems of one slot around a storage of 1 Wh and 1 W, ``EDGES``. Each shows one
decision of the kernel that no other problem shows (the cases that use them say which):

- ``spillpv``, ``spillpvhalf``, ``spilltiny``, ``spillnegative``, ``spillnegativehalf``,
  ``spillnext``: a NaN forecast, a charge power of 2^-1022 W or a negative efficiency make
  the index into an efficiency curve the smallest int, or negative. The compiled code has
  no bounds check, so it reads the entry of another table or of the next storage. The
  entry is inside the packed arrays here, so the result follows from the problem.
- ``pinned``: three appliances whose pinned loads add up differently in another order.
- ``exportnan``: direct marketing with a discharge curve; the plan gives its export
  ceiling.
- ``exportlimit``: a feed-in limit of -0.0 W and no storage.
- ``shave``: a battery that shaves peaks, an import limit of 0 W and a discharge power
  just below the load.
- ``vehicleonly``: a vehicle with a charging efficiency of 0 and no battery.
- ``accap``: an inverter whose AC charge limit caps the whole charge, a shorter first slot.
- ``ratesempty``, ``rateshalf``: a battery with the levels 0, 0.5 and 1, empty and half
  full.
- ``standbyshave``, ``standbypair``, ``standbyresidue``: inverters with a standby power and a
  grid import limit of 1 W.
- ``ceiling``, ``ceilingpart``: an empty battery and PV of 1 Wh, for PV charge ceilings; the
  second in a slot of which a tenth is ahead.

Behind them ``slotheat``, a valid problem of 30 hours with two heat pumps that differ in the
heat expected per slot, for the objective.
"""

import math
from dataclasses import replace
from typing import Any, Optional

import numpy as np

from akkudoktoreos.devices.models.appliance import ApplianceParams
from akkudoktoreos.devices.models.inverter import InverterParams
from akkudoktoreos.devices.models.storage import StorageParams, levels_with_steps
from akkudoktoreos.optimization.kernel import GridConnection, Plan, PlanningProblem
from parity.targets import thermalscenarios as ts

SEED = 20261220

_DISCHARGE_CURVE = (
    (0.0, 0.8),
    (0.05, 0.9),
    (0.1, 0.945),
    (0.25, 0.965),
    (0.5, 0.97),
    (1.0, 0.96),
)
_CHARGE_CURVE = ((0.02, 0.85), (0.1, 0.93), (0.5, 0.96), (1.0, 0.95))
_STORAGE_CURVE = ((0.0, 0.82), (0.1, 0.93), (0.4, 0.965), (1.0, 0.94))


def forecasts(
    seed: int,
    slots: int,
    slot_h: float,
    *,
    first_slot_fraction: float = 1.0,
    peak_w: float = 7000.0,
    negative_tariff: bool = False,
) -> dict[str, Any]:
    """Return the forecast series of a problem.

    Args:
        seed: Seed of the noise.
        slots: Number of slots.
        slot_h: Slot duration [h].
        first_slot_fraction: Part of slot 0 still ahead; its energies are reduced to it.
        peak_w: Peak power of the PV plant [W].
        negative_tariff: Whether the feed-in tariff follows the market and turns negative
            around noon.

    Returns:
        ``pv_wh``, ``load_wh``, ``import_price_per_wh`` and ``feed_in_tariff_per_wh``.
    """
    rng = np.random.default_rng(seed)
    hour = (np.arange(slots) * slot_h + 6.0) % 24.0
    sun = np.clip(np.sin((hour - 6.0) / 12.0 * math.pi), 0.0, None) ** 1.5
    pv = peak_w * sun * rng.uniform(0.25, 1.0, slots) * slot_h
    base = 320.0 + 260.0 * np.exp(-0.5 * ((hour - 19.0) / 2.0) ** 2)
    base += 180.0 * np.exp(-0.5 * ((hour - 7.5) / 1.2) ** 2)
    load = base * rng.uniform(0.6, 1.8, slots) * slot_h
    price = (0.24 + 0.09 * np.sin((hour - 13.0) / 24.0 * 2.0 * math.pi)) / 1000.0
    price = price * rng.uniform(0.85, 1.25, slots)
    if negative_tariff:
        tariff = (0.07 - 0.11 * sun) / 1000.0 * rng.uniform(0.7, 1.3, slots)
    else:
        tariff = np.full(slots, 0.0794 / 1000.0)
    pv[0] *= first_slot_fraction
    load[0] *= first_slot_fraction
    return {
        "pv_wh": pv,
        "load_wh": load,
        "import_price_per_wh": price,
        "feed_in_tariff_per_wh": tariff,
    }


def _house() -> PlanningProblem:
    slots = 48
    battery = StorageParams(
        capacity_wh=10240.0,
        initial_soc_pct=35.0,
        min_soc_pct=8.0,
        max_soc_pct=96.0,
        charging_efficiency=0.95,
        discharging_efficiency=0.94,
        max_charge_power_w=5000.0,
        max_discharge_power_w=5000.0,
        lcos_per_kwh=0.021,
        charge_power_limit_w_by_soc=tuple(
            5000.0 * min(1.0, (100 - percent) / 12.0 + 0.08) for percent in range(101)
        ),
        discharge_power_limit_w_by_soc=tuple(
            5000.0 * min(1.0, percent / 10.0) for percent in range(101)
        ),
        charging_efficiency_curve=_STORAGE_CURVE,
        discharging_efficiency_curve=tuple((x, y - 0.012) for x, y in _STORAGE_CURVE),
    )
    inverter = InverterParams(
        max_power_w=8000.0,
        battery_index=0,
        dc_to_ac_efficiency_curve=_DISCHARGE_CURVE,
        ac_to_dc_efficiency_curve=_CHARGE_CURVE,
        max_ac_charge_power_w=3600.0,
    )
    return PlanningProblem(
        slot_duration_h=1.0,
        **forecasts(SEED, slots, 1.0),
        batteries=(battery,),
        inverters=(inverter,),
        appliances=(ApplianceParams(run_energy_wh=(900.0, 1100.0, 300.0)),),
    )


def _many() -> PlanningProblem:
    slots = 48
    fraction = 0.6
    batteries = (
        StorageParams(
            capacity_wh=8000.0,
            initial_soc_pct=50.0,
            min_soc_pct=10.0,
            max_soc_pct=95.0,
            charging_efficiency=0.93,
            discharging_efficiency=0.91,
            max_charge_power_w=4000.0,
            max_discharge_power_w=4000.0,
            lcos_per_kwh=0.03,
        ),
        StorageParams(
            capacity_wh=12345.6,
            initial_soc_pct=72.5,
            min_soc_pct=5.0,
            max_soc_pct=97.5,
            charging_efficiency=0.9,
            discharging_efficiency=0.89,
            max_charge_power_w=5000.0,
            max_discharge_power_w=3000.0,
            lcos_per_kwh=0.0125,
            charge_rates=(0.0, 0.25, 0.5, 0.75, 1.0),
            peak_shaving=True,
            charge_power_step_w=300.0,
            charging_efficiency_curve=_STORAGE_CURVE,
            discharging_efficiency_curve=tuple((x, y - 0.013) for x, y in _STORAGE_CURVE),
            discharge_floor_pct=tuple(30.0 if 10 <= slot < 30 else 0.0 for slot in range(slots)),
        ),
        StorageParams(
            capacity_wh=5120.0,
            initial_soc_pct=88.0,
            charging_efficiency=0.96,
            discharging_efficiency=0.95,
            max_charge_power_w=2500.0,
            max_discharge_power_w=2500.0,
            peak_shaving=True,
            charge_power_limit_w_by_soc=tuple(
                2500.0 * min(1.0, (100 - percent) / 20.0 + 0.1) for percent in range(101)
            ),
            discharge_power_limit_w_by_soc=tuple(
                2500.0 * min(1.0, percent / 15.0) for percent in range(101)
            ),
        ),
    )
    vehicles = (
        StorageParams(
            capacity_wh=60000.0,
            initial_soc_pct=41.0,
            max_soc_pct=80.0,
            charging_efficiency=0.9,
            max_charge_power_w=11000.0,
            max_discharge_power_w=0.0,
            charge_rates=(0.0, 0.375, 0.5, 0.75, 1.0),
            is_vehicle=True,
            available=tuple(not 8 <= slot < 34 for slot in range(slots)),
        ),
        StorageParams(
            capacity_wh=45000.0,
            initial_soc_pct=77.0,
            charging_efficiency=0.92,
            max_charge_power_w=7400.0,
            max_discharge_power_w=0.0,
            charge_rates=(0.0, 0.5, 1.0),
            charge_power_limit_w_by_soc=tuple(
                7400.0 * (1.0 if percent < 80 else (100 - percent) / 25.0) for percent in range(101)
            ),
            charging_efficiency_curve=((0.2, 0.88), (1.0, 0.93)),
            is_vehicle=True,
        ),
    )
    inverters = (
        InverterParams(
            max_power_w=5000.0,
            battery_index=1,
            dc_to_ac_efficiency_curve=_DISCHARGE_CURVE,
            ac_to_dc_efficiency_curve=_CHARGE_CURVE,
            max_ac_charge_power_w=3000.0,
            ac_charge_limits_total_charge=True,
        ),
        InverterParams(
            max_power_w=4600.0,
            battery_index=0,
            dc_to_ac_efficiency=0.96,
            ac_to_dc_efficiency=0.95,
            max_ac_charge_power_w=3500.0,
        ),
        InverterParams(max_power_w=3000.0, battery_index=None, dc_to_ac_efficiency=0.97),
        InverterParams(
            max_power_w=3600.0,
            battery_index=2,
            dc_to_ac_efficiency_curve=((0.1, 0.9), (0.9, 0.98)),
            ac_to_dc_efficiency=0.94,
        ),
    )
    appliances = (
        ApplianceParams(run_energy_wh=(500.0, 500.0, 300.0, 300.0)),
        ApplianceParams(
            run_energy_wh=(900.0, 400.0),
            pinned_load_wh=tuple(250.0 if slot in (3, 4, 20) else 0.0 for slot in range(slots)),
        ),
    )
    return PlanningProblem(
        slot_duration_h=1.0,
        **forecasts(
            SEED + 1, slots, 1.0, first_slot_fraction=fraction, peak_w=14000.0, negative_tariff=True
        ),
        batteries=batteries,
        vehicles=vehicles,
        inverters=inverters,
        appliances=appliances,
        appliance_cycles=(2, 2),
        grid=GridConnection(import_limit_w=9000.0, export_limit_w=6500.0),
        first_slot_fraction=fraction,
        direct_marketing=True,
    )


def _quarter() -> PlanningProblem:
    slots = 96
    fraction = 0.4
    batteries = (
        StorageParams(
            capacity_wh=10000.0,
            initial_soc_pct=62.0,
            min_soc_pct=10.0,
            charging_efficiency=0.94,
            discharging_efficiency=0.93,
            max_charge_power_w=5000.0,
            max_discharge_power_w=5000.0,
            lcos_per_kwh=0.018,
            peak_shaving=True,
            charge_power_step_w=250.0,
        ),
        StorageParams(
            capacity_wh=7000.0,
            initial_soc_pct=20.0,
            min_soc_pct=5.0,
            max_soc_pct=98.0,
            charging_efficiency=0.92,
            discharging_efficiency=0.92,
            max_charge_power_w=3500.0,
            max_discharge_power_w=3500.0,
            charging_efficiency_curve=_STORAGE_CURVE,
        ),
    )
    vehicle = StorageParams(
        capacity_wh=58000.0,
        initial_soc_pct=30.0,
        max_soc_pct=90.0,
        charging_efficiency=0.91,
        max_charge_power_w=11000.0,
        max_discharge_power_w=0.0,
        charge_rates=(0.0, 0.5, 1.0),
        is_vehicle=True,
        available=tuple(slot < 30 or slot >= 70 for slot in range(slots)),
    )
    inverters = (
        InverterParams(
            max_power_w=6000.0,
            battery_index=0,
            dc_to_ac_efficiency_curve=_DISCHARGE_CURVE,
            ac_to_dc_efficiency_curve=_CHARGE_CURVE,
        ),
        InverterParams(
            max_power_w=4000.0,
            battery_index=1,
            dc_to_ac_efficiency=0.96,
            ac_to_dc_efficiency=0.95,
            max_ac_charge_power_w=2500.0,
        ),
    )
    thermal = (
        ts.built_thermal(
            "direct",
            slots,
            seed=SEED + 2,
            slot_seconds=900.0,
            first_slot_fraction=fraction,
            mean_c=-1.0,
            name="living",
        ),
        ts.frost_thermal(
            slots, seed=SEED + 3, slot_seconds=900.0, first_slot_fraction=fraction, mean_c=1.5
        ),
    )
    return PlanningProblem(
        slot_duration_h=0.25,
        **forecasts(SEED + 2, slots, 0.25, first_slot_fraction=fraction, peak_w=9000.0),
        batteries=batteries,
        vehicles=(vehicle,),
        inverters=inverters,
        appliances=(ApplianceParams(run_energy_wh=(450.0, 500.0, 480.0, 120.0, 60.0)),),
        thermal=thermal,
        grid=GridConnection(import_limit_w=4500.0),
        first_slot_fraction=fraction,
    )


def _heated() -> PlanningProblem:
    slots = 24
    battery = StorageParams(
        capacity_wh=9000.0,
        initial_soc_pct=55.0,
        min_soc_pct=10.0,
        charging_efficiency=0.95,
        discharging_efficiency=0.95,
        max_charge_power_w=4500.0,
        max_discharge_power_w=4500.0,
    )
    thermal = (
        ts.built_thermal("direct", slots, seed=SEED + 4, slot_seconds=3600.0, mean_c=-3.0),
        ts.built_thermal(
            "air",
            slots,
            seed=SEED + 5,
            slot_seconds=3600.0,
            mean_c=4.0,
            initial_running=True,
            max_electric_power_w=1800.0,
            name="office",
        ),
    )
    return PlanningProblem(
        slot_duration_h=1.0,
        **forecasts(SEED + 4, slots, 1.0, peak_w=6000.0, negative_tariff=True),
        batteries=(battery,),
        inverters=(
            InverterParams(
                max_power_w=6000.0,
                battery_index=0,
                dc_to_ac_efficiency=0.96,
                ac_to_dc_efficiency=0.95,
            ),
        ),
        thermal=thermal,
        direct_marketing=True,
    )


def _pvonly() -> PlanningProblem:
    slots = 24
    vehicle = StorageParams(
        capacity_wh=40000.0,
        initial_soc_pct=10.0,
        charging_efficiency=0.9,
        max_charge_power_w=3700.0,
        max_discharge_power_w=0.0,
        charge_rates=(0.0, 1.0),
        is_vehicle=True,
    )
    return PlanningProblem(
        slot_duration_h=1.0,
        **forecasts(SEED + 6, slots, 1.0, peak_w=9000.0),
        vehicles=(vehicle,),
        inverters=(
            InverterParams(max_power_w=4000.0, battery_index=None, dc_to_ac_efficiency=0.97),
        ),
        appliances=(ApplianceParams(run_energy_wh=(2000.0, 500.0)),),
        appliance_cycles=(3,),
        grid=GridConnection(export_limit_w=2500.0),
    )


def _derated() -> PlanningProblem:
    slots = 12
    battery = StorageParams(capacity_wh=5000.0, initial_soc_pct=60.0)
    return PlanningProblem(
        slot_duration_h=1.0,
        **forecasts(SEED + 7, slots, 1.0),
        batteries=(battery,),
        inverters=(
            InverterParams(max_power_w=0.0, battery_index=0),
            InverterParams(max_power_w=0.0, battery_index=None),
        ),
    )


def _moment() -> PlanningProblem:
    series = forecasts(SEED + 8, 1, 0.25, first_slot_fraction=0.25)
    series["pv_wh"] = np.array([210.5])
    return PlanningProblem(
        slot_duration_h=0.25,
        **series,
        batteries=(StorageParams(capacity_wh=6000.0, initial_soc_pct=97.0, max_soc_pct=95.0),),
        inverters=(InverterParams(max_power_w=3000.0, battery_index=0),),
        first_slot_fraction=0.25,
    )


def _rough_curve(rng: np.random.Generator, points: int) -> tuple[tuple[float, float], ...]:
    """Return an efficiency curve whose values use all bits of a double."""
    fractions = np.cumsum(rng.uniform(0.03, 0.3, points))
    efficiencies = rng.uniform(0.75, 1.0, points)
    return tuple((float(x), float(y)) for x, y in zip(fractions, efficiencies, strict=True))


def _rough() -> PlanningProblem:
    rng = np.random.default_rng(SEED + 9)
    slots = 36
    fraction = float(rng.uniform(0.2, 0.9))

    def storage(number: int, vehicle: bool) -> StorageParams:
        charge_w = float(rng.uniform(2000.0, 11000.0))
        discharge_w = 0.0 if vehicle else float(rng.uniform(2000.0, 9000.0))
        curves = number % 2 == 0
        limits = number % 3 != 1
        return StorageParams(
            capacity_wh=float(rng.uniform(4000.0, 30000.0)),
            initial_soc_pct=float(rng.uniform(15.0, 95.0)),
            min_soc_pct=0.0 if vehicle else float(rng.uniform(0.0, 20.0)),
            max_soc_pct=float(rng.uniform(80.0, 100.0)),
            charging_efficiency=float(rng.uniform(0.8, 1.0)),
            discharging_efficiency=float(rng.uniform(0.8, 1.0)),
            max_charge_power_w=charge_w,
            max_discharge_power_w=discharge_w,
            lcos_per_kwh=float(rng.uniform(0.0, 0.08)),
            charge_rates=tuple(
                float(v) for v in (0.0, *np.sort(rng.uniform(0.05, 1.0, 2 + number % 3)))
            ),
            peak_shaving=number % 2 == 1,
            charge_power_step_w=float(rng.uniform(150.0, 900.0)) if number == 1 else None,
            charge_power_limit_w_by_soc=(
                tuple(float(v) for v in rng.uniform(0.2, 1.2, 101) * charge_w) if limits else None
            ),
            discharge_power_limit_w_by_soc=(
                tuple(float(v) for v in rng.uniform(0.2, 1.2, 101) * discharge_w)
                if limits and not vehicle
                else None
            ),
            charging_efficiency_curve=_rough_curve(rng, 3 + number % 3) if curves else None,
            discharging_efficiency_curve=(
                _rough_curve(rng, 5 - number % 3) if curves and not vehicle else None
            ),
            is_vehicle=vehicle,
            available=tuple(bool(v) for v in rng.random(slots) < 0.7) if vehicle else None,
            discharge_floor_pct=(
                tuple(float(v) for v in rng.uniform(0.0, 60.0, slots)) if number == 2 else None
            ),
        )

    batteries = tuple(storage(number, False) for number in range(3))
    vehicles = (storage(3, True), storage(4, True))
    inverters = []
    for number, battery_index in enumerate((2, None, 0, 1)):
        curved = number % 2 == 0
        inverters.append(
            InverterParams(
                max_power_w=float(rng.uniform(2500.0, 9000.0)),
                battery_index=battery_index,
                dc_to_ac_efficiency=float(rng.uniform(0.85, 0.99)),
                ac_to_dc_efficiency=float(rng.uniform(0.85, 0.99)),
                dc_to_ac_efficiency_curve=_rough_curve(rng, 4 + number) if curved else None,
                ac_to_dc_efficiency_curve=_rough_curve(rng, 3 + number) if number >= 2 else None,
                max_ac_charge_power_w=float(rng.uniform(1500.0, 6000.0)) if number != 3 else None,
                ac_charge_limits_total_charge=number == 2,
            )
        )
    appliances = (
        ApplianceParams(run_energy_wh=tuple(float(v) for v in rng.uniform(50.0, 1500.0, 4))),
        ApplianceParams(
            run_energy_wh=tuple(float(v) for v in rng.uniform(50.0, 900.0, 2)),
            pinned_load_wh=tuple(float(v) for v in rng.uniform(0.0, 120.0, slots)),
        ),
    )
    series = forecasts(
        SEED + 9, slots, 0.5, first_slot_fraction=fraction, peak_w=16000.0, negative_tariff=True
    )
    series["pv_wh"][rng.integers(0, slots, 3)] = [-50.0, 0.0, 1e-7]
    series["load_wh"][rng.integers(0, slots, 2)] = [0.0, -30.0]
    return PlanningProblem(
        slot_duration_h=0.5,
        **series,
        batteries=batteries,
        vehicles=vehicles,
        inverters=tuple(inverters),
        appliances=appliances,
        appliance_cycles=(1, 3),
        thermal=(
            ts.rough_thermal(SEED + 10, slots, 2, limit_w=1200.0),
            ts.rough_thermal(SEED + 11, slots, 3, defrost=False),
        ),
        grid=GridConnection(
            import_limit_w=float(rng.uniform(5000.0, 9000.0)),
            export_limit_w=float(rng.uniform(3000.0, 8000.0)),
        ),
        first_slot_fraction=fraction,
        direct_marketing=True,
    )


def _uneven() -> PlanningProblem:
    rng = np.random.default_rng(SEED + 13)
    slots = 40
    slot_h = 0.3
    fraction = 0.7
    batteries = (
        StorageParams(
            capacity_wh=15000.0,
            initial_soc_pct=70.0,
            min_soc_pct=7.0,
            max_soc_pct=93.0,
            charging_efficiency=0.42,
            discharging_efficiency=0.37,
            max_charge_power_w=6000.0,
            max_discharge_power_w=6000.0,
            lcos_per_kwh=0.011,
            peak_shaving=True,
        ),
        StorageParams(
            capacity_wh=11000.0,
            initial_soc_pct=55.0,
            min_soc_pct=4.0,
            charging_efficiency=0.93,
            discharging_efficiency=0.92,
            max_charge_power_w=5000.0,
            max_discharge_power_w=5000.0,
            lcos_per_kwh=0.02,
            peak_shaving=True,
            charge_power_step_w=400.0,
            charging_efficiency_curve=_STORAGE_CURVE,
            discharging_efficiency_curve=tuple((x, y - 0.02) for x, y in _STORAGE_CURVE),
        ),
    )
    vehicle = StorageParams(
        capacity_wh=30000.0,
        initial_soc_pct=20.0,
        charging_efficiency=0.88,
        max_charge_power_w=4200.0,
        max_discharge_power_w=0.0,
        charge_rates=(0.0, 0.3, 0.7, 1.0),
        is_vehicle=True,
    )
    inverters = (
        InverterParams(
            max_power_w=1500.0,
            battery_index=0,
            dc_to_ac_efficiency=0.45,
            ac_to_dc_efficiency=0.4,
            max_ac_charge_power_w=1300.0,
        ),
        InverterParams(
            max_power_w=2000.0,
            battery_index=1,
            dc_to_ac_efficiency_curve=_DISCHARGE_CURVE,
            ac_to_dc_efficiency_curve=_CHARGE_CURVE,
        ),
        InverterParams(max_power_w=1000.0, battery_index=None, dc_to_ac_efficiency=0.97),
    )
    series = forecasts(SEED + 13, slots, slot_h, first_slot_fraction=fraction, peak_w=12000.0)
    tariff = rng.uniform(0.02, 0.12, slots) / 1000.0
    tariff[[5, 17, 26]] = 0.0
    tariff[[9, 33]] = -0.0
    tariff[[12, 30]] = -0.00003
    series["feed_in_tariff_per_wh"] = tariff
    series["import_price_per_wh"][[3, 21]] = 0.0
    return PlanningProblem(
        slot_duration_h=slot_h,
        **series,
        batteries=batteries,
        vehicles=(vehicle,),
        inverters=inverters,
        appliances=(ApplianceParams(run_energy_wh=(700.0, 350.0, 350.0)),),
        grid=GridConnection(import_limit_w=2500.0, export_limit_w=3800.0),
        first_slot_fraction=fraction,
        direct_marketing=True,
    )


def _hollow() -> PlanningProblem:
    slots = 24
    batteries = (
        StorageParams(
            capacity_wh=9000.0,
            initial_soc_pct=65.0,
            min_soc_pct=6.0,
            charging_efficiency=0.94,
            discharging_efficiency=0.93,
            max_charge_power_w=4000.0,
            max_discharge_power_w=4000.0,
            lcos_per_kwh=0.015,
        ),
        StorageParams(
            capacity_wh=6000.0,
            initial_soc_pct=40.0,
            charging_efficiency=0.9,
            discharging_efficiency=0.9,
            max_charge_power_w=3000.0,
            max_discharge_power_w=3000.0,
            peak_shaving=True,
        ),
    )
    vehicle = StorageParams(
        capacity_wh=25000.0,
        initial_soc_pct=30.0,
        charging_efficiency=0.9,
        max_charge_power_w=3700.0,
        max_discharge_power_w=0.0,
        charge_rates=(0.0, 0.5, 1.0),
        is_vehicle=True,
    )
    inverters = (
        InverterParams(max_power_w=3000.0, battery_index=1, max_ac_charge_power_w=2000.0),
        InverterParams(max_power_w=2500.0, battery_index=None),
        InverterParams(max_power_w=4000.0, battery_index=0, ac_charge_limits_total_charge=True),
    )
    series = forecasts(SEED + 14, slots, 1.0, peak_w=9000.0, negative_tariff=True)
    nan = math.nan
    inf = math.inf
    series["pv_wh"][[2, 5, 8, 11, 22]] = [nan, inf, -0.0, 0.0, nan]
    series["load_wh"][[3, 6, 9, 22]] = [nan, inf, -0.0, nan]
    series["import_price_per_wh"][[13, 15, 17]] = [nan, -0.0, inf]
    series["feed_in_tariff_per_wh"][[14, 16, 18, 20]] = [nan, 0.0, inf, -inf]
    return PlanningProblem(
        slot_duration_h=1.0,
        **series,
        batteries=batteries,
        vehicles=(vehicle,),
        inverters=inverters,
        appliances=(ApplianceParams(run_energy_wh=(600.0, 200.0)),),
        grid=GridConnection(import_limit_w=5000.0, export_limit_w=3500.0),
        direct_marketing=True,
    )


def _small(battery: StorageParams, grid: Optional[GridConnection] = None) -> PlanningProblem:
    """Return a problem of six hour slots with one battery and one inverter."""
    series = forecasts(SEED + 12, 6, 1.0)
    series["pv_wh"] = np.array([0.0, 0.0, 150.0, 2500.0, 3800.0, 900.0])
    return PlanningProblem(
        slot_duration_h=1.0,
        **series,
        batteries=(battery,),
        inverters=(InverterParams(max_power_w=5000.0, battery_index=0),),
        grid=grid or GridConnection(),
    )


def _plain() -> PlanningProblem:
    return _small(StorageParams(capacity_wh=8000.0, initial_soc_pct=60.0))


def _nothing() -> PlanningProblem:
    return PlanningProblem(
        slot_duration_h=1.0,
        pv_wh=np.zeros(0),
        load_wh=np.zeros(0),
        import_price_per_wh=np.zeros(0),
        feed_in_tariff_per_wh=np.zeros(0),
        batteries=(StorageParams(capacity_wh=8000.0, initial_soc_pct=60.0),),
        inverters=(InverterParams(max_power_w=5000.0, battery_index=0),),
        appliances=(ApplianceParams(run_energy_wh=(400.0,)),),
    )


def _stalled() -> PlanningProblem:
    return _small(
        StorageParams(capacity_wh=8000.0, initial_soc_pct=60.0, discharging_efficiency=0.0)
    )


def _tables() -> PlanningProblem:
    return _small(StorageParams(capacity_wh=8000.0, charge_power_limit_w_by_soc=(3000.0, 1000.0)))


def _stepless() -> PlanningProblem:
    return _small(
        StorageParams(capacity_wh=8000.0, charge_power_step_w=0.0),
        GridConnection(import_limit_w=4000.0),
    )


def _pair(second: StorageParams, grid: Optional[GridConnection] = None) -> PlanningProblem:
    """Return a problem of six hour slots: a battery with the rates NaN and 1, and a second one."""
    series = forecasts(SEED + 12, 6, 1.0)
    first = StorageParams(capacity_wh=8000.0, charge_rates=(math.nan, 1.0))
    return PlanningProblem(
        slot_duration_h=1.0,
        **series,
        batteries=(first, second),
        inverters=(
            InverterParams(max_power_w=5000.0, battery_index=0),
            InverterParams(max_power_w=5000.0, battery_index=1),
        ),
        grid=grid or GridConnection(),
    )


def _nanstep() -> PlanningProblem:
    return _pair(
        StorageParams(capacity_wh=8000.0, charge_power_step_w=0.0),
        GridConnection(import_limit_w=4000.0),
    )


def _nantable() -> PlanningProblem:
    return _pair(StorageParams(capacity_wh=8000.0, charge_power_limit_w_by_soc=(3000.0, 1000.0)))


def _nanrange() -> PlanningProblem:
    """Return a problem of six hour slots: a battery with the rates NaN, 0.5 and 1 and a tiny step."""
    series = forecasts(SEED + 13, 6, 1.0)
    battery = StorageParams(
        capacity_wh=8000.0,
        max_charge_power_w=1.0,
        charge_rates=(math.nan, 0.5, 1.0),
        charge_power_step_w=2.0**-65,
    )
    return PlanningProblem(
        slot_duration_h=1.0,
        **series,
        batteries=(battery,),
        inverters=(InverterParams(max_power_w=5000.0, battery_index=0),),
        grid=GridConnection(import_limit_w=1.0),
    )


def _bare() -> PlanningProblem:
    """Return a problem of one slot without PV, load and prices: an inverter without battery."""
    return PlanningProblem(
        slot_duration_h=1.0,
        pv_wh=np.zeros(1),
        load_wh=np.zeros(1),
        import_price_per_wh=np.zeros(1),
        feed_in_tariff_per_wh=np.zeros(1),
        inverters=(InverterParams(max_power_w=1.0, battery_index=None),),
    )


def _flat() -> PlanningProblem:
    slots = 24
    battery = StorageParams(
        capacity_wh=60000.0,
        initial_soc_pct=10.0,
        charging_efficiency=0.95,
        discharging_efficiency=0.95,
        max_charge_power_w=6000.0,
        max_discharge_power_w=6000.0,
        peak_shaving=True,
    )
    inverters = tuple(
        InverterParams(
            max_power_w=5000.0,
            battery_index=index,
            dc_to_ac_efficiency=0.96,
            ac_to_dc_efficiency_curve=((0.02, 0.9), (1.0, 0.9 + rise)),
        )
        for index, rise in enumerate((1e-6, 1e-8))
    )
    return PlanningProblem(
        slot_duration_h=1.0,
        **forecasts(SEED + 15, slots, 1.0),
        batteries=(battery, battery),
        inverters=inverters,
        grid=GridConnection(import_limit_w=2500.0),
    )


def _standby() -> PlanningProblem:
    rng = np.random.default_rng(SEED + 31)
    slots = 40
    slot_h = 0.75
    fraction = float(rng.uniform(0.3, 0.8))

    def battery(number: int) -> StorageParams:
        return StorageParams(
            capacity_wh=float(rng.uniform(4000.0, 12000.0)),
            # Battery 1 starts above its ceiling (after a periodic full charge).
            initial_soc_pct=99.0 if number == 1 else float(rng.uniform(30.0, 80.0)),
            min_soc_pct=float(rng.uniform(0.0, 15.0)),
            max_soc_pct=float(rng.uniform(85.0, 95.0)),
            charging_efficiency=float(rng.uniform(0.85, 1.0)),
            discharging_efficiency=float(rng.uniform(0.85, 1.0)),
            max_charge_power_w=float(rng.uniform(1500.0, 4000.0)),
            max_discharge_power_w=float(rng.uniform(1500.0, 4000.0)),
            lcos_per_kwh=float(rng.uniform(0.0, 0.05)),
            charge_rates=(0.0, 0.5, 1.0),
            peak_shaving=number != 0,
            discharge_floor_pct=(
                tuple(float(v) for v in rng.uniform(0.0, 40.0, slots)) if number == 2 else None
            ),
        )

    batteries = tuple(battery(number) for number in range(3))
    inverters = tuple(
        InverterParams(
            max_power_w=float(rng.uniform(2500.0, 6000.0)),
            battery_index=battery_index,
            dc_to_ac_efficiency=float(rng.uniform(0.9, 0.99)),
            ac_to_dc_efficiency=float(rng.uniform(0.9, 0.99)),
            dc_to_ac_efficiency_curve=_rough_curve(rng, 4) if number == 0 else None,
            ac_to_dc_efficiency_curve=_rough_curve(rng, 3) if number == 3 else None,
            ac_charge_limits_total_charge=number == 3,
            standby_power_w=0.0 if number == 2 else float(rng.uniform(5.0, 60.0)),
        )
        for number, battery_index in enumerate((1, None, 0, 2))
    )
    series = forecasts(
        SEED + 31, slots, slot_h, first_slot_fraction=fraction, peak_w=9000.0, negative_tariff=True
    )
    margin = rng.uniform(0.0, 300.0, slots) * (rng.random(slots) < 0.4)
    series["load_wh"] = series["load_wh"] + margin
    return PlanningProblem(
        slot_duration_h=slot_h,
        **series,
        batteries=batteries,
        inverters=inverters,
        grid=GridConnection(
            import_limit_w=float(rng.uniform(450.0, 700.0)),
            export_limit_w=float(rng.uniform(2500.0, 5000.0)),
        ),
        first_slot_fraction=fraction,
        direct_marketing=True,
        load_margin_wh=margin,
    )


def _slotheat() -> PlanningProblem:
    """Return a problem of 30 hours whose heat pumps differ in the heat expected per slot.

    The first has no heat per slot (the heat expected after the horizon counts in every slot),
    the second one value per slot, some below 0 and some above the highest heat of the slot,
    and slots in which it must not run. One inverter has no battery.
    """
    slots = 30
    rng = np.random.default_rng(SEED + 41)
    battery = StorageParams(
        capacity_wh=float(rng.uniform(7000.0, 11000.0)),
        initial_soc_pct=float(rng.uniform(30.0, 60.0)),
        min_soc_pct=float(rng.uniform(5.0, 15.0)),
        max_soc_pct=float(rng.uniform(88.0, 98.0)),
        charging_efficiency=float(rng.uniform(0.9, 0.97)),
        discharging_efficiency=float(rng.uniform(0.9, 0.97)),
        max_charge_power_w=float(rng.uniform(2500.0, 4500.0)),
        max_discharge_power_w=float(rng.uniform(2500.0, 4500.0)),
        lcos_per_kwh=float(rng.uniform(0.0, 0.04)),
    )
    plain = ts.built_thermal("direct", slots, seed=SEED + 42, slot_seconds=3600.0, mean_c=-2.0)
    barred = ts.frost_thermal(slots, seed=SEED + 43, slot_seconds=3600.0, mean_c=1.0)
    heat = rng.uniform(-400.0, 1.6 * float(barred.expected_heat_w), slots)
    thermal = (
        replace(plain, expected_slot_heat_w=None),
        replace(barred, expected_slot_heat_w=heat),
    )
    for unit in thermal:
        # Like the devices of the other problems: with the arrays of the compiled functions.
        unit.arrays()
    return PlanningProblem(
        slot_duration_h=1.0,
        **forecasts(SEED + 41, slots, 1.0, peak_w=7000.0),
        batteries=(battery,),
        inverters=(
            InverterParams(
                max_power_w=float(rng.uniform(3000.0, 5000.0)),
                battery_index=0,
                dc_to_ac_efficiency=float(rng.uniform(0.93, 0.98)),
                ac_to_dc_efficiency=float(rng.uniform(0.93, 0.98)),
                standby_power_w=float(rng.uniform(5.0, 15.0)),
            ),
            InverterParams(max_power_w=float(rng.uniform(3000.0, 5000.0)), battery_index=None),
        ),
        thermal=thermal,
    )


def _single(
    pv: float = 0.0,
    load: float = 0.0,
    tariff: float = 0.0,
    *,
    battery: Optional[StorageParams] = None,
    **options: Any,
) -> PlanningProblem:
    """Return a problem of one hour slot with one inverter of 1 W, on the battery if any."""
    options.setdefault(
        "inverters",
        (InverterParams(max_power_w=1.0, battery_index=None if battery is None else 0),),
    )
    return PlanningProblem(
        slot_duration_h=1.0,
        pv_wh=np.array([pv]),
        load_wh=np.array([load]),
        import_price_per_wh=np.array([0.0]),
        feed_in_tariff_per_wh=np.array([tariff]),
        batteries=() if battery is None else (battery,),
        **options,
    )


# A full storage of 1 Wh and 1 W without losses, and the same with flat efficiency curves.
_UNIT = StorageParams(
    capacity_wh=1.0,
    initial_soc_pct=100.0,
    charging_efficiency=1.0,
    discharging_efficiency=1.0,
    max_charge_power_w=1.0,
    max_discharge_power_w=1.0,
)
_FLAT_CURVE = ((0.0, 1.0),)
_CURVED = replace(
    _UNIT, charging_efficiency_curve=_FLAT_CURVE, discharging_efficiency_curve=_FLAT_CURVE
)


def _edges() -> dict[str, Any]:
    empty = replace(_CURVED, initial_soc_pct=0.0)
    negative = replace(_CURVED, discharging_efficiency=-0.5)
    levels = replace(_UNIT, charge_rates=(0.0, 0.5, 1.0))
    return {
        # The index of the charging efficiency is int(NaN), the smallest int. Compiled code
        # adds the 101 points once and reads 2^63 entries before: the address wraps around
        # to the entry behind the charge curve, the first discharging efficiency.
        "spillpv": lambda: _single(pv=math.nan, battery=empty),
        "spillpvhalf": lambda: _single(
            pv=math.nan, battery=replace(empty, discharging_efficiency_curve=((0.0, 0.5),))
        ),
        # 100 / (2^-1022 W * 1 h) is infinite: the same index.
        "spilltiny": lambda: _single(pv=1.0, battery=replace(empty, max_charge_power_w=2.0**-1022)),
        # A constant discharging efficiency of -0.5 gives the index -199 into a curve the
        # storage does not have: the entry 3 of the table before, the charging efficiency.
        # Without a charge curve it is 0 (a division by zero), with a flat one 0.5.
        "spillnegative": lambda: _single(
            load=1.0, battery=replace(negative, charging_efficiency_curve=None)
        ),
        "spillnegativehalf": lambda: _single(
            load=1.0, battery=replace(negative, charging_efficiency_curve=((0.0, 0.5),))
        ),
        # The index of the discharging efficiency is the smallest int: the entry behind the
        # tables of the battery, the first charge limit of the vehicle.
        "spillnext": lambda: _single(
            load=math.nan,
            battery=_CURVED,
            vehicles=(replace(_CURVED, is_vehicle=True, charge_power_limit_w_by_soc=(0.5,)),),
        ),
        "pinned": lambda: _single(
            appliances=tuple(
                ApplianceParams(run_energy_wh=(), pinned_load_wh=(load,))
                for load in (1.0, 2.0**-53, 2.0**-53)
            )
        ),
        "exportnan": lambda: _single(
            tariff=1.0,
            battery=replace(
                _UNIT,
                initial_soc_pct=75.0,
                discharging_efficiency_curve=((0.0, 1.0), (0.75, 1.0), (1.0, 0.5)),
            ),
            direct_marketing=True,
        ),
        "exportlimit": lambda: _single(grid=GridConnection(None, -0.0)),
        "shave": lambda: _single(
            load=1.0,
            battery=replace(_UNIT, peak_shaving=True, max_discharge_power_w=1.0 - 1e-12),
            grid=GridConnection(0.0),
        ),
        "vehicleonly": lambda: _single(
            vehicles=(replace(_UNIT, is_vehicle=True, charging_efficiency=0.0),)
        ),
        "accap": lambda: _single(
            pv=1.0,
            battery=replace(_UNIT, initial_soc_pct=0.0, max_charge_power_w=0.1),
            first_slot_fraction=0.1,
            inverters=(InverterParams(max_power_w=1.0, ac_charge_limits_total_charge=True),),
        ),
        "ratesempty": lambda: _single(battery=replace(levels, initial_soc_pct=0.0)),
        "rateshalf": lambda: _single(battery=replace(levels, initial_soc_pct=50.0)),
    }


def _later_edges() -> dict[str, Any]:
    """Return the problems of one slot that were added behind the scenarios."""
    return {
        # A held battery that shaves peaks, an import limit of 1 W and a load of 1 Wh: without
        # PV the standby of the inverter (0.25 W) takes its part of the limit.
        "standbyshave": lambda: _single(
            load=1.0,
            battery=replace(_UNIT, peak_shaving=True),
            grid=GridConnection(1.0),
            inverters=(InverterParams(max_power_w=1.0, standby_power_w=0.25),),
        ),
        # The same with a second inverter without battery, whose standby the battery cannot end.
        "standbypair": lambda: _single(
            load=1.0,
            battery=replace(_UNIT, peak_shaving=True),
            grid=GridConnection(1.0),
            inverters=(
                InverterParams(max_power_w=1.0, standby_power_w=0.25),
                InverterParams(max_power_w=1.0, battery_index=None, standby_power_w=0.125),
            ),
        ),
        # A standby within 1e-9 above the import limit: the import is the limit itself.
        "standbyresidue": lambda: _single(
            grid=GridConnection(1.0),
            inverters=(
                InverterParams(max_power_w=1.0, battery_index=None, standby_power_w=1.0 + 5e-10),
            ),
        ),
        # A PV charge ceiling: PV of 1 Wh, no load, a rated charge power of 1 W.
        "ceiling": lambda: _single(pv=1.0, battery=replace(_UNIT, initial_soc_pct=0.0)),
        # The same in a slot of which a tenth is ahead: the ceiling is energy of that tenth.
        "ceilingpart": lambda: _single(
            pv=1.0, battery=replace(_UNIT, initial_soc_pct=0.0), first_slot_fraction=0.1
        ),
    }


_BUILDERS = {
    "house": _house,
    "many": _many,
    "quarter": _quarter,
    "heated": _heated,
    "pvonly": _pvonly,
    "derated": _derated,
    "moment": _moment,
    "rough": _rough,
    "uneven": _uneven,
    "hollow": _hollow,
    "flat": _flat,
    "small": _plain,
    "nothing": _nothing,
    "stalled": _stalled,
    "tables": _tables,
    "stepless": _stepless,
    **_edges(),
    # Behind the edges: the seeds of the plans of a problem follow from its place here.
    "nanstep": _nanstep,
    "nantable": _nantable,
    "bare": _bare,
    "nanrange": _nanrange,
    "standby": _standby,
    **_later_edges(),
    "slotheat": _slotheat,
}

# The problems of one slot that each show one decision of the kernel. Not in ``VALID``: the
# random plans of a valid problem would make most of them read outside the packed arrays.
EDGES = (*_edges(), *_later_edges())

# The problems that are valid: every plan can be simulated.
VALID = (
    "house",
    "many",
    "quarter",
    "heated",
    "pvonly",
    "derated",
    "moment",
    "rough",
    "uneven",
    "hollow",
    "flat",
    "small",
    "nothing",
    "standby",
    "slotheat",
)

_built: dict[str, PlanningProblem] = {}


def scenario(name: str) -> PlanningProblem:
    """Return the problem with the given name (built once)."""
    if name not in _built:
        _built[name] = _BUILDERS[name]()
    return _built[name]


def scenarios() -> dict[str, PlanningProblem]:
    """Return the valid problems by name."""
    return {name: scenario(name) for name in VALID}


def names() -> tuple[str, ...]:
    """Return the names of all problems, the ones that are not valid last."""
    return tuple(_BUILDERS)


def random_plan(
    problem: PlanningProblem, seed: int, *, rough: bool = False, ceilings: bool = False
) -> Plan:
    """Return a random plan for a problem.

    Args:
        problem: The problem.
        seed: Seed of the plan.
        rough: False for a plan on the allowed values, as a search gives it: the charge
            levels of each storage, discharge ceilings of 0, 0.5 and 1, export levels with
            a full discharge ceiling, starts of the appliance cycles in the horizon (or none),
            heat of the operating table. True for any numbers around them: levels between
            the allowed ones, below 0 and above 1, starts before and behind the horizon.
        ceilings: Whether four in ten PV charge permissions of a plan on the allowed values are
            a ceiling between 0 and 1.

    Returns:
        The plan.
    """
    rng = np.random.default_rng(seed)
    slots = problem.slots
    plan = Plan.idle(problem)
    for index, battery in enumerate(problem.batteries):
        if rough:
            plan.battery_grid_charge[index] = rng.uniform(-0.2, 1.3, slots) * (
                rng.random(slots) < 0.5
            )
            plan.battery_discharge_limit[index] = rng.uniform(-0.2, 1.2, slots)
            plan.battery_pv_charge[index] = rng.choice([0.0, 1.0, 0.5, -1.0], slots)
            plan.battery_export[index] = rng.uniform(-0.5, 1.5, slots) * (rng.random(slots) < 0.5)
            continue
        levels = levels_with_steps(battery)
        charge = rng.choice(levels, slots)
        charge[rng.random(slots) < 0.55] = 0.0
        plan.battery_grid_charge[index] = charge
        plan.battery_discharge_limit[index] = rng.choice([0.0, 0.5, 1.0, 1.0], slots)
        plan.battery_pv_charge[index] = rng.choice([0.0, 1.0, 1.0], slots)
        if ceilings:
            limited = rng.random(slots) < 0.4
            plan.battery_pv_charge[index, limited] = rng.uniform(0.0, 1.0, int(limited.sum()))
        export = rng.choice([0.0, 0.0, 0.5, 1.0], slots)
        plan.battery_export[index] = export
        # As in the search, an export level comes with the full discharge ceiling.
        plan.battery_discharge_limit[index] = np.where(
            export > 0.0, 1.0, plan.battery_discharge_limit[index]
        )
    for index, vehicle in enumerate(problem.vehicles):
        if rough:
            plan.vehicle_charge[index] = rng.uniform(-0.2, 1.3, slots)
        else:
            charge = rng.choice(vehicle.charge_rates, slots)
            charge[rng.random(slots) < 0.4] = 0.0
            plan.vehicle_charge[index] = charge
    low, high = (-3, slots + 3) if rough else (-1, slots)
    plan.appliance_starts[:] = rng.integers(low, high, plan.appliance_starts.shape)
    for index, unit in enumerate(problem.thermal):
        plan.thermal_heat_w[index] = ts.random_heat(seed + 17 * index, unit)[0]
    return plan


def hollow_plan(problem: PlanningProblem, seed: int) -> Plan:
    """Return a rough plan in which every fifth value is NaN, infinite or -0.0."""
    rng = np.random.default_rng(seed)
    plan = random_plan(problem, seed, rough=True)
    for array in (
        plan.battery_grid_charge,
        plan.battery_discharge_limit,
        plan.battery_pv_charge,
        plan.battery_export,
        plan.vehicle_charge,
    ):
        odd = rng.random(array.shape) < 0.2
        array[odd] = rng.choice([math.nan, math.inf, -math.inf, -0.0], int(odd.sum()))
    return plan


def random_plans(
    problem: PlanningProblem,
    seed: int,
    count: int,
    *,
    rough_from: Optional[int] = None,
    hollow: bool = False,
    ceilings: bool = False,
) -> list[Plan]:
    """Return ``count`` random plans.

    From position ``rough_from`` on they are rough; with ``hollow`` those hold NaN, infinite
    and -0.0 values too (``hollow_plan``).
    """
    plans = []
    for position in range(count):
        rough = rough_from is not None and position >= rough_from
        if rough and hollow:
            plans.append(hollow_plan(problem, seed + position))
        else:
            plans.append(random_plan(problem, seed + position, rough=rough, ceilings=ceilings))
    return plans


def plan_fields(plan: Plan) -> dict[str, Any]:
    """Return the arrays of a plan by name (the keyword arguments of ``Plan``)."""
    return {
        "battery_grid_charge": plan.battery_grid_charge,
        "battery_discharge_limit": plan.battery_discharge_limit,
        "battery_pv_charge": plan.battery_pv_charge,
        "battery_export": plan.battery_export,
        "vehicle_charge": plan.vehicle_charge,
        "appliance_starts": plan.appliance_starts,
        "thermal_heat_w": plan.thermal_heat_w,
    }
