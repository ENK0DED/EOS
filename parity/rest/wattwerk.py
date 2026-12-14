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


def _object(**fields: Any) -> dict[str, Any]:
    return {"type": "object", "required": list(fields), "properties": fields}


def _array(items: dict[str, Any]) -> dict[str, Any]:
    return {"type": "array", "items": items}


def _models(document: dict[str, Any]) -> None:
    text = {"type": "string"}
    optional = {"type": ["string", "null"]}
    label = {"label": text, "value": {"type": "number"}, "unit": text}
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
        metrics=_array(_object(**label, baseline={"type": ["number", "null"]})),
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
                    "schema": _object(status={"type": "integer"}, title=text, detail=text)
                }
            },
        }

    for path in ("/v1/prediction/update", "/v1/prediction/update/{provider_id}"):
        document["paths"][path]["post"]["responses"]["503"] = problem(
            "Weather forecast unavailable after configured alternatives"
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
    _models(document)
    return json.dumps(document, separators=(",", ":"), ensure_ascii=False).encode()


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
        if target not in ("/openapi.json", "/v1/config") and not target.startswith("/v1/config/"):
            continue
        original = fmt.decode_bytes(response["body"], fmt.ROOT_TOKEN)
        if target == "/openapi.json":
            if exchange["request"]["method"] == "HEAD":
                for pair in response["headers"]:
                    if pair[0].lower() == "content-length":
                        pair[1] = str(len(openapi((ROOT / "openapi.json").read_bytes())))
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
    DOCUMENT.write_bytes(openapi((ROOT / "openapi.json").read_bytes()))
