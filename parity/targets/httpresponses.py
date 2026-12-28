"""Golden cases of the response side of the HTTP layer: serialization and error handlers.

A small FastAPI application (``APP``) with the exception handlers of
``akkudoktoreos.server.rest.error`` answers the shapes the handlers of EOS return:

- content without a response model (``response_model=None``): ``jsonable_encoder`` and
  ``JSONResponse`` (``json.dumps`` with ``allow_nan=False``, compact, UTF-8), models by
  alias, enums, bytes, keys that are no strings, and the values ``json.dumps`` refuses;
- content with a response model, explicit or from the return annotation:
  ``TypeAdapter.validate_python`` and ``dump_json`` (pydantic's JSON: floats, ``NaN``
  as ``null``), filtering by the model, and content the model refuses;
- the response classes the handlers return (``Response``, ``PlainTextResponse``,
  ``HTMLResponse``, ``JSONResponse``, ``RedirectResponse``) with their headers;
- the exceptions the handlers raise (``EOSProblem``, ``fastapi.HTTPException``,
  ``starlette.exceptions.HTTPException``, any other exception) and the log lines of
  ``error.py`` (level, message and exception class of each loguru record).

``answer`` records status, headers, body, the class of an exception the application
raises after answering (``ServerErrorMiddleware`` raises an unexpected exception again),
and the log lines: loguru's ``logger.exception(cause)`` records the exception being
handled (``EOSProblem`` for its cause), the message is ``str(cause)``; the endpoint
context of ``str(ResponseValidationError)`` (file, line and function of the Python
handler) is cut off. ``create_error_page`` is recorded on its own.
"""

import math
import uuid
from enum import Enum
from typing import Any, Optional

from fastapi import FastAPI, HTTPException
from fastapi.responses import HTMLResponse, JSONResponse, PlainTextResponse, RedirectResponse
from loguru import logger
from pydantic import BaseModel, ConfigDict, Field
from starlette.exceptions import HTTPException as StarletteHTTPException
from starlette.responses import Response

from akkudoktoreos.server.rest import error as rest_error
from parity.case import Case
from parity.targets.httprequests import asgi_answer


class Color(Enum):
    """An enum of str values."""

    RED = "red"


class Aliased(BaseModel):
    """A model with an alias."""

    model_config = ConfigDict(populate_by_name=True)

    value: int = Field(alias="Value")
    note: Optional[str] = None


class Public(BaseModel):
    """A response model with an alias."""

    a: int
    b: str = Field(alias="B")


class Private(Public):
    """A subclass of the response model with a field more."""

    hidden: str = "h"


_JSON_VALUES: dict[str, Any] = {
    "floats": lambda: {
        "values": [
            0.1,
            1e16,
            1e-7,
            -0.0,
            1e22,
            1.0,
            2.5e-5,
            123456789.123456789,
            5e-324,
            1.7976931348623157e308,
            100.0,
            1e15,
        ]
    },
    "ints": lambda: {"big": 2**70, "negative": -1, "flag": True, "none": None},
    "text": lambda: {"text": 'ä☀ \x00\x1f"\\/', "emoji": "😀"},
    "containers": lambda: {
        "tuple": (1, 2),
        "set": {3},
        "frozen": frozenset({4}),
        "nested": [[], {}],
    },
    "keys": lambda: {1: "int", None: "none", 1.5: "float"},
    "sa keys": lambda: {"_sa_instance_state": 1, "_sab": 2, "ok": 3},
    "enum": lambda: {"color": Color.RED},
    "model": lambda: Aliased.model_validate({"Value": 1}),
    "models nested": lambda: [
        Aliased.model_validate({"Value": 1}),
        {"x": Aliased.model_validate({"Value": 2, "note": "n"})},
    ],
    "bytes": lambda: {"data": b"abc"},
    "plain list": lambda: [1, "a", None],
    "string": lambda: "just text",
    "none": lambda: None,
    "nan": lambda: {"x": math.nan},
    "infinity": lambda: {"x": -math.inf},
    "bytes not utf-8": lambda: {"data": b"\xff"},
    "json response": lambda: JSONResponse({"a": 1}, status_code=201, headers={"X-Test": "1"}),
    "problem json": lambda: JSONResponse(
        content={"type": "about:blank"}, media_type="application/problem+json"
    ),
}

_MODEL_ROUTES: list[tuple[str, Any, Any]] = [
    ("filter dict", Public, lambda: {"a": 1, "B": "x", "extra": 2}),
    ("filter by name", Public, lambda: {"a": 1, "b": "x"}),
    ("subclass", Public, lambda: Private(a=1, B="x")),
    ("invalid", Public, lambda: {"a": "x", "B": "y"}),
    ("floats", list[float], lambda: [1, math.nan, math.inf, 0.1, 1e16, 1e-7, 2.5e-5]),
    ("dict bare", dict, lambda: {"x": 0.1, "y": 1e16, "z": b"ab", "e": Color.RED}),
    ("optional none", Optional[Public], lambda: None),
    ("list of str", list[str], lambda: ("a", "b")),
    ("model instance", Aliased, lambda: Aliased.model_validate({"Value": 3})),
    ("big int", dict[str, int], lambda: {"a": 2**70}),
]

_CLASSES: dict[str, Any] = {
    "plain": lambda: PlainTextResponse("text ä"),
    "html": lambda: HTMLResponse("<p>ä</p>", status_code=404),
    "empty": lambda: Response(),
    "pdf": lambda: Response(
        content=b"%PDF-1.4",
        media_type="application/pdf",
        headers={"Content-Disposition": 'inline; filename="optimization-genetic.pdf"'},
    ),
    "redirect": lambda: RedirectResponse(url="/docs"),
    "redirect 303 quoted": lambda: RedirectResponse(url="/eosdash/ä b?x=1 2#f", status_code=303),
    "redirect absolute": lambda: RedirectResponse(
        url="http://127.0.0.1:8504/eosdash/x", status_code=303
    ),
}


def _raise(error: Exception) -> Any:
    def handler() -> Any:
        raise error

    return handler


_RAISES: dict[str, Any] = {
    "problem": lambda: rest_error.EOSProblem(
        status=409, title="Conflict", detail="busy", type="/problems/busy"
    ),
    "problem with cause": lambda: rest_error.EOSProblem(
        status=500, title="Failed", detail="x", cause=ValueError("inner")
    ),
    "problem with report": lambda: rest_error.EOSProblem(
        422,
        "Planning failed",
        "x",
        report_id=uuid.UUID("0b9f6c1e-3c0a-4f0e-9a53-8f6f2f1c7d42"),
    ),
    "http": lambda: HTTPException(404, "Key 'x' is not available."),
    "http dict detail": lambda: HTTPException(400, detail={"a": 1}),
    "http headers": lambda: HTTPException(401, "no", headers={"WWW-Authenticate": "Basic"}),
    "http no detail": lambda: HTTPException(503),
    "starlette": lambda: StarletteHTTPException(418),
    "value error": lambda: ValueError("boom"),
    "key error": lambda: KeyError("k"),
}


def _build_app() -> FastAPI:
    app = FastAPI()
    for name, make in _JSON_VALUES.items():
        app.add_api_route(f"/json/{name}", _endpoint(make), methods=["GET"], response_model=None)
    for name, model, make in _MODEL_ROUTES:
        app.add_api_route(f"/model/{name}", _endpoint(make), methods=["GET"], response_model=model)
    for name, make in _CLASSES.items():
        app.add_api_route(f"/class/{name}", _endpoint(make), methods=["GET"], response_model=None)
    for name, make in _RAISES.items():
        app.add_api_route(
            f"/raise/{name}", _raising(make, sync=False), methods=["GET"], response_model=None
        )
        app.add_api_route(
            f"/raise-sync/{name}", _raising(make, sync=True), methods=["GET"], response_model=None
        )
    rest_error.register_problem_handlers(app)
    return app


def _endpoint(make: Any) -> Any:
    async def endpoint() -> Any:
        return make()

    return endpoint


def _raising(make: Any, sync: bool) -> Any:
    if sync:

        def endpoint_sync() -> Any:
            raise make()

        return endpoint_sync

    async def endpoint() -> Any:
        raise make()

    return endpoint


APP = _build_app()


def answer(method: str, target: bytes) -> dict[str, Any]:
    """Send one request to ``APP`` as uvicorn would and return the answer and the log.

    Args:
        method: The method.
        target: The request target (origin form).

    Returns:
        ``status``, ``headers`` (names and values as text), ``body``, ``raised`` (the class
        of an exception raised out of the application, or ``None``) and ``log`` (level,
        message and exception class of each loguru record).
    """
    lines: list[list[Optional[str]]] = []

    def sink(message: Any) -> None:
        record = message.record
        exception = record["exception"]
        lines.append(
            [
                record["level"].name,
                # The file, line and function of the endpoint (``str(ValidationException)``)
                # name this checkout: the text before them is recorded.
                record["message"].split('\n\n  File "')[0],
                type(exception.value).__name__ if exception is not None else None,
            ]
        )

    sink_id = logger.add(sink, level="DEBUG", format="{message}")
    try:
        status, headers, body, raised = asgi_answer(
            APP, method, target, [[b"host", b"localhost:8503"]], b""
        )
    finally:
        logger.remove(sink_id)
    return {"status": status, "headers": headers, "body": body, "raised": raised, "log": lines}


def create_error_page(
    status_code: str,
    error_title: str,
    error_message: str,
    error_details: str,
    link_url: Optional[str],
    link_label: str,
) -> str:
    """``akkudoktoreos.server.rest.error.create_error_page``.

    Args:
        status_code: The status code shown.
        error_title: The title (inserted unescaped).
        error_message: The message (escaped).
        error_details: The details (escaped).
        link_url: The target of the extra link, or ``None``.
        link_label: The label of the link (escaped).

    Returns:
        The page.
    """
    return rest_error.create_error_page(
        status_code=status_code,
        error_title=error_title,
        error_message=error_message,
        error_details=error_details,
        link_url=link_url,
        link_label=link_label,
    )


def _quote(name: str) -> bytes:
    return name.replace(" ", "%20").encode("ascii")


def _answer_case(name: str, description: str, prefix: str, names: list[str]) -> Case:
    case = Case(f"http/responses/answer_{name}", answer, description)
    for label in names:
        case.call(label, "GET", f"/{prefix}/".encode("ascii") + _quote(label))
    return case


def record() -> list[Case]:
    """Record the cases of the response side of the HTTP layer."""
    json_case = _answer_case(
        "json",
        "Content without a response model: jsonable_encoder and JSONResponse (floats as "
        "repr, big ints, non-ASCII text unescaped, tuples and sets as lists, keys that are "
        "no strings, keys starting with _sa dropped, enums, models by alias, bytes), and "
        "NaN, infinity and bytes that are no UTF-8 as unexpected exceptions.",
        "json",
        list(_JSON_VALUES),
    )
    model_case = _answer_case(
        "model",
        "Content with a response model: validated (from a dict by alias only, an instance "
        "of a subclass, invalid content as ResponseValidationError) and dumped as pydantic "
        "writes JSON (floats, NaN and infinity as null, bytes, enums, big ints).",
        "model",
        [name for name, _, _ in _MODEL_ROUTES],
    )
    classes_case = _answer_case(
        "classes",
        "Response classes: plain text, HTML, an empty Response, bytes with a media type and "
        "a header, redirects (307, 303 with a URL that needs quoting, absolute).",
        "class",
        list(_CLASSES),
    )
    raise_case = Case(
        "http/responses/answer_raise",
        answer,
        "Exceptions of async and sync handlers: EOSProblem (with and without cause), "
        "fastapi.HTTPException (text, dict and no detail, headers), Starlette's "
        "HTTPException, other exceptions; the problem documents and the log lines.",
    )
    for label in _RAISES:
        raise_case.call(f"{label}", "GET", b"/raise/" + _quote(label))
        raise_case.call(f"{label} (sync)", "GET", b"/raise-sync/" + _quote(label))
    page_case = Case(
        "http/responses/create_error_page",
        create_error_page,
        "The error page: placeholders replaced in order (the link first, then the status, "
        "the title unescaped, the message and details escaped), markup in the text, "
        "placeholder names in the values, an empty and a missing link.",
    )
    page_case.call("plain", "404", "Page Not Found", "URL is unknown.", "Unknown URL", None, "")
    page_case.call(
        "with link",
        "404",
        "Page Not Found",
        "URL is unknown: 'http://x/a?b=<c>&d=\"e\"'.",
        "Unknown URL",
        "http://127.0.0.1:8504/",
        "Open EOSdash",
    )
    page_case.call("empty link", "500", "T", "m", "d", "", "label")
    page_case.call(
        "markup and quotes",
        "500",
        "<b>Title</b>",
        "<script>alert('x')</script>",
        "a & b \"c\" 'd'",
        "/x?a=1&b='2'\"",
        "<i>label</i>",
    )
    page_case.call(
        "placeholder names in values",
        "STATUS_CODE",
        "ERROR_MESSAGE ERROR_DETAILS",
        "ERROR_DETAILS",
        "STATUS_CODE",
        "/ERROR_TITLE",
        "ERROR_TITLE ERROR_MESSAGE",
    )
    page_case.call("status name in the title", "418", "Title STATUS_CODE", "m", "d", None, "")
    return [json_case, model_case, classes_case, raise_case, page_case]
