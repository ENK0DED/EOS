"""Golden cases of ``EnergyManagementPlan`` and ``ResourceStatus`` of ``core/emplan.py``.

``validate`` (``parity/emplanmodels.py``) records the plan with instructions of all seven
classes in every kind, each field replaced, and inputs of the discriminated union;
``validate_status`` the union ``ResourceStatus`` in a model that holds it; ``plan_method`` the
methods of the plan on realistic plans of a day with the change to winter time in Berlin,
with their result and the state of the plan after the call; ``dump`` and ``describe`` the
plan.
"""

import json
from typing import Any

import pendulum
from pydantic import ValidationError

from akkudoktoreos.core import emplan
from akkudoktoreos.core.pydantic import PydanticBaseModel
from parity.case import Case
from parity.emplanmodels import (
    construct,
    _call,
    _decode,
    _instance,
    counted_uuids,
    describe_case,
    dump_case,
    encode,
    error_outcome,
    outcome,
    proven_declarations,
    validate_case,
)
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock
from parity.targets.emplancontrol import DATE_OBJECTS
from parity.targets.emplancontrol import INPUTS as CONTROL
from parity.targets.emplanleaf import INPUTS as LEAF
from parity.targets.pydantictime import BERLIN_CTX, UTC_CTX

FOLDER = "emplan/plan"

BERLIN = "Europe/Berlin"


class StatusHolder(PydanticBaseModel):
    """A model with one field of the union ``ResourceStatus``, to validate the union."""

    status: emplan.ResourceStatus


def _at(text: str) -> pendulum.DateTime:
    parsed = pendulum.parse(text)
    if not isinstance(parsed, pendulum.DateTime):
        raise TypeError(text)
    return parsed


def _zoned(year: int, month: int, day: int, hour: int) -> pendulum.DateTime:
    """A date-time in the zone Europe/Berlin (a ``Timezone``, not a ``FixedTimezone``)."""
    return pendulum.datetime(year, month, day, hour, tz=BERLIN)


def frbc(at: str, mode: str, factor: float, resource: str = "battery1") -> dict[str, Any]:
    """An FRBC instruction of the optimization for the battery inverter."""
    return {
        "resource_id": resource,
        "execution_time": at,
        "actuator_id": "inverter",
        "operation_mode_id": mode,
        "operation_mode_factor": factor,
        "type": "FRBCInstruction",
    }


def ombc(at: str, mode: str, resource: str = "heatpump") -> dict[str, Any]:
    """An OMBC instruction for the heat pump."""
    return {
        "resource_id": resource,
        "execution_time": at,
        "operation_mode_id": mode,
        "operation_mode_factor": 1.0,
        "type": "OMBCInstruction",
    }


def pebc(at: str, *durations: str, resource: str = "grid") -> dict[str, Any]:
    """A PEBC instruction with one power envelope of the given element durations."""
    return {
        "resource_id": resource,
        "execution_time": at,
        "type": "PEBCInstruction",
        "power_constraints_id": "pc-1",
        "power_envelopes": [
            {
                "id": "env",
                "commodity_quantity": "ELECTRIC.POWER.L1",
                "power_envelope_elements": [
                    {"duration": d, "upper_limit": 4200.0, "lower_limit": 0.0} for d in durations
                ],
            }
        ],
    }


# The plan of a day as the optimization writes it, across the change to winter time
# (02:00-03:00 twice): unordered, with an instruction of every class.
DAY = {
    "id": "plan-2024-10-27",
    "generated_at": "2024-10-26T23:55:00+02:00",
    "valid_from": "2024-10-27T00:00:00+02:00",
    "valid_until": "2024-10-27T23:00:00+01:00",  # the "late" now: the plan has ended
    "comment": "Tagesplan",
    "instructions": [
        frbc("2024-10-27T02:30:00+02:00", "hold", 0.0),
        frbc("2024-10-27T00:00:00+02:00", "charge", 0.5),
        ombc("2024-10-27T01:00:00+02:00", "heat"),
        frbc("2024-10-27T02:30:00+01:00", "discharge", 1.0),
        ombc("2024-10-27T06:00:00+01:00", "idle"),
        {**CONTROL["DDBCInstruction"][1], "execution_time": "2024-10-27T04:00:00+01:00"},
        {**CONTROL["PPBCScheduleInstruction"][1], "execution_time": "2024-10-27T03:00:00+01:00"},
        {
            **CONTROL["PPBCStartInterruptionInstruction"][1],
            "execution_time": "2024-10-27T05:00:00+01:00",
        },
        {
            **CONTROL["PPBCEndInterruptionInstruction"][1],
            "execution_time": "2024-10-27T05:30:00+01:00",
        },
        {**CONTROL["PEBCInstruction"][1], "execution_time": "2024-10-27T00:00:00+02:00"},
    ],
}

# PEBC only: the plan ends with the longest envelope; P1D crosses the change of time.
ENVELOPES = {
    "id": "plan-envelopes",
    "generated_at": "2024-10-26T12:00:00Z",
    "instructions": [
        pebc("2024-10-26T22:00:00Z", "PT4H", "PT2H"),
        pebc("2024-10-26T12:00:00+02:00", "P1D", resource="grid2"),
        pebc("2024-10-27T01:00:00Z", "PT30M"),
    ],
}

# Equal execution times: the sort is stable, min and max keep the first.
TIES = {
    "id": "plan-ties",
    "generated_at": "2024-06-15T00:00:00Z",
    "instructions": [
        frbc("2024-06-15T12:00:00+02:00", "a", 0.1),
        frbc("2024-06-15T10:00:00Z", "b", 0.2),
        ombc("2024-06-15T12:00:00+02:00", "c"),
        frbc("2024-06-15T08:00:00Z", "d", 0.3),
        {**frbc("2024-06-15T08:00:00Z", "e", 0.4), "id": "battery1"},
        {**frbc("2024-06-15T07:00:00Z", "f", 0.5), "id": None, "resource_id": None},
    ],
}

EMPTY = {"id": "plan-empty", "generated_at": "2024-06-15T00:00:00Z", "instructions": []}

PLANS: dict[str, dict[str, Any]] = {
    "day": DAY,
    "envelopes": ENVELOPES,
    "ties": TIES,
    "empty": EMPTY,
}

MINIMAL = {"id": "p", "generated_at": "2024-06-15T00:00:00Z", "instructions": []}


def _plan_inputs() -> list[tuple[str, Any]]:
    one = frbc("2024-06-15T12:00:00Z", "charge", 0.5)
    instance = _instance(emplan.FRBCInstruction, one)
    return [
        ("unknown tag", {**MINIMAL, "instructions": [{**one, "type": "XInstruction"}]}),
        (
            "missing tag",
            {**MINIMAL, "instructions": [{k: v for k, v in one.items() if k != "type"}]},
        ),
        ("int tag", {**MINIMAL, "instructions": [{**one, "type": 5}]}),
        ("tag of a status", {**MINIMAL, "instructions": [{**one, "type": "OMBCStatus"}]}),
        ("instruction not a dict", {**MINIMAL, "instructions": ["x"]}),
        ("instruction instance", {**MINIMAL, "instructions": [instance]}),
        (
            "status instance",
            {**MINIMAL, "instructions": [_instance(emplan.OMBCStatus, CONTROL["OMBCStatus"][1])]},
        ),
        ("invalid inside", {**MINIMAL, "instructions": [{**one, "operation_mode_factor": 2}]}),
        ("tag without fields", {**MINIMAL, "instructions": [{"type": "FRBCInstruction"}]}),
        ("instructions tuple", {**MINIMAL, "instructions": (one,)}),
        ("instructions dict", {**MINIMAL, "instructions": {"a": one}}),
        (
            "two resource ids",
            {
                **MINIMAL,
                "instructions": [
                    frbc("2024-06-15T12:00:00Z", "charge", 0.5, "battery1"),
                    frbc("2024-06-15T13:00:00Z", "hold", 0.0, "battery2"),
                ],
            },
        ),
        ("day", DAY),
        ("envelopes", ENVELOPES),
        ("ties", TIES),
    ]


def validate_status(ctx: dict[str, Any], data: Any, kind: str) -> dict[str, Any]:
    """Validate ``{"status": data}`` with ``StatusHolder``: ``python``, ``strict`` or ``json``."""
    with _call(ctx):
        try:
            if kind == "json":
                holder = StatusHolder.model_validate_json(data)
            else:
                holder = StatusHolder.model_validate(
                    {"status": _decode(data)}, strict=kind == "strict"
                )
        except ValidationError as error:
            return {"error": error_outcome(error)}
        return {"ok": outcome(holder)}


def _state(plan: emplan.EnergyManagementPlan) -> dict[str, Any]:
    return {
        "valid_from": encode(plan.valid_from),
        "valid_until": encode(plan.valid_until),
        "instructions": encode(plan.instructions),
    }


def plan_method(ctx: dict[str, Any], data: Any, method: str, args: list[Any]) -> dict[str, Any]:
    """Call ``method`` with ``args`` on the plan validated from ``data``.

    The result (or the exception the method raises, as class and message) and the state of the
    plan after the call: ``valid_from``, ``valid_until`` and the instructions.
    """
    with _call(ctx):
        plan = emplan.EnergyManagementPlan.model_validate(_decode(data))
        decoded = [_decode(arg) for arg in args]
        try:
            out: dict[str, Any] = {"result": encode(getattr(plan, method)(*decoded))}
        except (AttributeError, TypeError, ValueError) as error:
            out = {"raised": [type(error).__name__, str(error)]}
        out["state"] = _state(plan)
        return out


def constructed_plan_method(
    ctx: dict[str, Any], data: Any, method: str, args: list[Any]
) -> dict[str, Any]:
    """``plan_method`` on ``EnergyManagementPlan.model_construct(**data)``.

    ``instructions`` holds a value of any type, which the methods iterate and change as
    Python does.
    """
    with _call(ctx):
        plan = emplan.EnergyManagementPlan.model_construct(**_decode(data))
        decoded = [_decode(arg) for arg in args]
        try:
            out: dict[str, Any] = {"result": encode(getattr(plan, method)(*decoded))}
        except (AttributeError, TypeError, ValueError) as error:
            out = {"raised": [type(error).__name__, str(error)]}
        out["state"] = _state(plan)
        return out


def _constructed_method_case() -> Case:
    case = Case(
        f"{FOLDER}/constructed_plan_method",
        constructed_plan_method,
        "The methods of an EnergyManagementPlan made by model_construct, whose instructions "
        "are a tuple, dict, set, str, bytes, None or a model instance: Python iterates them "
        "(a model by its attributes not starting with '_'), "
        "and append, sort and clear exist only where the type has them.",
    )
    one = _instance(emplan.FRBCInstruction, frbc("2024-06-15T12:00:00Z", "charge", 0.5))
    two = _instance(emplan.OMBCInstruction, ombc("2024-06-15T13:00:00Z", "heat"))
    power = emplan.PowerValue(
        commodity_quantity=emplan.CommodityQuantity.ELECTRIC_POWER_L1, value=1
    )
    # model_copy(update=...) puts a name that is no field into __dict__; iteration skips
    # the names starting with "_".
    hidden = construct(emplan.PowerValue).model_copy(update={"_hidden": 5})
    now = _at("2024-06-15T12:30:00Z")
    for label, instructions in (
        ("empty tuple", ()),
        ("tuple", (one, two)),
        ("empty dict", {}),
        ("dict", {"a": one}),
        ("empty set", set()),
        ("frozenset", frozenset({"a"})),
        ("empty str", ""),
        ("str", "ab"),
        ("bytes", b"x"),
        ("None", None),
        ("int", 0),
        ("model", power),
        ("model with a hidden attribute", hidden),
        # instructions.clear() of a plan is EnergyManagementPlan.clear().
        ("plan", construct(emplan.EnergyManagementPlan, instructions=[one])),
        (
            "plan of a plan",
            construct(
                emplan.EnergyManagementPlan,
                instructions=construct(emplan.EnergyManagementPlan, instructions={"a": 1}),
            ),
        ),
        ("plan of a tuple", construct(emplan.EnergyManagementPlan, instructions=(one,))),
        # resource_id is self.id.rsplit("@", 1)[0] if self.id else "".
        (
            "instruction with an int id",
            [construct(emplan.OMBCInstruction, id=2, execution_time=now)],
        ),
        (
            "instruction with a bytes id",
            [construct(emplan.OMBCInstruction, id=b"x@y", execution_time=now)],
        ),
        *DATE_OBJECTS,
    ):
        data = encode({"id": "p", "instructions": instructions})
        for method, args in (
            ("get_resources", []),
            ("clear", []),
            ("add_instruction", [one]),
            ("get_active_instructions", [now]),
            ("get_next_instruction", [now]),
            ("get_instructions_for_resource", ["battery1"]),
            ("_update_time_range", []),
        ):
            case.call(f"{label} {method}", UTC_CTX, data, method, [encode(arg) for arg in args])
    return case


def _status_case() -> Case:
    case = Case(
        f"{FOLDER}/validate_status",
        validate_status,
        "The union ResourceStatus in a field: each status class by its tag, tags that are "
        "missing, unknown or no string, inputs that are no dict, and instances.",
    )
    statuses = {
        "PowerMeasurement": {
            "measurement_timestamp": "2024-10-27T02:30:00+01:00",
            "values": [{"commodity_quantity": "ELECTRIC.POWER.L1", "value": 230.5}],
        },
        "EnergyMeasurement": CONTROL["FRBCEnergyStatus"][1]["import_total"],
        "PPBCPowerProfileStatus": CONTROL["PPBCPowerProfileStatus"][1],
        "OMBCStatus": CONTROL["OMBCStatus"][1],
        "FRBCActuatorStatus": CONTROL["FRBCActuatorStatus"][1],
        "FRBCEnergyStatus": CONTROL["FRBCEnergyStatus"][1],
        "FRBCStorageStatus": CONTROL["FRBCStorageStatus"][1],
        "FRBCTimerStatus": CONTROL["FRBCTimerStatus"][1],
        "DDBCActuatorStatus": CONTROL["DDBCActuatorStatus"][1],
    }
    for name, data in statuses.items():
        data = {**data, "type": name}
        for kind in ("python", "strict"):
            case.call(f"{name} {kind}", BERLIN_CTX, encode(data), kind)
        case.call(f"{name} json", BERLIN_CTX, '{"status": %s}' % json.dumps(data), "json")
    ombc_status = CONTROL["OMBCStatus"][1]
    for label, data in (
        ("missing tag", {k: v for k, v in ombc_status.items() if k != "type"}),
        ("unknown tag", {**ombc_status, "type": "Other"}),
        ("int tag", {**ombc_status, "type": 1}),
        ("instruction tag", {**ombc_status, "type": "OMBCInstruction"}),
        ("wrong fields", {"type": "FRBCStorageStatus", "present_fill_level": "x"}),
        ("not a dict", "OMBCStatus"),
        ("None", None),
        ("list", [ombc_status]),
    ):
        case.call(f"{label} python", UTC_CTX, encode(data), "python")
    case.call("missing tag json", UTC_CTX, '{"status": {"active_operation_mode_id": "x"}}', "json")
    case.call("unknown tag json", UTC_CTX, '{"status": {"type": "Other"}}', "json")
    instance = _instance(emplan.OMBCStatus, ombc_status)
    case.call("instance python", UTC_CTX, encode(instance), "python")
    case.call("instance strict", UTC_CTX, encode(instance), "strict")
    other = _instance(emplan.Timer, CONTROL["OMBCSystemDefinition"][1]["timers"][0])
    case.call("other instance python", UTC_CTX, encode(other), "python")
    return case


NOWS = [
    ("now none", None),
    ("before", "2024-10-26T00:00:00Z"),
    ("first", "2024-10-27T00:00:00+02:00"),
    ("between", "2024-10-27T01:30:00+02:00"),
    ("first 02:30", "2024-10-27T02:30:00+02:00"),
    ("second 02:30", "2024-10-27T02:30:00+01:00"),
    ("envelope end", "2024-10-27T02:00:00Z"),
    ("late", "2024-10-27T23:00:00+01:00"),
    ("next day", "2024-10-28T12:00:00+01:00"),
    ("ties noon", "2024-06-15T10:00:00Z"),
    ("ties morning", "2024-06-15T08:00:00Z"),
    # A date-time the field accepts but whose timestamp() raises ValueError: the methods
    # raise it only where they compare it (not for a plan without instructions).
    ("offset +24:00", "2024-01-01T12:00:00+24:00"),
]


def _method_case() -> Case:
    case = Case(
        f"{FOLDER}/plan_method",
        plan_method,
        "The methods of EnergyManagementPlan on plans of a day across the change to winter "
        "time, of PEBC instructions with an end, of equal execution times and without "
        "instructions: the result and the state of the plan after the call.",
    )

    def call(label: str, ctx: dict[str, Any], plan: str, method: str, *args: Any) -> None:
        case.call(
            f"{plan} {method} {label}", ctx, encode(PLANS[plan]), method, [encode(a) for a in args]
        )

    added = {
        "frbc": _instance(
            emplan.FRBCInstruction, frbc("2024-10-27T02:45:00+01:00", "charge", 0.25)
        ),
        "pebc": _instance(emplan.PEBCInstruction, pebc("2024-10-27T03:00:00+01:00", "PT1H", "P1D")),
        # A start in the zone Europe/Berlin (not an offset) the day before the change to
        # winter time: the sum of P1D is 86,400 seconds, so the end is 24 hours later
        # (11:00 on the wall clock), not one calendar day.
        "pebc zone": _instance(
            emplan.PEBCInstruction,
            {
                **pebc("2024-10-26T12:00:00+02:00", "P1D"),
                "execution_time": _zoned(2024, 10, 26, 12),
            },
        ),
        "tie": _instance(emplan.FRBCInstruction, frbc("2024-06-15T12:00:00+02:00", "z", 0.9)),
        "early": _instance(emplan.OMBCInstruction, ombc("2024-01-01T00:00:00Z", "heat")),
    }
    for plan in PLANS:
        for ctx, zone in ((UTC_CTX, "UTC"), (BERLIN_CTX, "Berlin")):
            call(zone, ctx, plan, "get_resources")
            call(zone, ctx, plan, "clear")
        for name, instruction in added.items():
            call(name, BERLIN_CTX, plan, "add_instruction", instruction)
        call(
            "dict", BERLIN_CTX, plan, "add_instruction", frbc("2024-10-27T02:45:00+01:00", "x", 0.1)
        )
        call("none", BERLIN_CTX, plan, "add_instruction", None)
        for label, now in NOWS:
            at = None if now is None else _at(now)
            for method in ("get_active_instructions", "get_next_instruction"):
                call(label, BERLIN_CTX, plan, method, at)
        for resource in ("battery1", "heatpump", "grid", "missing", "", "dishwasher@x"):
            call(repr(resource), UTC_CTX, plan, "get_instructions_for_resource", resource)
    call(
        "in Berlin",
        BERLIN_CTX,
        "day",
        "get_active_instructions",
        _at("2024-10-27T02:59:59.999999+02:00"),
    )
    call("int", UTC_CTX, "ties", "get_instructions_for_resource", 5)
    # `_update_time_range` directly: on a plan without instructions it resets the bounds
    # (valid_from to now, valid_until to None), a branch the public methods do not reach.
    for plan in PLANS:
        call("Berlin", BERLIN_CTX, plan, "_update_time_range")
    bounded = {
        **EMPTY,
        "valid_from": "2024-06-15T00:00:00Z",
        "valid_until": "2024-06-16T00:00:00Z",
    }
    for ctx, zone in ((UTC_CTX, "UTC"), (BERLIN_CTX, "Berlin")):
        case.call(
            f"empty with bounds _update_time_range {zone}",
            ctx,
            encode(bounded),
            "_update_time_range",
            [],
        )
    return case


def record() -> list[Case]:
    """Record the cases of the plan and of ResourceStatus."""
    with _bundled_zone_data(), _frozen_clock(), counted_uuids():
        cases = [
            validate_case(
                FOLDER,
                "EnergyManagementPlan",
                MINIMAL,
                DAY,
                _plan_inputs(),
                proven_declarations([*LEAF, *CONTROL]),
            ),
            dump_case(
                FOLDER, [(name, "EnergyManagementPlan", plan) for name, plan in PLANS.items()]
            ),
            _status_case(),
            _method_case(),
            _constructed_method_case(),
        ]
        cases += describe_case(FOLDER, ["EnergyManagementPlan"], [])
        return cases
