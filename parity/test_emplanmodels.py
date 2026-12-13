"""Tests of the recorder of the plan models: a recording leaves its inputs as they were."""

import importlib
from typing import Any

import pytest

from parity.targets import TARGETS

EMPLAN_TARGETS = [name for name, target in TARGETS.items() if target.folder.startswith("emplan/")]


def _documents(module: str) -> list[dict[str, Any]]:
    cases = importlib.import_module(module).record()
    return [case.document({}) for case in cases]


@pytest.mark.parametrize("name", EMPLAN_TARGETS)
def test_recording_twice_in_one_process_gives_the_same_cases(name: str) -> None:
    # `accept_resource_id` pops `resource_id` from the dict it validates: a target that
    # validates its shared inputs in place records other inputs the second time.
    module = TARGETS[name].module
    assert _documents(module) == _documents(module)
