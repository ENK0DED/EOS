"""Tests that the pydantic cases record no value whose order depends on an address or a .pyc.

CPython hashes a NaN by its address, so a set that holds a NaN next to another item
iterates in an order that changes from object to object. A set display of three or more
constants compiles to a frozenset constant, whose items the ``.pyc`` stores in the order of
the process that wrote it; a set built from a list at run time does not depend on it.
"""

import ast
import json
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parent.parent
TARGETS = ["parity/targets/pydanticfeatures.py", "parity/targets/pydanticmodels.py"]
GOLDEN = sorted((ROOT / "parity/golden/pydantic").rglob("*.json"))


def _is_nan(node: Any) -> bool:
    """Whether ``node`` is the codec form of a NaN float."""
    if not (isinstance(node, dict) and "$f64" in node):
        return False
    bits = int(node["$f64"], 16)
    return (bits >> 52) & 0x7FF == 0x7FF and bits & ((1 << 52) - 1) != 0


def _holds_nan(node: Any) -> bool:
    """Whether ``node`` holds a NaN float anywhere."""
    if _is_nan(node):
        return True
    if isinstance(node, list):
        return any(_holds_nan(item) for item in node)
    if isinstance(node, dict):
        return any(_holds_nan(item) for item in node.values())
    return False


def _mixed_nan_sets(node: Any) -> int:
    """Count the encoded sets and frozensets that hold a NaN next to another item."""
    count = 0
    if isinstance(node, list):
        if node[:1] in (["set"], ["frozenset"]) and len(node) > 2:
            count += any(_holds_nan(item) for item in node[1:])
        count += sum(_mixed_nan_sets(item) for item in node)
    elif isinstance(node, dict):
        count += sum(_mixed_nan_sets(item) for item in node.values())
    return count


@pytest.mark.parametrize("golden", GOLDEN, ids=lambda path: str(path.relative_to(ROOT)))
def test_no_recorded_set_holds_a_nan_next_to_another_item(golden: Path) -> None:
    """A recorded set holds a NaN only alone."""
    calls = json.loads(golden.read_text(encoding="utf-8")).get("calls", [])
    assert [index for index, call in enumerate(calls) if _mixed_nan_sets(call)] == []


@pytest.mark.parametrize("target", TARGETS)
def test_no_set_display_compiles_to_a_frozenset_constant(target: Path) -> None:
    """Sets of three or more constants are built from lists at run time."""
    tree = ast.parse((ROOT / target).read_text(encoding="utf-8"))
    displays = [
        node.lineno
        for node in ast.walk(tree)
        if isinstance(node, ast.Set)
        and len(node.elts) > 2
        and all(isinstance(item, (ast.Constant, ast.UnaryOp)) for item in node.elts)
    ]
    assert displays == []
