"""Generate Wattwerk's OpenAPI document and project the intentional API differences.

The reference recordings stay untouched. Run python -m parity.rest.wattwerk
to rebuild the static document and --wattwerk in the REST replay to verify it.
"""

import json
from pathlib import Path
from typing import Any

from parity.rest import format as fmt

ROOT = Path(__file__).resolve().parents[2]
DOCUMENT = ROOT / "rust/crates/eos-http/data/openapi.json"
PROVIDERS = ["SQLite", "NoDB"]
MODEL_IDS = ["adaptive-pv", "residual-load", "presence", "thermal"]
ACTIONS = ["retrain", "reset"]
# Answers name the settings in effect with it, see rust/PORTING.md.
SETTINGS_HEADER = "X-Wattwerk-Settings"


def _object(**fields: Any) -> dict[str, Any]:
    return {"type": "object", "required": list(fields), "properties": fields}


def _array(items: dict[str, Any]) -> dict[str, Any]:
    return {"type": "array", "items": items}


def _dashboard(schemas: dict[str, Any]) -> dict[str, Any]:
    """Keep the native appearance models next to their owner in the published document."""
    description = "Shared household appearance."
    schemas["EOSdashCommonSettings"]["properties"]["home"] = {
        "anyOf": [{"$ref": "#/components/schemas/WattwerkHome"}, {"type": "null"}],
        "default": None,
        "description": description,
    }
    home = {
        "type": "object",
        "title": "WattwerkHome",
        "description": description,
        "properties": {
            "shape": {
                "type": "string",
                "enum": ["row", "bungalow", "house", "villa", "apartment", "cabin", "castle"],
                "default": "house",
            },
            "facing": {
                "type": "string",
                "enum": ["N", "NE", "E", "SE", "S", "SW", "W", "NW"],
                "default": "S",
            },
            "garage": {"type": "boolean", "default": True},
            "solar_layout": {
                "type": "string",
                "enum": ["roof", "balcony", "both"],
                "default": "roof",
            },
            "balcony_panels": {"type": "integer", "minimum": 1, "maximum": 4, "default": 2},
            "hidden_equipment": {
                **_array(
                    {"type": "string", "enum": ["solar", "battery", "inverter", "heat", "vehicle"]}
                ),
                "maxItems": 5,
            },
            "cars": {**_array({"$ref": "#/components/schemas/WattwerkCar"}), "maxItems": 2},
        },
    }
    car = {
        "type": "object",
        "title": "WattwerkCar",
        "description": "Vehicle appearance on the driveway.",
        "required": ["vehicle_id"],
        "properties": {
            "vehicle_id": {"type": "string", "minLength": 1},
            "body": {
                "type": "string",
                "enum": ["hatchback", "sedan", "estate", "suv"],
                "default": "hatchback",
            },
            "paint": {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$", "default": "#347AC8"},
        },
    }
    result: dict[str, Any] = {}
    for name, schema in schemas.items():
        result[name] = schema
        if name == "EOSdashCommonSettings":
            result["WattwerkHome"] = home
            result["WattwerkCar"] = car
    return result


def _models(document: dict[str, Any]) -> None:
    text = {"type": "string"}
    optional = {"type": ["string", "null"]}
    label = {"code": text, "label": text, "value": {"type": "number"}, "unit": text}
    document["components"]["schemas"]["ForecastModel"] = _object(
        id={"type": "string", "enum": MODEL_IDS},
        state={
            "type": "string",
            "enum": ["disabled", "unavailable", "learning", "training", "ready", "error"],
        },
        reason=optional,
        fallback=optional,
        last_trained_at={**optional, "format": "date-time"},
        progress={
            "anyOf": [
                _object(completed={"type": "number"}, total={"type": "number"}, unit=text),
                {"type": "null"},
            ]
        },
        coverage=_array(_object(**label)),
        metrics=_array(
            _object(
                **label,
                scope=text,
                horizon_minutes={"type": ["integer", "null"]},
                pairs={"type": ["integer", "null"]},
                baseline={"type": ["number", "null"]},
            )
        ),
        actions=_array({"type": "string", "enum": ACTIONS}),
    )
    document["components"]["schemas"]["ForecastModel"]["properties"]["diagnostics"] = _object(
        missing_areas=_array(text), insufficient_areas=_array(text), stale_areas=_array(text)
    )
    fields = document["components"]["schemas"]["ForecastModel"]["properties"]
    fields["accuracy_history"] = _array(
        _object(
            horizon_minutes={"type": "integer"},
            n={"type": "integer"},
            days={"type": "integer"},
            adaptive_mae_w={"type": "number"},
            raw_mae_w={"type": "number"},
            target_from_ms={"type": "integer", "description": "First target start in Unix ms"},
            target_until_ms={"type": "integer", "description": "Last target start in Unix ms"},
        )
    )
    fields["accuracy_history"]["description"] = (
        "Paired whole-plant errors per lead time over up to 730 UTC calendar days."
    )
    response = {
        "description": "Current model state",
        "content": {
            "application/json": {
                "schema": _object(
                    models=_array({"$ref": "#/components/schemas/ForecastModel"}),
                    weather=_object(
                        state={
                            "type": "string",
                            "enum": [
                                "disabled",
                                "import",
                                "waiting",
                                "ready",
                                "fallback",
                                "stale",
                                "error",
                            ],
                        },
                        provider=optional,
                        active_provider=optional,
                        last_success_at={**optional, "format": "date-time"},
                        coverage_end={**optional, "format": "date-time"},
                        remaining_hours={"type": ["number", "null"]},
                        reason=optional,
                    ),
                    price_forecast=_object(
                        provider=optional,
                        uses_price_history={"type": "boolean"},
                        benchmark_source=text,
                        last_fit={
                            "anyOf": [
                                _object(
                                    samples={"type": "integer"},
                                    interval_seconds={"type": "integer"},
                                    forecast_slots={"type": "integer"},
                                ),
                                {"type": "null"},
                            ],
                        },
                        lookback_days={"type": "integer"},
                        keep_history={"type": "boolean"},
                        benchmark=_array(
                            _object(days={"type": "integer"}, mae_eur_mwh={"type": "number"})
                        ),
                    ),
                ),
            }
        },
    }

    def problem(description: str) -> dict[str, Any]:
        return {
            "description": description,
            "content": {
                "application/problem+json": {
                    "schema": {"$ref": "#/components/schemas/ProblemDetails"}
                }
            },
        }

    for path in ("/v1/prediction/update", "/v1/prediction/update/{provider_id}"):
        document["paths"][path]["post"]["responses"]["503"] = problem(
            "Prediction update failed, also with the configured weather alternatives"
        )
    document["paths"]["/v1/models"] = {
        "get": {"summary": "Inspect forecast models", "responses": {"200": response}}
    }
    document["paths"]["/v1/models/{id}/{action}"] = {
        "post": {
            "summary": "Manage one model",
            "parameters": [
                {
                    "name": name,
                    "in": "path",
                    "required": True,
                    "schema": {"type": "string", "enum": ids},
                }
                for name, ids in (("id", MODEL_IDS), ("action", ACTIONS))
            ],
            "requestBody": {
                "required": True,
                "content": {
                    "application/json": {
                        "schema": {
                            "oneOf": [
                                {"type": "object", "maxProperties": 0, "title": "Retrain"},
                                {
                                    **_object(confirm={"const": True}),
                                    "additionalProperties": False,
                                    "title": "Reset",
                                },
                            ],
                        },
                        "examples": {
                            "retrain": {"value": {}},
                            "reset": {"value": {"confirm": True}},
                        },
                    }
                },
            },
            "description": "Use an advertised action. Reset requires explicit confirmation.",
            "responses": {
                "200": response,
                "404": problem("Unknown model or action"),
                "409": problem("Action unavailable"),
                "415": problem("Use application/json"),
                "422": problem("Invalid request or missing confirmation"),
            },
        }
    }


def _runtime(document: dict[str, Any]) -> None:
    """Describe native observations, bounded write receipts and numeric transfers."""
    text = {"type": "string"}
    timestamp = {"type": ["string", "null"], "format": "date-time"}
    count = {"type": "integer", "minimum": 0}
    flag = {"type": "boolean"}
    receipt = _object(
        id=text,
        operation=text,
        state={"enum": ["queued", "running", "completed", "failed"]},
        accepted_at=timestamp,
        finished_at=timestamp,
    )
    status = _object(
        started_at=text,
        revision=count,
        queued=count,
        draining=flag,
        storage=_object(
            active=text, requested=text, folder_changed=flag, restart_required=flag, pending=count
        ),
        jobs=_array(
            _object(
                name=text,
                running=flag,
                runs=count,
                failed=flag,
                **dict.fromkeys(
                    ("interval_s", "last_duration_s", "last_seen_s", "due_in_s"),
                    {"type": ["number", "null"]},
                ),
            )
        ),
        operations=_array(receipt),
    )
    status["properties"].update(
        dict.fromkeys(
            (
                "settings_unreadable",
                "storage_imported",
                "network_unsupported",
                "database_failed",
                "solar",
                "utc_fallback",
                "probe_bound",
                "dashboard",
                "writable",
                "save_failed",
                "settings_saved",
                "settings_pending",
                "settings_autosave",
            ),
            flag,
        ),
        **dict.fromkeys(
            (
                "last_save_at",
                "last_run_at",
                "last_dispatch_at",
                "last_notification_at",
                "last_acquisition_at",
            ),
            timestamp,
        ),
        **dict.fromkeys(("missed_notifications", "mapping_errors", "dispatch_errors"), count),
        running={"type": ["string", "null"]},
        stage={
            "enum": [
                "IDLE",
                "DATA_ACQUISITION",
                "FORECAST_RETRIEVAL",
                "OPTIMIZATION",
                "CONTROL_DISPATCH",
            ]
        },
        provider_capabilities=_array(
            _object(id=text, enabled=flag, price_history=flag, **{"import": flag})
        ),
        providers=_array(
            _object(id=text, updated_at=timestamp, failure={"type": ["string", "null"]})
        ),
    )
    report = _object(
        zone=text,
        state={"enum": ["insufficient", "observed"]},
        basis={"const": "delivered_heat"},
        observation_only={"const": True},
    )
    report["properties"].update(
        source=text,
        reason=text,
        channels=_array(text),
        start=timestamp,
        end=timestamp,
        examined=count,
        negative=count,
        usable=count,
        training=count,
        validation=count,
        candidate={"type": "number"},
        persistence={"type": "number"},
        configured={"type": ["number", "null"]},
        parameters=_object(
            **dict.fromkeys(("loss", "exchange", "capacity_ratio", "gain"), {"type": "number"})
        ),
    )
    paths = document["paths"]
    for path, param, schema, description in [
        ("/v1/runtime", None, status, "Current process, queue and storage health"),
        ("/v1/operations/{id}", "id", receipt, "Look up a write in the current process"),
        (
            "/v1/thermal/identification/{zone}",
            "zone",
            report,
            "Evaluate measured heat without changing the configured model",
        ),
    ]:
        responses = {
            "200": {"description": description, "content": {"application/json": {"schema": schema}}}
        }
        parameters = []
        if param:
            parameters.append({"name": param, "in": "path", "required": True, "schema": text})
            responses["404"] = {"description": "Unknown identifier"}
        paths[path] = {
            "get": {"summary": description, "parameters": parameters, "responses": responses}
        }
    document["components"]["schemas"]["ForecastModel"]["properties"]["zones"] = _array(text)
    tag = {
        "schema": text,
        "description": "Names the settings in effect. Valid until they change or the server restarts.",
    }
    for path, methods in paths.items():
        for method, operation in methods.items():
            if method not in ("put", "post", "delete") or not path.startswith("/v1/"):
                continue
            operation.setdefault("parameters", []).append(
                {
                    "name": "Idempotency-Key",
                    "in": "header",
                    "schema": {"type": "string", "pattern": "^[a-zA-Z0-9_-]{8,80}$"},
                    "description": "Process-local ID. Reuse returns 409 while retained. Check /v1/operations/{id} before retrying.",
                }
            )
            if path in ("/v1/measurement/dataframe", "/v1/prediction/import/{provider_id}"):
                operation["parameters"].append(
                    {
                        "name": "X-Wattwerk-Column",
                        "in": "header",
                        "schema": text,
                        "description": "Require a writable destination column.",
                    }
                )
            if path.startswith("/v1/config"):
                operation["parameters"].append(
                    {
                        "name": SETTINGS_HEADER,
                        "in": "header",
                        "schema": text,
                        "description": "Change nothing, with 412, unless the settings in effect are "
                        "still those of the answer that carried this value.",
                    }
                )
                operation["responses"]["200"].setdefault("headers", {})[SETTINGS_HEADER] = tag
            if method == "delete" and path in ("/v1/prediction/range", "/v1/measurement/range"):
                operation["parameters"].append(
                    {
                        "name": "Prefer",
                        "in": "header",
                        "schema": {"const": "return=minimal"},
                        "description": "Return a deletion receipt instead of the remaining series.",
                    }
                )
    paths["/v1/config"]["get"]["responses"]["200"].setdefault("headers", {})[SETTINGS_HEADER] = tag
    for key in ("view", "component"):
        paths["/v1/logging/log"]["get"]["parameters"].append(
            {
                "name": key,
                "in": "query",
                "schema": text,
                "description": "Use view=flat for level, time and message. Filter by component name.",
            }
        )


def _homeassistant(document: dict[str, Any]) -> None:
    """Describe the entities the settings pages offer."""
    text = {"type": "string"}
    optional = {"type": ["string", "null"]}
    entity = _object(
        entity_id=text,
        name={**text, "description": "Friendly name, else the entity id"},
        area={**optional, "description": "Room of the entity, else of its device"},
        device=optional,
        integration=optional,
        unit=optional,
        device_class=optional,
        state_class=optional,
        state={
            **text,
            "description": "For person and device_tracker only home, not_home, unknown or "
            "unavailable",
        },
        changed={**optional, "format": "date-time"},
    )
    energy = {
        "anyOf": [
            _object(
                energy_sources=_array({"type": "object"}),
                device_consumption=_array({"type": "object"}),
            ),
            {"type": "null"},
        ],
        "description": "Settings of the energy dashboard as Home Assistant stores them",
    }

    def problem(description: str) -> dict[str, Any]:
        return {
            "description": description,
            "content": {
                "application/problem+json": {
                    "schema": {"$ref": "#/components/schemas/ProblemDetails"}
                }
            },
        }

    document["paths"]["/v1/homeassistant/home"] = {
        "get": {
            "summary": "List the entities and energy settings of Home Assistant",
            "description": (
                "Read what the settings pages suggest a set-up from. Nothing changes in Home "
                "Assistant.\n\n"
                "Hidden and disabled entities, domains that EOS has no use for and entities whose "
                "state is a position are left out. Room, device, integration and energy settings "
                "are null if only the REST API of Home Assistant answers. The answer takes at most "
                "15 seconds."
            ),
            "responses": {
                "200": {
                    "description": "Entities sorted by their id",
                    "content": {
                        "application/json": {
                            "schema": _object(
                                entities=_array(entity),
                                energy=energy,
                                country={**optional, "description": "ISO 3166 code"},
                                currency={**optional, "description": "ISO 4217 code"},
                            )
                        }
                    },
                },
                "502": problem("Home Assistant did not tell its entities"),
                "503": problem("No access to Home Assistant"),
            },
        }
    }


def openapi(source: bytes) -> bytes:
    """Apply the native settings and dashboard operations to the reference API."""
    document = json.loads(source)
    count = {"type": ["integer", "null"], "minimum": 0}
    workload = _object(
        control_slots=count,
        tail_slots=count,
        forecast_slots=count,
        cycle_slots=count,
        warnings=_array({"type": "string"}),
        errors=_array({"type": "string"}),
    )
    # Unlike the reference, the process always replaces itself, also below an init process.
    document["paths"]["/v1/admin/server/restart"]["post"]["description"] = (
        "Restart the server.\n\n"
        "Save the state, answer and restart about five seconds later in the same process, so that "
        "a container goes on. A stop meanwhile replaces the restart."
    )
    document["paths"]["/v1/energy-management/workload"] = {
        "get": {
            "summary": "Estimate configured planning work before runtime overrides",
            "responses": {
                "200": {
                    "description": "Slot counts and limits without a forecast update or a plan",
                    "content": {"application/json": {"schema": workload}},
                }
            },
        }
    }
    schemas = document["components"]["schemas"]
    prediction = schemas["PredictionCommonSettings"]["properties"]
    prediction["price_lookback_days"] = {
        "type": "integer",
        "title": "Price Lookback Days",
        "minimum": 1,
        "maximum": 365,
        "default": 35,
        "description": "Days of price history used for extrapolation.",
    }
    prediction["keep_price_history"] = {
        "type": "boolean",
        "title": "Keep Price History",
        "default": False,
        "description": "Keep electricity prices and feed-in tariffs indefinitely in SQLite.",
    }
    prediction["weather_fallback_providers"] = {
        "type": "array",
        "items": {"type": "string", "enum": ["OpenMeteo", "BrightSky", "ClearOutside"]},
        "uniqueItems": True,
        "maxItems": 3,
        "title": "Weather Fallback Providers",
        "default": [],
        "description": "Online weather providers to try in order after the selected service.",
    }
    prediction["weather_max_age_hours"] = {
        "type": "integer",
        "minimum": 0,
        "maximum": 24,
        "title": "Weather Max Age Hours",
        "default": 0,
        "description": (
            "Maximum age of a previous forecast after provider failure, in hours. Zero disables reuse."
        ),
    }
    for mode in ("Input", "Output"):
        schema = schemas[f"DatabaseCommonSettings-{mode}"]
        schema["description"] = "SQLite storage for measurements and forecasts."
        fields = schema["properties"]
        provider = fields["provider"]
        provider["anyOf"][0]["enum"] = PROVIDERS
        provider["examples"] = ["SQLite"]
        provider["description"] = (
            "Select SQLite to persist records or NoDB to disable the database. "
            "Save and restart to apply this change. Existing history stays in its original folder."
        )
        fields["initial_load_window_h"]["description"] = (
            "Hours of recent history to preload, measured back from the latest stored timestamp. "
            "Null uses 48 hours. Zero skips preloading. Older records remain available on demand."
        )
    document["components"]["schemas"] = _dashboard(schemas)
    _models(document)
    _runtime(document)
    _homeassistant(document)
    return json.dumps(document, separators=(",", ":"), ensure_ascii=False).encode()


def recorded() -> bytes:
    """Return the document the reference answered, with the version it runs as.

    ``openapi.json`` of the repository has the version of its last build.
    """
    for exchange in fmt.load("a/docs")["exchanges"]:
        request = exchange["request"]
        if (request["method"], request["target"]) == ("GET", "/openapi.json"):
            return fmt.decode_bytes(exchange["response"]["body"], fmt.ROOT_TOKEN)
    raise ValueError("a/docs has no GET /openapi.json")


def load_case(name: str, *, native: bool) -> dict[str, Any]:
    """Apply only the expected native differences to a fresh copy of the recording."""
    case = fmt.load(name)
    if not native:
        return case
    for exchange in case["exchanges"]:
        target = exchange["request"]["target"]
        response = exchange["response"]
        if response["status"] != 200:
            continue
        # Recordings use identity bytes. The native server advertises negotiation
        # on large data reads even when a client does not request compression.
        path = target.partition("?")[0]
        headers = dict(response["headers"])
        if (
            exchange["request"]["method"] == "GET"
            and (
                path.startswith(("/v1/measurement/", "/v1/prediction/", "/v1/energy-management/"))
                or path == "/v1/models"
            )
            and headers.get("content-type") == "application/json"
            and "content-encoding" not in headers
            and len(fmt.decode_bytes(response["body"], fmt.ROOT_TOKEN)) >= 4096
        ):
            response["headers"].append(["vary", "Accept-Encoding"])
        if target not in ("/openapi.json", "/v1/config") and not target.startswith("/v1/config/"):
            continue
        original = fmt.decode_bytes(response["body"], fmt.ROOT_TOKEN)
        if target == "/openapi.json":
            if exchange["request"]["method"] == "HEAD":
                for pair in response["headers"]:
                    if pair[0].lower() == "content-length":
                        pair[1] = str(len(openapi(recorded())))
                continue
            updated = openapi(original)
        else:
            updated = original.replace(
                b'"providers":["LMDB","SQLite","NoDB"]', b'"providers":["SQLite","NoDB"]'
            )
        if updated != original:
            response["body"] = fmt.encode_bytes(updated, fmt.ROOT_TOKEN)
            for pair in response["headers"]:
                if pair[0].lower() == "content-length":
                    pair[1] = str(len(updated))
    return case


if __name__ == "__main__":
    DOCUMENT.write_bytes(openapi(recorded()))
