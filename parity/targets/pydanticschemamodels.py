"""Golden cases of pydantic 2.14.4's JSON Schema of date-free models of EOS.

``rust/crates/eos-pydantic-schema`` re-declares the twelve models of
``parity/targets/pydanticmodels.py`` and replays ``model_json_schema`` of each in both
modes, ``models_json_schema`` over all of them, and FastAPI 0.162.0's ``get_definitions``
over all of them as FastAPI calls it for an OpenAPI document: one ``ModelField`` per
model and mode, with ``separate_input_output_schemas``. The results are recorded as
``parity/targets/pydanticschemafeatures.py`` records them.
"""

import enum
import typing
from typing import Any, Optional

from pydantic import BaseModel, Field
from pydantic.fields import FieldInfo
from pydantic.json_schema import models_json_schema as pydantic_models_json_schema

from fastapi._compat.v2 import ModelField
from fastapi._compat.v2 import get_definitions as fastapi_get_definitions
from fastapi._compat.v2 import get_schema_from_model_field
from parity.case import Case
from parity.targets.pydanticmodels import MODELS
from parity.targets.pydanticschemafeatures import outcome


def _classes() -> dict[str, type]:
    """Return the models of ``MODELS`` and every model and enum their fields reach."""
    found: dict[str, type] = {}

    def visit(annotation: Any) -> None:
        if isinstance(annotation, type) and issubclass(annotation, (BaseModel, enum.Enum)):
            if annotation.__name__ in found:
                return
            found[annotation.__name__] = annotation
            if issubclass(annotation, BaseModel):
                for field in annotation.model_fields.values():
                    visit(field.annotation)
                for computed in annotation.model_computed_fields.values():
                    visit(computed.return_type)
            return
        for argument in typing.get_args(annotation):
            visit(argument)

    for model in MODELS.values():
        visit(model)
    return found


def model_json_schema(model: str, mode: str, by_alias: Optional[bool]) -> dict[str, Any]:
    """``Model.model_json_schema(mode=mode, by_alias=by_alias)`` of a model of ``MODELS``."""
    return outcome(lambda: MODELS[model].model_json_schema(mode=mode, by_alias=by_alias))  # type: ignore[arg-type]


def models_json_schema(models: list[list[str]]) -> dict[str, Any]:
    """``models_json_schema`` of ``(model, mode)`` pairs of ``MODELS``."""
    pairs: list[Any] = [(MODELS[name], mode) for name, mode in models]

    def produce() -> Any:
        schemas, definitions = pydantic_models_json_schema(pairs)
        return {"schemas": [schemas[pair] for pair in pairs], "definitions": definitions}

    return outcome(produce)


def get_definitions(models: list[list[str]], separate_input_output_schemas: bool) -> dict[str, Any]:
    """FastAPI's ``get_definitions`` of a body field of each ``(model, mode)``.

    The result holds ``get_schema_from_model_field`` of each field and the definitions.
    """

    def produce() -> Any:
        fields = []
        for name, mode in models:
            info = FieldInfo.from_annotated_attribute(MODELS[name], Field())
            fields.append(ModelField(field_info=info, name=name, mode=mode))  # type: ignore[arg-type]
        mapping, definitions = fastapi_get_definitions(
            fields=fields,
            model_name_map={},
            separate_input_output_schemas=separate_input_output_schemas,
        )
        schemas = [
            get_schema_from_model_field(
                field=field,
                model_name_map={},
                field_mapping=mapping,
                separate_input_output_schemas=separate_input_output_schemas,
            )
            for field in fields
        ]
        return {"fields": schemas, "definitions": definitions}

    return outcome(produce)


def describe_classes() -> dict[str, dict[str, Optional[str]]]:
    """``__module__``, ``__qualname__`` and ``__doc__`` of the models and the classes they reach."""
    return {
        key: {"module": cls.__module__, "qualname": cls.__qualname__, "doc": cls.__doc__}
        for key, cls in _classes().items()
    }


def record() -> list[Case]:
    """Record the cases of the EOS models."""
    schemas = Case(
        "pydanticschema/models/model_json_schema",
        model_json_schema,
        "model_json_schema of each date-free EOS model in both modes, and with by_alias=False.",
    )
    for name in MODELS:
        for mode in ("validation", "serialization"):
            schemas.call(f"{name} {mode}", name, mode, None)
            schemas.call(f"{name} {mode} by_alias=False", name, mode, False)

    every = [[name, mode] for name in MODELS for mode in ("validation", "serialization")]
    many = Case(
        "pydanticschema/models/models_json_schema",
        models_json_schema,
        "models_json_schema over every model in both modes.",
    )
    many.call("every model, both modes", every)

    definitions = Case(
        "pydanticschema/models/get_definitions",
        get_definitions,
        "FastAPI's get_definitions over a body field of every model in both modes, as for an "
        "OpenAPI document, with and without separate input and output schemas.",
    )
    definitions.call("every model, both modes", every, True)
    definitions.call("every model, both modes, one schema", every, False)
    definitions.call("validation only", [[name, "validation"] for name in MODELS], True)

    facts = Case(
        "pydanticschema/models/describe_classes",
        describe_classes,
        "The module, qualified name and docstring of each model and of the models and enums "
        "their fields reach: what the Rust registry states.",
    )
    facts.call("all classes")
    return [schemas, many, definitions, facts]
