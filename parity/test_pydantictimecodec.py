"""Tests of the golden form of the date objects of pydantic's models."""

import datetime
from typing import Any

import pendulum
import pytest

from parity import pydantictimecodec
from parity.pydantictimecodec import decode, encode
from parity.targets.pydantictime import ENUMS, MODELS, DatetimeField, DateTimeField, NestedField


def test_a_model_instance_decodes_its_date_fields() -> None:
    """The fields of a model instance are decoded with the date tags, also when nested."""
    utc = DatetimeField(x=datetime.datetime(2024, 1, 1, 12, tzinfo=datetime.UTC))
    berlin = DateTimeField(x=pendulum.datetime(2024, 10, 27, 2, 30, tz="Europe/Berlin"))
    nested = NestedField(x=utc, y=berlin)
    for instance in (utc, berlin, nested):
        decoded = decode(encode(instance), MODELS, ENUMS)
        assert type(decoded) is type(instance)
        assert encode(decoded) == encode(instance)
    decoded = decode(encode(nested), MODELS, ENUMS)
    assert type(decoded.x.x) is datetime.datetime
    assert type(decoded.y.x) is type(berlin.x)
    assert decoded.model_fields_set == {"x", "y"}


def test_a_golden_form_that_does_not_give_the_value_back_is_refused(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """``encode`` decodes its golden form again and refuses one that loses the value."""

    def zero(value: Any, models: Any, enums: Any = None) -> pendulum.Duration:
        return pendulum.Duration(seconds=0)

    monkeypatch.setattr(pydantictimecodec, "decode", zero)
    with pytest.raises(TypeError, match="does not give back"):
        encode(pendulum.Duration(seconds=-1, microseconds=-2))
