"""Small typed async client of the REST interface of the energy management server.

Written from ``openapi.json`` at the repository root. It covers the operations the
integration uses; every operation has one method. The client never blocks: it uses
the aiohttp session of Home Assistant.
"""

from __future__ import annotations

from collections.abc import Iterable, Mapping
from datetime import UTC, datetime
import json
from typing import Any, TypedDict, cast
from urllib.parse import quote

import aiohttp

from .const import REQUEST_TIMEOUT_SECONDS, RUN_TIMEOUT_SECONDS


class WattwerkError(Exception):
    """Base error of the client."""


class WattwerkConnectionError(WattwerkError):
    """The server cannot be reached, timed out or failed internally."""

    def __init__(self, message: str, status: int | None = None) -> None:
        """Keep the status of an internal error.

        Args:
            message: Description of the error.
            status: HTTP status (5xx) when the server answered, None when it did not.
        """
        super().__init__(message)
        self.status = status


class WattwerkApiError(WattwerkError):
    """The server refused a request with a problem document (RFC 9457)."""

    def __init__(self, status: int, title: str, detail: str) -> None:
        """Keep the parts of the problem document.

        Args:
            status: HTTP status code.
            title: Short title of the problem.
            detail: Explanation of the server, without the rejected input.
        """
        super().__init__(f"{status} {title}: {detail}" if detail else f"{status} {title}")
        self.status = status
        self.title = title
        self.detail = detail


class WattwerkNotFoundError(WattwerkApiError):
    """The requested resource does not exist (HTTP 404)."""


class EnergyManagementHealth(TypedDict, total=False):
    """The ``energy-management`` part of the health answer."""

    start_datetime: str | None
    last_run_datetime: str | None


Health = TypedDict(
    "Health",
    {
        "status": str,
        "pid": int,
        "started_at": str,
        "version": str,
        "energy-management": EnergyManagementHealth,
    },
    total=False,
)


class Instruction(TypedDict, total=False):
    """One control instruction of the energy management plan."""

    id: str | None
    type: str
    resource_id: str
    actuator_id: str
    execution_time: str
    operation_mode_id: str
    operation_mode_factor: float
    peak_shaving_threshold_w: float | None
    pv_charge_limit_w: float | None
    abnormal_condition: bool


class Plan(TypedDict, total=False):
    """Energy management plan."""

    id: str
    generated_at: str
    valid_from: str | None
    valid_until: str | None
    instructions: list[Instruction]
    comment: str | None


class DataFrame(TypedDict, total=False):
    """Data frame as the server serializes it: rows keyed by date-time."""

    data: dict[str, dict[str, Any]]
    dtypes: dict[str, str]
    tz: str | None
    datetime_columns: list[str]


class Solution(TypedDict, total=False):
    """General optimization solution."""

    id: str
    generated_at: str
    comment: str | None
    valid_from: str | None
    valid_until: str | None
    total_losses_energy_wh: float
    total_revenues_amt: float
    total_costs_amt: float
    fitness_score: list[float]
    prediction: DataFrame
    solution: DataFrame


class Series(TypedDict, total=False):
    """Data series as the server serializes it: values keyed by date-time."""

    data: dict[str, Any]
    dtype: str
    tz: str | None


class WattwerkClient:
    """Client of one energy management server."""

    def __init__(
        self,
        session: aiohttp.ClientSession,
        base_url: str,
        *,
        verify_ssl: bool = True,
    ) -> None:
        """Create the client.

        Args:
            session: The aiohttp session of Home Assistant.
            base_url: Base URL of the server, e.g. ``http://192.168.1.10:8503``.
            verify_ssl: Whether to verify the TLS certificate of an https URL.
        """
        self._session = session
        self.base_url = base_url.rstrip("/")
        self._ssl: bool | None = None if verify_ssl else False

    async def _request(
        self,
        method: str,
        path: str,
        *,
        params: Mapping[str, Any] | Iterable[tuple[str, Any]] | None = None,
        json_body: Any = None,
        send_body: bool = False,
        timeout: float | None = None,
    ) -> Any:
        """Send one request and decode the JSON answer.

        Args:
            method: HTTP method.
            path: Path below the base URL, starting with ``/``.
            params: Query parameters.
            json_body: Body, sent as JSON when ``send_body`` is true or it is not None.
            send_body: Send ``json_body`` even if it is None (as JSON ``null``).
            timeout: Total time-out in seconds.

        Returns:
            The decoded JSON answer, or None for an empty answer.

        Raises:
            WattwerkConnectionError: Network error, time-out, server error or invalid JSON.
            WattwerkApiError: The server refused the request.
        """
        # A queued mutation still executes after the client disconnects. Give it
        # the same time as the optimization that can be ahead of it.
        if timeout is None:
            timeout = REQUEST_TIMEOUT_SECONDS if method == "GET" else RUN_TIMEOUT_SECONDS
        kwargs: dict[str, Any] = {
            "params": params,
            "timeout": aiohttp.ClientTimeout(total=timeout),
        }
        if self._ssl is not None:
            kwargs["ssl"] = self._ssl
        if send_body or json_body is not None:
            # Non-standard JSON (NaN, Infinity) would be stored as such by the server.
            kwargs["data"] = json.dumps(json_body, allow_nan=False)
            kwargs["headers"] = {"Content-Type": "application/json"}
        try:
            async with self._session.request(method, self.base_url + path, **kwargs) as response:
                text = await response.text()
                if response.status >= 400:
                    raise self._problem(response.status, text)
        except WattwerkError:
            raise
        except TimeoutError as err:
            raise WattwerkConnectionError(f"Timeout on {method} {path}") from err
        except aiohttp.ClientError as err:
            raise WattwerkConnectionError(f"{method} {path}: {err}") from err
        if not text:
            return None
        try:
            return json.loads(text)
        except ValueError as err:
            raise WattwerkConnectionError(f"{method} {path}: answer is not JSON") from err

    @staticmethod
    def _problem(status: int, text: str) -> WattwerkError:
        """Turn an error answer into an exception.

        Args:
            status: HTTP status code.
            text: Body of the answer.

        Returns:
            The matching exception.
        """
        title = "Error"
        detail = ""
        try:
            body = json.loads(text)
        except ValueError:
            detail = text[:200]
        else:
            if isinstance(body, dict):
                title = str(body.get("title") or title)
                raw = body.get("detail", "")
                detail = raw if isinstance(raw, str) else json.dumps(raw)
        if status >= 500:
            return WattwerkConnectionError(f"{status} {title}: {detail}", status)
        if status == 404:
            return WattwerkNotFoundError(status, title, detail)
        return WattwerkApiError(status, title, detail)

    # Health

    async def get_health(self) -> Health:
        """Return the health of the server (``GET /v1/health``)."""
        return cast(Health, await self._request("GET", "/v1/health"))

    # Configuration

    async def get_config(self) -> dict[str, Any]:
        """Return the whole configuration, secrets masked (``GET /v1/config``)."""
        return cast(dict[str, Any], await self._request("GET", "/v1/config"))

    async def get_config_value(self, path: str) -> Any:
        """Return one configuration value (``GET /v1/config/{path}``).

        Args:
            path: ``/``-separated path, e.g. ``devices/batteries/battery1/min_soc_percentage``.
        """
        return await self._request("GET", f"/v1/config/{_config_path(path)}")

    async def set_config_value(self, path: str, value: Any) -> dict[str, Any]:
        """Set one configuration value (``PUT /v1/config/{path}``).

        Args:
            path: ``/``-separated path of the setting.
            value: New value; None resets an optional setting.

        Returns:
            The whole configuration after the change.
        """
        return cast(
            dict[str, Any],
            await self._request(
                "PUT", f"/v1/config/{_config_path(path)}", json_body=value, send_body=True
            ),
        )

    async def save_config(self) -> dict[str, Any]:
        """Save the configuration to the configuration file (``PUT /v1/config/file``)."""
        return cast(dict[str, Any], await self._request("PUT", "/v1/config/file"))

    async def reset_config(self) -> dict[str, Any]:
        """Reload the configuration from the file (``POST /v1/config/reset``)."""
        return cast(dict[str, Any], await self._request("POST", "/v1/config/reset"))

    async def get_config_backups(self) -> dict[str, dict[str, Any]]:
        """Return the configuration backups by id (``GET /v1/config/backup``)."""
        return cast(dict[str, dict[str, Any]], await self._request("GET", "/v1/config/backup"))

    async def revert_config(self, backup_id: str) -> dict[str, Any]:
        """Restore a configuration backup (``PUT /v1/config/revert``).

        Args:
            backup_id: Id of the backup.
        """
        return cast(
            dict[str, Any],
            await self._request("PUT", "/v1/config/revert", params={"backup_id": backup_id}),
        )

    # Energy management

    async def get_plan(self) -> Plan:
        """Return the energy management plan (``GET /v1/energy-management/plan``)."""
        return cast(Plan, await self._request("GET", "/v1/energy-management/plan"))

    async def get_solution(self) -> Solution:
        """Return the optimization solution.

        ``GET /v1/energy-management/optimization/solution``.
        """
        return cast(
            Solution,
            await self._request("GET", "/v1/energy-management/optimization/solution"),
        )

    async def get_optimizer_details(self) -> dict[str, Any]:
        """Return details of the device-by-device optimizer, e.g. its warnings.

        ``GET /v1/energy-management/optimization/solution/OHMRAKEL42``.
        """
        return cast(
            dict[str, Any],
            await self._request("GET", "/v1/energy-management/optimization/solution/OHMRAKEL42"),
        )

    async def get_thermal_plans(self) -> list[dict[str, Any]]:
        """Return the room temperature plans (``GET /v1/energy-management/thermal-plan``)."""
        return cast(
            list[dict[str, Any]],
            await self._request("GET", "/v1/energy-management/thermal-plan"),
        )

    async def run_optimization(self, request: Mapping[str, Any] | None = None) -> Plan:
        """Run the energy management now (``POST /v1/energy-management/run``).

        Args:
            request: Runtime values of the run, e.g. ``{"soc": {"battery1": 40}}``.

        Returns:
            The new plan.
        """
        return cast(
            Plan,
            await self._request(
                "POST",
                "/v1/energy-management/run",
                json_body=dict(request or {}),
                timeout=RUN_TIMEOUT_SECONDS,
            ),
        )

    # Predictions

    async def get_prediction_dataframe(
        self,
        keys: Iterable[str],
        *,
        start: datetime | None = None,
        end: datetime | None = None,
    ) -> DataFrame:
        """Return several forecast series in one table (``GET /v1/prediction/dataframe``).

        Args:
            keys: Prediction keys.
            start: First date-time; the server's default otherwise.
            end: End date-time (exclusive); the server's default otherwise.
        """
        params: list[tuple[str, str]] = [("keys", key) for key in keys]
        if start is not None:
            params.append(("start_datetime", start.isoformat()))
        if end is not None:
            params.append(("end_datetime", end.isoformat()))
        return cast(
            DataFrame, await self._request("GET", "/v1/prediction/dataframe", params=params)
        )

    async def get_prediction_series(
        self,
        key: str,
        *,
        start: datetime | None = None,
        end: datetime | None = None,
        interval: str | None = None,
    ) -> Series:
        """Return one forecast series (``GET /v1/prediction/series``).

        Args:
            key: Prediction key, e.g. ``pvforecast_ac_power``.
            start: First date-time.
            end: End date-time (exclusive).
            interval: Resampling interval, e.g. ``1 hour``.
        """
        params: dict[str, str] = {"key": key}
        if start is not None:
            params["start_datetime"] = start.isoformat()
        if end is not None:
            params["end_datetime"] = end.isoformat()
        if interval is not None:
            # The server ignores the interval unless the series is resampled.
            params["interval"] = interval
            params["processing"] = "resampled"
        return cast(Series, await self._request("GET", "/v1/prediction/series", params=params))

    async def update_predictions(self, *, force: bool = False) -> None:
        """Update all forecasts now (``POST /v1/prediction/update``).

        Args:
            force: Update even if the cached data is still valid.
        """
        await self._request(
            "POST",
            "/v1/prediction/update",
            params={"force_update": "true" if force else "false"},
            timeout=RUN_TIMEOUT_SECONDS,
        )

    # Measurements

    async def get_measurement_keys(self) -> list[str]:
        """Return the measurement keys (``GET /v1/measurement/keys``)."""
        return cast(list[str], await self._request("GET", "/v1/measurement/keys"))

    async def put_measurements(self, when: datetime, values: Mapping[str, float]) -> None:
        """Store measured values of one moment (``PUT /v1/measurement/dataframe``).

        The data frame takes several keys in one request and answers without the stored
        series. Keys the server does not know are ignored by the server.

        Args:
            when: Time of the measurement (with time zone); sent in UTC, the zone the
                data frame declares.
            values: Values by measurement key.
        """
        await self._request(
            "PUT",
            "/v1/measurement/dataframe",
            json_body={
                "data": {when.astimezone(UTC).isoformat(): dict(values)},
                "dtypes": {},
                "tz": "UTC",
                "datetime_columns": [],
            },
        )

    async def get_log_tail(self, limit: int = 50) -> list[dict[str, Any]]:
        """Return the newest entries of the server log (``GET /v1/logging/log``).

        Works only when the server logs to a file. The level, text and time filters of
        the endpoint do not match the serialized entries the server writes, so the
        caller filters the entries itself.

        Args:
            limit: Number of entries.

        Returns:
            Entries with ``text`` and ``record`` (``level``, ``message``, ``time``).
        """
        result = await self._request(
            "GET", "/v1/logging/log", params={"tail": "true", "limit": str(limit)}
        )
        return (
            [entry for entry in result if isinstance(entry, dict)]
            if isinstance(result, list)
            else []
        )

    # Absences

    async def report_absence(self, absence: Mapping[str, Any]) -> dict[str, Any]:
        """Report an absence (``POST /v1/thermal/absences``)."""
        return cast(
            dict[str, Any],
            await self._request("POST", "/v1/thermal/absences", json_body=dict(absence)),
        )

    async def end_absence(self) -> dict[str, Any]:
        """End every running absence now (``POST /v1/thermal/absences/back``)."""
        return cast(dict[str, Any], await self._request("POST", "/v1/thermal/absences/back"))


def _config_path(path: str) -> str:
    """Quote each part of a ``/``-separated configuration path.

    Args:
        path: Path of a setting.

    Returns:
        The path ready for the URL.

    Raises:
        ValueError: The path is empty or has a ``.`` or ``..`` segment, which the URL
            would resolve to another endpoint (``a/../file`` is ``file``).
    """
    raw = [part for part in path.strip().strip("/").split("/") if part]
    if not raw:
        raise ValueError("Empty configuration path")
    if any(part in (".", "..") for part in raw):
        raise ValueError(f"Dot segment in configuration path {path!r}")
    return "/".join(quote(part, safe="") for part in raw)
