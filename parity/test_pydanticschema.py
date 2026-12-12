"""Tests of the error texts the pydantic JSON Schema targets record."""

import re
from pathlib import Path
from typing import Annotated, Any

import pytest
from pydantic import PlainValidator, TypeAdapter
from pydantic.errors import PydanticInvalidForJsonSchema

from parity.targets.pydanticschemafeatures import error_text


def _same(value: Any) -> Any:
    return value


def test_error_text_masks_the_function_address_of_the_validator_error() -> None:
    """The address in the function repr of ``PydanticInvalidForJsonSchema`` becomes ``0x?``."""
    adapter = TypeAdapter(Annotated[Path, PlainValidator(_same)])
    with pytest.raises(PydanticInvalidForJsonSchema) as caught:
        adapter.json_schema(mode="serialization")
    text = error_text(caught.value)
    assert "<function _same at 0x?>" in text
    assert re.search(r"0x[0-9a-f]+", text) is None


def test_error_text_keeps_the_text_of_another_error() -> None:
    """An address-like text in an error of another class is kept whole."""
    assert error_text(KeyError("literal at 0xabc>")) == "'literal at 0xabc>'"


def test_error_text_keeps_a_text_without_a_function_repr() -> None:
    """``PydanticInvalidForJsonSchema`` keeps an address outside a function repr."""
    error = PydanticInvalidForJsonSchema("literal at 0xabc>")
    assert error_text(error).startswith("literal at 0xabc>")
