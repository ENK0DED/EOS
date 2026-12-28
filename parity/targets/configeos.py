"""Golden cases of the configuration of EOS: ``config/config.py`` and ``config/configmigrate.py``.

``rust/crates/eos-config`` ports ``ConfigEOS`` (a value there, a singleton here), the settings
classes and the migration of old configuration files.

A session (``config_session``) runs in a temporary folder that is ``EOS_DIR`` and
``EOS_CONFIG_DIR`` unless the environment says otherwise, with the given files, the
environment as ``os.environ`` and the command line ``argv``; ``platformdirs`` return folders
below it. The singleton is reset before and after. Each step is an operation on the
configuration (``new``, ``set``, ``merge``, ...) or an observation (``config_json``,
``file``, ``dump``, ``state``, ...); the session returns one result per step, an exception
as ``["raised", class, message]``. ``<root>`` stands for the temporary folder,
``<package>`` for the package folder, in arguments and results. The clock of the backup and
copy names reads ``20260916082030``; the time of a backup is its modification time, which
the session sets for every file it writes (``1758010830``).

The migration functions are recorded on their own with the configuration files of each
version of ``tests/testdata`` and with made-up data at the edges.
"""

import contextlib
import json
import os
import sys
import tempfile
from pathlib import Path
from typing import Any, Iterator
from unittest import mock

from fastapi.encoders import jsonable_encoder
from pydantic import BaseModel

from akkudoktoreos.config import config, configmigrate
from akkudoktoreos.core import coreabc, database
from akkudoktoreos.devices.profile import profilestore
from akkudoktoreos.core.version import __version__

from parity.case import Case

ROOT = "<root>"
PACKAGE = "<package>"
STAMP = "20260916082030"
MTIME = 1758010830
TESTDATA = Path(__file__).resolve().parents[2] / "tests" / "testdata"


def _rooted(text: str, root: str) -> str:
    """``text`` with the temporary folder as ``<root>`` and the package as ``<package>``."""
    package = str(config.ConfigEOS.package_root_path)
    return text.replace(root, ROOT).replace(package, PACKAGE)


def _to_datetime(*args: Any, as_string: Any = None, **kwargs: Any) -> Any:
    """The clock of the session: a fixed stamp, the time of a file as its number."""
    if args:
        return f"mtime {args[0]!r}"
    return STAMP


def _reset() -> None:
    """Forget the singleton and the state of its class variables."""
    cls = config.ConfigEOS
    cls.reset_instance()
    # The server's ``get_config()`` (the profile store reads the data folder through it).
    coreabc._config_eos = None
    profilestore.ProfileStore.reset_instance()
    cls._config_file_path = None
    cls._config_file_load_error = None
    cls._planning_block = None
    cls._config_autosave = ""
    cls._runtime_settings = {}
    cls._settings_generation = 0
    cls._source_settings = {}
    cls._built_settings_data = None
    cls._force_documentation_mode = False
    cls._device_profile_problems = ((), ())
    cls._config_file_in_use = False
    cls._file_settings_loaded = False
    cls._config_file_content = None
    cls._config_not_saved = None
    cls._runtime_groups = set()
    config.GeneralSettings._config_file_path = None
    config.GeneralSettings._config_folder_path = None


def _mkdtemp(root: str) -> str:
    """``tempfile.mkdtemp()`` of the session: a folder with a fixed name."""
    os.makedirs(f"{root}/temporary", exist_ok=True)
    return f"{root}/temporary"


@contextlib.contextmanager
def world(environ: list[list[str]], files: dict[str, str], argv: list[str]) -> Iterator[str]:
    """Run in a temporary folder with ``environ`` as ``os.environ`` and ``argv``."""
    saved_environ = dict(os.environ)
    saved_cwd = os.getcwd()
    saved_argv = sys.argv
    with tempfile.TemporaryDirectory(prefix="eos-config-") as folder:
        root = os.path.realpath(folder)
        for name, text in files.items():
            _write(root, name, text)
        os.environ.clear()
        for key, value in environ:
            os.environ[key] = value.replace(ROOT, root)
        os.chdir(root)
        sys.argv = ["eos", *argv]
        _reset()
        try:
            with (
                # Exercise the reference validators with Wattwerk's provider registry.
                mock.patch.object(database, "database_providers", ["SQLite", "NoDB"]),
                mock.patch.object(config, "user_data_dir", lambda *_: f"{root}/userdata"),
                mock.patch.object(config, "user_config_dir", lambda *_: f"{root}/userconfig"),
                mock.patch.object(config, "to_datetime", _to_datetime),
                mock.patch.object(tempfile, "mkdtemp", lambda *a, **k: _mkdtemp(root)),
            ):
                yield root
        finally:
            _reset()
            os.chmod(root, 0o700)
            sys.argv = saved_argv
            os.chdir(saved_cwd)
            os.environ.clear()
            os.environ.update(saved_environ)


def _write(root: str, name: str, text: str) -> None:
    """Write a file below ``root`` with the fixed modification time."""
    path = Path(root, name)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text.replace(ROOT, root), encoding="utf-8")
    os.utime(path, (MTIME, MTIME))


def _json(value: Any, root: str) -> str:
    """``json.dumps(jsonable_encoder(value))`` with ``<root>``."""
    return _rooted(json.dumps(jsonable_encoder(value)), root)


def _plain(value: Any) -> Any:
    """The runtime settings as JSON data: a model as its fields without computed ones."""
    if isinstance(value, BaseModel):
        return {
            "__model__": type(value).__name__,
            **value.model_dump(mode="json", exclude_computed_fields=True),
        }
    if isinstance(value, dict):
        return {key: _plain(item) for key, item in value.items()}
    if isinstance(value, list):
        return [_plain(item) for item in value]
    return jsonable_encoder(value)


def _listdir(root: str) -> list[str]:
    """The names below ``root``, files and folders, sorted, relative."""
    names = []
    for folder, dirs, files in os.walk(root):
        for name in dirs + files:
            names.append(os.path.relpath(os.path.join(folder, name), root))
    return sorted(names)


def _step(session: dict[str, Any], root: str, step: list[Any]) -> Any:
    """One operation or observation of a session."""
    op, args = step[0], step[1:]
    cls = config.ConfigEOS
    cfg: Any = session.get("config")
    if op == "new":
        _reset()
        session["config"] = None
        session["config"] = cls(**args[0])
        coreabc._config_eos = session["config"]
        return {
            "cli": json.dumps(cls._source_settings.get("cli")),
            "generation": cls.settings_generation(),
        }
    if op == "write":
        _write(root, args[0], args[1])
        return None
    if op == "chmod":
        Path(root, args[0]).chmod(int(args[1], 8))
        return None
    if op == "remove":
        Path(root, args[0]).unlink()
        return None
    if op == "link":
        Path(root, args[0]).symlink_to(args[1])
        return None
    if op == "config_json":
        return _rooted(cfg.to_config_json(), root)
    if op == "settings_data":
        return _rooted(json.dumps(cfg._settings_data()), root)
    if op == "dump":
        return _json(cfg, root)
    if op == "file":
        path = Path(root, args[0])
        return _rooted(path.read_text(encoding="utf-8"), root) if path.is_file() else None
    if op == "listdir":
        return _listdir(root)
    if op == "state":
        return {
            "load_error": cls._config_file_load_error is not None,
            "planning_block": cls._planning_block,
            "file_in_use": cls._config_file_in_use,
            "groups": sorted("/".join(group) for group in cls._runtime_groups),
            "generation": cls.settings_generation(),
            "runtime": _rooted(json.dumps(_plain(cls._runtime_settings)), root),
            "config_file_path": _rooted(str(cfg.general.config_file_path), root),
        }
    if op == "get":
        return _json(cfg.get_nested_value(args[0]), root)
    if op == "set":
        cfg.set_nested_value(args[0], args[1])
        return None
    if op == "merge":
        cfg.merge_settings_from_dict(args[0])
        return None
    if op == "merge_settings":
        cfg.merge_settings(config.SettingsEOS(**args[0]))
        return None
    if op == "reset":
        cfg.reset_settings()
        return None
    if op == "update":
        cfg.update()
        return None
    if op == "save":
        cfg.to_config_file()
        return None
    if op == "autosave":
        cfg.autosave()
        return None
    if op == "revert":
        cfg.revert_settings(args[0])
        return None
    if op == "backups":
        return json.dumps(dict(sorted(cfg.list_backups().items())))
    raise ValueError(f"unknown step {op!r}")


def config_session(
    environ: list[list[str]], files: dict[str, str], argv: list[str], steps: list[list[Any]]
) -> list[Any]:
    """Run the steps on ``ConfigEOS`` in a temporary folder; one result per step."""
    results: list[Any] = []
    with world(environ, files, argv) as root:
        session: dict[str, Any] = {}
        for step in steps:
            try:
                result = _step(session, root, step)
            except Exception as error:
                result = ["raised", type(error).__name__, _rooted(str(error), root)]
            results.append(result)
    return results


def nested_value(
    environ: list[list[str]], files: dict[str, str], argv: list[str], steps: list[list[Any]]
) -> list[Any]:
    """A session that reads or sets one nested value, see ``config_session``."""
    return config_session(environ, files, argv, steps)


def environment(
    environ: list[list[str]], files: dict[str, str], argv: list[str], steps: list[list[Any]]
) -> list[Any]:
    """A session started with environment variables, see ``config_session``."""
    return config_session(environ, files, argv, steps)


def migrate_file_data(config_data: Any) -> str:
    """``migrate_file_data(config_data)`` as JSON text in the order of its keys."""
    with world([], {}, []):
        return json.dumps(configmigrate.migrate_file_data(config_data))


def remove_empty(obj: Any) -> Any:
    """``remove_empty(obj)``."""
    return configmigrate.remove_empty(obj)


# --------------------------------------------------------------------------------------
# The sessions
# --------------------------------------------------------------------------------------
HERE = [["EOS_DIR", ROOT], ["EOS_CONFIG_DIR", ROOT]]
FILE = "EOS.config.json"
OBSERVE: list[list[Any]] = [
    ["state"],
    ["config_json"],
    ["settings_data"],
    ["file", FILE],
    ["listdir"],
]


def _current(settings: dict[str, Any]) -> str:
    """A configuration file of the current version with ``settings``."""
    general = {**settings.get("general", {}), "version": __version__}
    return json.dumps({**settings, "general": general}, indent=4)


def _testdata(name: str) -> str:
    return (TESTDATA / name).read_text(encoding="utf-8")


TESTDATA_FILES = sorted(
    p.name for p in TESTDATA.glob("*.json") if p.name.startswith(("eos_config", "eosserver"))
)


# Paths of ``GET /v1/config/{path}``: sections, fields, computed fields, former paths, list
# indices and paths that do not exist.
GET_PATHS: list[str] = [
    "general",
    "general/latitude",
    "general/timezone",
    "general/version",
    "general/config_file_path",
    "general/config_folder_path",
    "general/data_output_path",
    "general/data_folder_path",
    "general/nothing",
    "general/",
    "/general/latitude/",
    "",
    "/",
    "nothing",
    "cache",
    "cache/subpath",
    "database/providers",
    "database/compression_level",
    "ems",
    "ems/mode",
    "ems/modes",
    "logging",
    "logging/console_level",
    "devices",
    "devices/batteries",
    "devices/max_batteries",
    "devices/grid_connection",
    "devices/grid_connection/import_limit_w",
    "devices/batteries/b1",
    "devices/batteries/b1/capacity_wh",
    "devices/inverters/inv1/max_power_w",
    "devices/batteries/0",
    "thermal",
    "measurement",
    "measurement/load_emr_keys",
    "optimization",
    "optimization/horizon_hours",
    "optimization/algorithm",
    "optimization/algorithms",
    "optimization/genetic",
    "optimization/genetic0",
    "optimization/genetic/individuals",
    "optimization/search",
    "optimization/penalties",
    "prediction",
    "prediction/hours",
    "prediction/historic_hours",
    "presence",
    "elecfee",
    "elecprice",
    "elecprice/provider",
    "elecprice/providers",
    "elecprice/charges_kwh",
    "elecprice/vat_rate",
    "feedintariff/providers",
    "load/providers",
    "pvforecast",
    "pvforecast/planes",
    "pvforecast/planes/0",
    "pvforecast/planes/x",
    "pvforecast/planes/-1",
    "pvforecast/max_planes",
    "pvforecast/providers",
    "weather/provider",
    "weather/providers",
    "server",
    "server/port",
    "server/port/x",
    "server/host",
    "utils",
    "adapter",
    "adapter/providers",
    "adapter/homeassistant",
    "adapter/homeassistant/config_entity_ids",
    "eosdash",
    "GENERAL/latitude",
]

# Values of ``PUT /v1/config/{path}``: valid, coerced, invalid, read-only, unknown, former.
SET_VALUES: list[tuple[str, Any]] = [
    ("general/latitude", 48.0),
    ("general/latitude", "48.5"),
    ("general/latitude", "north"),
    ("general/latitude", 91),
    ("general/latitude", None),
    ("general/longitude", 200),
    ("general/timezone", "Europe/Paris"),
    ("general/config_file_path", "/x"),
    ("general/data_output_path", "/x"),
    ("general/config_save_mode", "MANUAL"),
    ("general/config_save_mode", "SOMETIMES"),
    ("general/config_save_interval_sec", 5),
    ("general/data_output_subpath", "out2"),
    ("general/nothing", 1),
    ("general", {"latitude": 10.0, "longitude": 20.0}),
    ("general", {"latitude": "x"}),
    ("general", 5),
    ("nothing/x", 1),
    ("nothing", 1),
    ("", 1),
    ("cache/subpath", "cache2"),
    ("cache/cleanup_interval", "x"),
    ("database/provider", "SQLite"),
    ("database/provider", "Nope"),
    ("database/compression_level", 10),
    ("ems/mode", "OPTIMIZATION"),
    ("ems/mode", "PREDICTION"),
    ("ems/mode", "nope"),
    ("ems/interval", 600),
    ("ems/interval", -1),
    ("logging/console_level", "DEBUG"),
    ("logging/console_level", "debug"),
    ("logging/console_level", "LOUD"),
    ("logging/file_level", "WARNING"),
    ("prediction/hours", 72),
    ("prediction/hours", 0),
    ("prediction/hours", -5),
    ("prediction/historic_hours", 24),
    ("optimization/horizon_hours", 48),
    ("optimization/horizon_hours", "x"),
    ("optimization/horizon_hours", 0),
    ("optimization/interval", 900),
    ("optimization/algorithm", "GENETIC"),
    ("optimization/algorithm", "OHMRAKEL42"),
    ("optimization/genetic", {"individuals": 300, "generations": 400}),
    ("optimization/genetic", "x"),
    ("optimization/genetic0", {"penalties": {"ev_soc_miss": 5}}),
    ("optimization/genetic/individuals", 300),
    ("optimization", {"horizon_hours": 36}),
    ("optimization", {"algorithm": "GENETIC", "genetic": {"individuals": 10}}),
    ("elecprice/provider", "ElecPriceAkkudoktor"),
    ("elecprice/provider", "Nope"),
    ("elecprice/provider", None),
    ("elecprice/charges_kwh", 0.21),
    ("elecprice/charges_kwh", -1),
    ("elecprice/vat_rate", 1.19),
    ("feedintariff/provider", "FeedInTariffFixed"),
    ("load/provider", "LoadAkkudoktor"),
    ("weather/provider", "WeatherImport"),
    ("weather/provider", "BrightSky"),
    ("pvforecast/provider", "PVForecastAkkudoktor"),
    ("pvforecast/planes", [{"peakpower": 5.0, "surface_azimuth": 180, "surface_tilt": 30}]),
    ("pvforecast/planes", [{"peakpower": "x"}]),
    ("pvforecast/planes/0/peakpower", 4.0),
    ("pvforecast/max_planes", 2),
    ("devices/max_batteries", 2),
    ("devices/max_batteries", -1),
    ("devices/batteries", {"b1": {"device_id": "b1"}}),
    ("devices/batteries", {"b1": {"device_id": "b2"}}),
    ("devices/batteries", {"b1": {"min_soc_percentage": 200}}),
    ("devices/batteries", [{"device_id": "b1"}]),
    ("devices/batteries", None),
    ("devices/batteries/b1/capacity_wh", 8000),
    ("devices/batteries/b1/min_soc_percentage", 10),
    ("devices/batteries/b1/max_charge_power_w", 3000),
    ("devices/inverters/inv1/max_power_w", 5000),
    ("devices/inverters", {"inv1": {"device_id": "inv1", "battery_id": "nope"}}),
    ("devices/grid_connection/import_limit_w", 5000),
    ("devices/grid_connection/import_limit_w", -1),
    ("devices/home_appliances", {"dw": {"device_id": "dw", "consumption_wh": 1000}}),
    ("server/port", 9000),
    ("server/port", "9001"),
    ("server/port", "x"),
    ("server/port", -1),
    ("server/host", "192.0.2.1"),
    ("server", {"port": 8600}),
    ("measurement/load_emr_keys", ["a", "b"]),
    ("measurement/load_emr_keys", "a"),
    ("adapter/provider", ["HomeAssistant"]),
    ("adapter/provider", ["Nope"]),
    ("utils", {}),
    ("eosdash/plan", {}),
]

# Environments of the server start: nested names, lists, JSON values, case, unknown names.
ENVIRONMENTS: list[tuple[str, list[list[str]], str]] = [
    ("port", [["EOS_SERVER__PORT", "9000"]], "server"),
    ("port no int", [["EOS_SERVER__PORT", "x"]], "server"),
    ("port lower case", [["eos_server__port", "9001"]], "server"),
    ("port mixed case", [["Eos_Server__Port", "9002"]], "server"),
    ("section JSON", [["EOS_SERVER", '{"port": 9003}']], "server"),
    (
        "section JSON and field",
        [["EOS_SERVER", '{"port": 9003}'], ["EOS_SERVER__HOST", "192.0.2.1"]],
        "server",
    ),
    ("section no JSON", [["EOS_SERVER", "port"]], "server"),
    ("section JSON list", [["EOS_SERVER", "[1]"]], "server"),
    ("latitude", [["EOS_GENERAL__LATITUDE", "1.5"]], "general/latitude"),
    ("latitude out of range", [["EOS_GENERAL__LATITUDE", "100"]], "general/latitude"),
    ("timezone computed", [["EOS_GENERAL__TIMEZONE", "Europe/Paris"]], "general/timezone"),
    ("list JSON", [["EOS_MEASUREMENT__LOAD_EMR_KEYS", '["a"]']], "measurement/load_emr_keys"),
    (
        "list broken JSON",
        [["EOS_MEASUREMENT__LOAD_EMR_KEYS", '["a",']],
        "measurement/load_emr_keys",
    ),
    ("list of objects", [["EOS_PVFORECAST__PLANES", '[{"peakpower": 3}]']], "pvforecast/planes"),
    ("list index", [["EOS_PVFORECAST__PLANES__0__PEAKPOWER", "3"]], "pvforecast/planes"),
    (
        "dict of devices",
        [["EOS_DEVICES__BATTERIES", '{"b": {"device_id": "b"}}']],
        "devices/batteries",
    ),
    (
        "device field",
        [["EOS_DEVICES__BATTERIES__B__MIN_SOC_PERCENTAGE", "20"]],
        "devices/batteries",
    ),
    ("enum", [["EOS_EMS__MODE", "OPTIMIZATION"]], "ems/mode"),
    ("enum invalid", [["EOS_EMS__MODE", "Nope"]], "ems/mode"),
    ("provider", [["EOS_ELECPRICE__PROVIDER", "ElecPriceAkkudoktor"]], "elecprice/provider"),
    ("provider invalid", [["EOS_ELECPRICE__PROVIDER", "Nope"]], "elecprice/provider"),
    ("optional none", [["EOS_ELECPRICE__PROVIDER", "null"]], "elecprice/provider"),
    ("empty value", [["EOS_PREDICTION__HOURS", ""]], "prediction/hours"),
    ("hours", [["EOS_PREDICTION__HOURS", "12"]], "prediction/hours"),
    ("unknown section", [["EOS_NOTHING", "1"]], "general"),
    ("unknown field", [["EOS_GENERAL__NOTHING", "1"]], "general"),
    ("no prefix", [["SERVER__PORT", "9004"]], "server/port"),
    ("former algorithm", [["EOS_OPTIMIZATION__ALGORITHM", "GENETIC"]], "optimization"),
    ("former genetic", [["EOS_OPTIMIZATION__GENETIC__INDIVIDUALS", "300"]], "optimization"),
    ("save mode", [["EOS_GENERAL__CONFIG_SAVE_MODE", "MANUAL"]], "general"),
    ("data folder", [["EOS_GENERAL__DATA_FOLDER_PATH", f"{ROOT}/data"]], "general"),
    ("data dir", [["EOS_DATA_DIR", f"{ROOT}/data2"]], "general"),
    ("logging level", [["EOS_LOGGING__CONSOLE_LEVEL", "info"]], "logging"),
    ("bool", [["EOS_SERVER__STARTUP_EOSDASH", "false"]], "server/startup_eosdash"),
    ("bool word", [["EOS_SERVER__STARTUP_EOSDASH", "off"]], "server/startup_eosdash"),
    ("bool invalid", [["EOS_SERVER__STARTUP_EOSDASH", "maybe"]], "server/startup_eosdash"),
]


def _scheduled_settings() -> dict[str, Any]:
    """A stored estimate, device schedules, tariffs, absences and a thermal zone."""
    start = "2026-07-15T20:00:00+02:00"
    end = "2026-07-16T03:00:00+02:00"
    estimate = {
        "battery_id": "bat",
        "start": start,
        "end": end,
        "soc_reference": "bms",
        "start_soc_percentage": 20,
        "end_soc_percentage": 80,
        "estimated_capacity_wh": 9000,
        "configured_capacity_wh": 10000,
        "capacity_change_percentage": -10,
        "model_end_soc_percentage_unclipped": 74,
        "model_soc_error_percentage_points": -6,
        "charge_energy_wh": 6000,
        "discharge_energy_wh": 0,
        "stored_energy_change_wh": 5400,
        "charging_efficiency": 0.9,
        "discharging_efficiency": 0.94,
        "power_key": "bat.dc",
        "positive_power": "charging",
        "integration_method": "step",
        "coverage_seconds": 25200,
        "samples_used": 28,
        "warnings": ["Conditional estimate."],
    }

    def fixed(value: float) -> dict[str, Any]:
        return {"windows": [{"start_time": "00:00", "end_time": "10:00", "value": value}]}

    return {
        "devices": {
            "batteries": {
                "bat": {
                    "capacity_estimate": estimate,
                    "reserve_soc_time_windows": {
                        "windows": [{"start_time": "12:00", "duration": "2 hours", "value": 40}]
                    },
                }
            },
            "electric_vehicles": {
                "ev": {"charge_start_datetime": start, "min_soc_deadline_datetime": end}
            },
            "home_appliances": {
                "pump": {
                    "earliest_start_datetime": start,
                    "deadline_datetime": end,
                    "time_windows": {"windows": [{"start_time": "20:00", "duration": "6 hours"}]},
                    "cycle_time_windows": {
                        "windows": [
                            {"start_time": "20:00", "value": 0, "duration": "2 hours"},
                            {"start_time": "23:00", "value": 1, "duration": "2 hours"},
                        ]
                    },
                }
            },
        },
        "presence": {
            "zones": {"office": {"measurement_key": "pir", "ignore_windows": [["01:00", "03:00"]]}},
            "absences": [{"start": start, "end": end}, {"start": "2026-08-01T10:00:00"}],
        },
        "thermal": {"zones": {"desk": {"zone_id": "desk", "presence_area_id": "office"}}},
        "elecfee": {
            "elecfeefixed": {
                "consumption_amt_kwh": fixed(0.01),
                "consumption_percent_amt": fixed(19.0),
                "feedin_amt_kwh": fixed(0.003),
                "feedin_percent_amt": fixed(2.0),
            }
        },
        "elecprice": {"elecpricefixed": {"elecprice_marketprice_amt_kwh": fixed(0.3)}},
        "feedintariff": {"feedintarifffixed": {"feed_in_tariff_amt_kwh": fixed(0.08)}},
    }


# A thermal zone with the heat source and the presence area it needs.
HEAT_PUMP = {"device_id": "hp", "zone_ids": ["living"], "max_electric_power_w": 3000.0}
HEATED: dict[str, Any] = {
    "thermal": {"zones": {"living": {"zone_id": "living", "presence_area_id": "home"}}},
    "presence": {"zones": {"home": {"measurement_key": "pir"}}},
    "devices": {"heat_sources": {"hp": HEAT_PUMP}},
}
TWO_BATTERIES: dict[str, Any] = {
    "devices": {
        "batteries": {
            "a": {"device_id": "a", "min_soc_percentage": 11},
            "b": {"device_id": "b", "min_soc_percentage": 12},
        }
    }
}


def _life_cycle_sessions() -> list[Any]:
    """Sessions of a file that is invalid, edited, read-only or gone, and of groups."""
    batteries, min_soc = "devices/batteries", "devices/batteries/a/min_soc_percentage"
    latitude = "general/latitude"
    located = _current({"general": {"latitude": 10.0}})
    invalid = _current({"general": {"latitude": "north"}, "server": {"port": 8555}})
    current_file = {FILE: located}
    return [
        (
            "invalid value at the start, corrected later",
            HERE,
            {FILE: invalid},
            [],
            [
                ["new", {}],
                ["state"],
                ["get", "server/port"],
                ["set", "server/port", 8556],
                ["merge", {"prediction": {"hours": 60}}],
                ["autosave"],
                ["save"],
                ["file", FILE],
                ["reset"],
                ["state"],
                ["write", FILE, _current({"server": {"port": 8557}})],
                ["reset"],
                ["state"],
                ["get", "server/port"],
                ["write", FILE, invalid],
                ["reset"],
                ["update"],
                ["get", "server/port"],
                ["state"],
                ["listdir"],
            ],
        ),
        (
            "invalid value at the start of the environment",
            [*HERE, ["EOS_PREDICTION__HOURS", "x"]],
            {FILE: invalid},
            [],
            [["new", {}], ["file", FILE]],
        ),
        (
            "settings of the file and the environment only fail together",
            [*HERE, ["EOS_THERMAL__ZONES", '{"living": {"presence_area_id": "home"}}']],
            {FILE: _current({"presence": {"zones": {"home": {"measurement_key": "pir"}}}})},
            [],
            [
                ["new", {}],
                ["state"],
                ["write", FILE, _current({})],
                ["update"],
                ["state"],
                ["new", {}],
            ],
        ),
        (
            "syntax error while running",
            HERE,
            current_file,
            [],
            [
                ["new", {}],
                ["write", FILE, "{ not json"],
                ["update"],
                ["reset"],
                ["merge", {"prediction": {"hours": 60}}],
                ["get", latitude],
                ["get", "prediction/hours"],
                ["set", "prediction/hours", 61],
                ["set", batteries, {"a": {}}],
                ["get", "prediction/hours"],
                ["state"],
                ["autosave"],
                ["file", FILE],
                ["save"],
                ["listdir"],
                ["file", FILE],
                ["state"],
                ["reset"],
                ["get", latitude],
                ["state"],
            ],
        ),
        (
            "syntax error that was not loaded yet, saved over",
            HERE,
            current_file,
            [],
            [
                ["new", {}],
                ["write", FILE, "[1"],
                ["autosave"],
                ["file", FILE],
                ["save"],
                ["listdir"],
                ["write", FILE, _current({"general": {"latitude": 12.0}})],
                ["save"],
                ["listdir"],
                ["file", FILE],
            ],
        ),
        (
            "syntax error while running, undone",
            HERE,
            current_file,
            [],
            [
                ["new", {}],
                ["set", latitude, 11.0],
                ["autosave"],
                ["file", FILE],
                ["write", FILE, "{"],
                ["update"],
                ["set", latitude, 12.0],
                ["autosave"],
                ["file", FILE],
                ["write", FILE, _current({"general": {"latitude": 11.0}})],
                ["autosave"],
                ["state"],
                ["file", FILE],
            ],
        ),
        (
            "edited since read",
            HERE,
            current_file,
            [],
            [
                ["new", {}],
                ["write", FILE, _current({"general": {"latitude": 30.0}})],
                ["autosave"],
                ["set", latitude, 20.0],
                ["autosave"],
                ["file", FILE],
                ["reset"],
                ["get", latitude],
                ["write", FILE, _current({"general": {"latitude": 30.0}}) + "\n\n"],
                ["set", latitude, 21.0],
                ["autosave"],
                ["file", FILE],
                ["write", FILE, _current({})],
                ["save"],
                ["file", FILE],
                ["listdir"],
            ],
        ),
        (
            "file removed while running",
            HERE,
            current_file,
            [],
            [
                ["new", {}],
                ["set", "prediction/hours", 61],
                ["remove", FILE],
                ["autosave"],
                ["file", FILE],
                ["remove", FILE],
                ["autosave"],
                ["file", FILE],
                ["update"],
                ["file", FILE],
                ["get", latitude],
                ["autosave"],
                ["file", FILE],
            ],
        ),
        (
            "minimum file created by another process",
            HERE,
            current_file,
            [],
            [
                ["new", {}],
                ["autosave"],
                ["write", FILE, config.MINIMUM_CONFIG_CONTENT],
                ["autosave"],
                ["file", FILE],
            ],
        ),
        (
            "read-only folder, file written in place",
            [["EOS_DIR", ROOT], ["EOS_CONFIG_DIR", f"{ROOT}/conf"]],
            {f"conf/{FILE}": located},
            [],
            [
                ["chmod", "conf", "500"],
                ["new", {}],
                ["set", latitude, 11.0],
                ["save"],
                ["file", f"conf/{FILE}"],
                ["state"],
                ["chmod", f"conf/{FILE}", "400"],
                ["set", latitude, 12.0],
                ["save"],
                ["autosave"],
                ["file", f"conf/{FILE}"],
                ["chmod", "conf", "700"],
                ["save"],
                ["file", f"conf/{FILE}"],
                ["listdir"],
            ],
        ),
        (
            "symbolic link kept",
            HERE,
            {"real/EOS.json": located},
            [],
            [
                ["link", FILE, "real/EOS.json"],
                ["new", {}],
                ["set", latitude, 11.0],
                ["save"],
                ["file", "real/EOS.json"],
                ["listdir"],
            ],
        ),
        (
            "missing EOS_CONFIG_DIR is created",
            [["EOS_DIR", ROOT], ["EOS_CONFIG_DIR", f"{ROOT}/new/conf"]],
            {},
            [],
            [["new", {}], ["state"], ["listdir"], ["set", latitude, 11.0], ["save"], ["listdir"]],
        ),
        (
            "groups replaced at runtime",
            HERE,
            {FILE: _current(TWO_BATTERIES)},
            [],
            [
                ["new", {}],
                ["set", batteries, {"a": {"min_soc_percentage": 20}}],
                ["state"],
                ["update"],
                ["get", batteries],
                ["config_json"],
                ["merge", {"devices": {"batteries": {"c": {"min_soc_percentage": 30}}}}],
                ["set", min_soc, 21],
                ["update"],
                ["state"],
                ["config_json"],
                ["set", batteries, None],
                ["update"],
                ["get", batteries],
                ["save"],
                ["file", FILE],
                ["reset"],
                ["get", batteries],
                ["state"],
                ["set", "devices", {"max_batteries": 2, "batteries": {"d": {}}}],
                ["update"],
                ["state"],
                ["set", batteries, {"x": {"device_id": "y"}}],
                ["state"],
            ],
        ),
        (
            "group of the environment replaced at runtime",
            [*HERE, ["EOS_DEVICES__BATTERIES", '{"e": {"min_soc_percentage": 5}}']],
            {FILE: _current(TWO_BATTERIES)},
            [],
            [
                ["new", {}],
                ["set", batteries, {"a": {"min_soc_percentage": 20}}],
                ["update"],
                ["config_json"],
                ["merge", {"devices": {"batteries": {"a": {"min_soc_percentage": 101}}}}],
                ["config_json"],
            ],
        ),
        (
            "group with members other settings need",
            HERE,
            {FILE: _current(HEATED)},
            [],
            [
                ["new", {}],
                ["set", "thermal/zones", {}],
                ["set", "thermal/zones", {"bath": {"zone_id": "bath"}}],
                ["state"],
                ["get", "thermal/zones/living/zone_id"],
                ["set", "devices/heat_sources", {}],
                ["set", "presence/zones", {}],
                ["set", "thermal/zones", {}],
                ["set", "presence/zones", {}],
                ["update"],
                ["state"],
                ["set", "devices/heat_sources", {"hp": {**HEAT_PUMP, "zone_ids": ["none"]}}],
                ["update"],
                ["config_json"],
            ],
        ),
        (
            "import limit of replaced inverters",
            HERE,
            {
                FILE: _current(
                    {
                        "devices": {
                            "inverters": {
                                "i": {"device_id": "i", "max_grid_import_power_w": 7000.0}
                            }
                        }
                    }
                )
            },
            [],
            [
                ["new", {}],
                ["get", "devices/grid_connection/import_limit_w"],
                ["set", "devices/inverters", {"j": {"device_id": "j"}}],
                ["state"],
                ["update"],
                ["get", "devices/grid_connection/import_limit_w"],
                ["config_json"],
                ["merge", {"devices": {"grid_connection": {"import_limit_w": 8000.0}}}],
                ["state"],
                ["get", "devices/grid_connection/import_limit_w"],
                ["set", "devices/inverters/j/max_grid_import_power_w", 6000.0],
                ["update"],
                ["get", "devices/grid_connection/import_limit_w"],
                ["state"],
            ],
        ),
        (
            "refused updates change nothing",
            HERE,
            {FILE: _current(HEATED)},
            [],
            [
                ["new", {}],
                ["merge", {"thermal": {"zones": {"living": {"presence_area_id": "none"}}}}],
                ["merge", {"server": {"port": 9000}, "prediction": {"hours": "x"}}],
                ["merge", {"devices": {"batteries": {"hp": {}}}}],
                ["get", "server/port"],
                ["config_json"],
                ["state"],
            ],
        ),
        (
            "empty and null values survive the file",
            HERE,
            {},
            [],
            [
                ["new", {}],
                ["set", "devices/home_appliances", {"dw": {"consumption_wh": 1000}}],
                ["set", "devices/home_appliances/dw/time_windows", {"windows": []}],
                ["set", "measurement/historic_hours", None],
                ["set", "measurement/emr_max_gap_seconds", None],
                ["set", "database/autosave_interval_sec", None],
                ["set", "database/compaction_interval_sec", None],
                ["set", "thermal/electric_power_block_seconds", None],
                ["set", "prediction/hours", None],
                ["config_json"],
                ["save"],
                ["new", {}],
                ["get", "measurement/historic_hours"],
                ["get", "devices/home_appliances/dw/time_windows"],
                ["get", "database/autosave_interval_sec"],
                ["config_json"],
            ],
        ),
        (
            "device times in the zone of the site",
            [*HERE, ["EOS_GENERAL__TIMEZONE_OVERRIDE", "Asia/Tokyo"]],
            {
                FILE: json.dumps(
                    {
                        "general": {"version": "0.4.0", "timezone_override": "Europe/Berlin"},
                        "devices": {
                            "home_appliances": {
                                "dw": {
                                    "consumption_wh": 1000,
                                    "deadline_datetime": "2026-07-01 08:00:00",
                                }
                            }
                        },
                    }
                )
            },
            [],
            [
                ["new", {}],
                ["get", "devices/home_appliances/dw/deadline_datetime"],
                ["file", FILE],
                [
                    "merge",
                    {
                        "general": {"timezone_override": "America/New_York"},
                        "devices": {
                            "home_appliances": {"dw": {"deadline_datetime": "2026-07-01 09:00:00"}}
                        },
                    },
                ],
                ["get", "devices/home_appliances/dw/deadline_datetime"],
                [
                    "set",
                    "devices/home_appliances/dw/deadline_datetime",
                    "2026-07-01 10:00:00",
                ],
                ["get", "devices/home_appliances/dw/deadline_datetime"],
                ["set", "general", {"latitude": 0.0, "longitude": 0.0}],
                ["get", "general/timezone"],
            ],
        ),
        (
            "keys that differ from the ids, in an old file",
            HERE,
            {
                FILE: json.dumps(
                    {
                        "general": {"version": "0.4.0"},
                        **HEATED,
                        "thermal": {"zones": {"old": {"zone_id": "living"}}},
                    }
                )
            },
            [],
            [["new", {}], ["config_json"], ["state"], ["backups"]],
        ),
        (
            "revert replaces what the file and the environment hold",
            [*HERE, ["EOS_SERVER__PORT", "8600"], ["EOS_PREDICTION__HOURS", "72"]],
            {
                FILE: _current(
                    {
                        **TWO_BATTERIES,
                        "general": {"latitude": 5.0, "longitude": 6.0},
                        "optimization": {"horizon_hours": 30},
                        "logging": {"console_level": "DEBUG"},
                    }
                ),
                "EOS.config.20250101000000": json.dumps(
                    {
                        "general": {"version": "0.4.0", "latitude": 7.5},
                        "devices": {"batteries": {"a": {"min_soc_percentage": 40}}},
                        "prediction": {"hours": 48},
                    }
                ),
                "EOS.config.20250102000000": json.dumps(
                    {"general": {"version": "0.4.0"}, "prediction": {"hours": "x"}}
                ),
                "EOS.config.20250103000000": json.dumps(
                    {"general": {"version": "0.4.0"}, "devices": {"batteries": {"a": 1}}}
                ),
                "EOS.config.20250104000000": json.dumps(
                    {
                        "general": {"version": "0.1.0"},
                        "optimization": {
                            "algorithm": "GENETIC0",
                            "genetic0": {"interval_sec": 3600},
                        },
                    }
                ),
                "EOS.config.20250105000000": "[]",
            },
            [],
            [
                ["new", {}],
                ["revert", "20250101000000"],
                ["state"],
                ["config_json"],
                ["get", "server/port"],
                ["get", "prediction/hours"],
                ["get", "general/longitude"],
                ["revert", "20250102000000"],
                ["revert", "20250103000000"],
                ["revert", "20250105000000"],
                ["get", "prediction/hours"],
                ["revert", "20250104000000"],
                ["get", "optimization"],
                ["config_json"],
                ["write", FILE, "{"],
                ["revert", "20250101000000"],
                ["get", latitude],
                ["state"],
                ["autosave"],
                ["file", FILE],
            ],
        ),
        (
            "revert over the former planning settings of the file",
            HERE,
            {
                FILE: _current(
                    {
                        "optimization": {
                            "algorithm": "GENETIC0",
                            "genetic0": {"penalties": {"ev_soc_miss": 5}},
                        },
                        "devices": {
                            "inverters": {
                                "i": {"device_id": "i", "max_grid_import_power_w": 7000.0}
                            }
                        },
                    }
                ),
                "EOS.config.20250101000000": _current(
                    {
                        "devices": {
                            "inverters": {"j": {"device_id": "j"}},
                            "grid_connection": {"import_limit_w": 9000.0},
                        }
                    }
                ),
            },
            [],
            [
                ["new", {}],
                ["get", "optimization"],
                ["revert", "20250101000000"],
                ["get", "optimization"],
                ["get", "devices/grid_connection/import_limit_w"],
                ["state"],
                ["config_json"],
            ],
        ),
    ]


def _sessions() -> list[tuple[str, list[list[str]], dict[str, str], list[str], list[list[Any]]]]:
    """The sessions: label, environment, files, command line, steps."""
    sessions: list[tuple[str, list[list[str]], dict[str, str], list[str], list[list[Any]]]] = []
    add = sessions.append
    full = [["new", {}], *OBSERVE, ["dump"]]
    add(("defaults in an empty folder", HERE, {}, [], full))
    add(
        (
            "defaults, file in EOS_DIR only",
            [["EOS_DIR", ROOT]],
            {},
            [],
            [["new", {}], ["state"], ["listdir"]],
        )
    )
    add(("defaults, platform folder", [], {}, [], [["new", {}], ["state"], ["listdir"]]))
    add(
        (
            "file in the config folder wins",
            [["EOS_DIR", ROOT], ["EOS_CONFIG_DIR", f"{ROOT}/conf"]],
            {"conf/EOS.config.json": _current({"general": {"latitude": 1.5}}), FILE: _current({})},
            [],
            [["new", {}], ["state"], ["get", "general/latitude"], ["listdir"]],
        )
    )
    add(
        (
            "environment values",
            [
                *HERE,
                ["EOS_GENERAL__LATITUDE", "48.1"],
                ["EOS_SERVER__PORT", "8504"],
                ["EOS_LOGGING__CONSOLE_LEVEL", "DEBUG"],
                ["EOS_ELECPRICE__PROVIDER", "ElecPriceAkkudoktor"],
                ["EOS_MEASUREMENT__LOAD_EMR_KEYS", '["load0", "load1"]'],
                ["EOS_FOO", "1"],
                ["eos_general__longitude", "11.6"],
                ["EOS_PREDICTION__HOURS", "72"],
            ],
            {},
            [],
            [["new", {}], *OBSERVE, ["save"], ["file", FILE], ["get", "measurement/load_emr_keys"]],
        )
    )
    add(
        (
            "environment JSON of a section",
            [*HERE, ["EOS_SERVER", '{"port": 8600, "host": "127.0.0.1"}']],
            {},
            [],
            [["new", {}], ["get", "server/port"], ["config_json"], ["state"]],
        )
    )
    add(
        (
            "environment value that is no JSON",
            [*HERE, ["EOS_MEASUREMENT__LOAD_EMR_KEYS", "not json"]],
            {},
            [],
            [["new", {}]],
        )
    )
    add(
        (
            "environment value that is invalid",
            [*HERE, ["EOS_GENERAL__LATITUDE", "north"]],
            {},
            [],
            [["new", {}]],
        )
    )
    add(
        (
            "command line",
            HERE,
            {},
            ["--port", "8601", "--host", "127.0.0.1", "--log_level", "warning"],
            [["new", {}], ["get", "server/port"], ["config_json"], ["save"], ["file", FILE]],
        )
    )
    settings_file = _current(
        {
            "general": {"latitude": 48.1, "longitude": 11.6, "config_save_mode": "MANUAL"},
            "server": {"port": 8510},
            "prediction": {"hours": 72},
        }
    )
    add(
        (
            "current file, nested access",
            HERE,
            {FILE: settings_file},
            [],
            [
                ["new", {}],
                *OBSERVE,
                ["get", "general/latitude"],
                ["get", "/server/port/"],
                ["get", "general/timezone"],
                ["get", "general"],
                ["get", "general/nothing"],
                ["get", "server/port/0"],
                ["set", "general/latitude", 50.5],
                ["get", "general/latitude"],
                ["set", "general/latitude", "north"],
                ["get", "general/latitude"],
                ["set", "general/nothing", 1],
                ["set", "server", {"port": 8520}],
                ["get", "server/port"],
                ["state"],
                ["config_json"],
                ["autosave"],
                ["file", FILE],
                ["save"],
                ["file", FILE],
                ["reset"],
                ["get", "general/latitude"],
                ["state"],
            ],
        )
    )
    add(
        (
            "merge, reset, update",
            HERE,
            {FILE: _current({"general": {"latitude": 10.0}})},
            [],
            [
                ["new", {}],
                ["merge", {"general": {"latitude": 20.0}, "prediction": {"hours": 60}}],
                ["get", "general/latitude"],
                ["state"],
                ["merge", {"general": {"latitude": "north"}}],
                ["get", "general/latitude"],
                ["merge_settings", {"server": {"port": 8530}}],
                ["get", "server/port"],
                ["config_json"],
                ["write", FILE, _current({"general": {"latitude": 30.0}})],
                ["update"],
                ["get", "general/latitude"],
                ["reset"],
                ["get", "general/latitude"],
                ["autosave"],
                ["file", FILE],
                ["state"],
            ],
        )
    )
    add(
        (
            "init values",
            HERE,
            {},
            [],
            [
                ["new", {"general": {"latitude": 1.25}}],
                ["get", "general/latitude"],
                ["config_json"],
                ["update"],
                ["get", "general/latitude"],
            ],
        )
    )
    for name in TESTDATA_FILES:
        add(
            (
                f"old file {name}",
                HERE,
                {FILE: _testdata(name)},
                [],
                [["new", {}], *OBSERVE, ["backups"], ["dump"]],
            )
        )
    for label, text in [
        ("invalid JSON", "{ not json"),
        ("empty file", ""),
        ("BOM", "﻿" + _current({})),
        ("a list", "[]"),
        ("a number", "1"),
        ("old version, list of pairs", json.dumps([["general", {"latitude": 3.0}]])),
    ]:
        add(
            (
                f"unreadable file: {label}",
                HERE,
                {FILE: text},
                [],
                [
                    ["new", {}],
                    *OBSERVE,
                    ["autosave"],
                    ["file", FILE],
                    ["save"],
                    ["listdir"],
                    ["state"],
                ],
            )
        )
    add(
        (
            "current file with an invalid value starts",
            HERE,
            {FILE: _current({"general": {"latitude": "north"}})},
            [],
            [["new", {}], ["listdir"]],
        )
    )
    add(
        (
            "old file with an invalid value starts",
            HERE,
            {FILE: json.dumps({"general": {"version": "0.1.0", "latitude": "north"}})},
            [],
            [["new", {}], ["listdir"]],
        )
    )
    add(
        (
            "old file that cannot be migrated blocks planning",
            HERE,
            {FILE: json.dumps({"general": {"version": "0.1.0"}, "devices": {"batteries": [1]}})},
            [],
            [["new", {}], *OBSERVE, ["save"], ["autosave"], ["file", FILE]],
        )
    )
    backups = {
        FILE: _current({"general": {"latitude": 5.0}}),
        "EOS.config.20250101000000": json.dumps({"general": {"version": "0.1.0", "latitude": 7.5}}),
        "EOS.config.unreadable.20250101000000": "{",
        "EOS.config.broken": "{",
    }
    add(
        (
            "backups and revert",
            HERE,
            {k: v for k, v in backups.items() if k != "EOS.config.broken"},
            [],
            [
                ["new", {}],
                ["backups"],
                ["revert", "20250101000000"],
                ["get", "general/latitude"],
                ["state"],
                ["config_json"],
                ["revert", "missing"],
                ["revert", "../x"],
                ["revert", ""],
                ["write", "EOS.config.broken", "{"],
                ["backups"],
                ["revert", "broken"],
                ["reset"],
                ["get", "general/latitude"],
            ],
        )
    )
    add(
        (
            "former planning paths",
            HERE,
            {},
            [],
            [
                ["new", {}],
                ["get", "optimization/algorithm"],
                ["get", "optimization/algorithms"],
                ["get", "optimization/genetic"],
                ["get", "optimization/genetic0"],
                ["get", "optimization/genetic/horizon_hours"],
                ["set", "optimization/genetic", {"horizon_hours": 30}],
                ["get", "optimization/horizon_hours"],
                ["set", "optimization/genetic", 3],
                ["set", "optimization/genetic/individuals", 300],
                ["set", "optimization/algorithm", "GENETIC"],
                ["state"],
                ["config_json"],
            ],
        )
    )
    add(
        (
            "devices at runtime",
            HERE,
            {},
            [],
            [
                ["new", {}],
                [
                    "set",
                    "devices/batteries",
                    {"bat1": {"device_id": "bat1", "battery_profile": "legacy-flat"}},
                ],
                ["get", "devices/batteries/bat1/min_soc_percentage"],
                ["set", "devices/batteries/bat1/min_soc_percentage", 15],
                ["get", "devices/batteries/bat1/min_soc_percentage"],
                ["state"],
                ["config_json"],
                ["set", "devices/batteries/bat2/min_soc_percentage", 15],
                ["merge", {"devices": {"batteries": {"bat1": {"max_soc_percentage": 90}}}}],
                ["get", "devices/batteries/bat1/max_soc_percentage"],
                ["get", "devices/batteries/bat1/min_soc_percentage"],
                ["state"],
                ["set", "devices/grid_connection/import_limit_w", 9000.0],
                ["get", "devices/inverters/inv1/max_grid_import_power_w"],
                ["config_json"],
            ],
        )
    )
    add(
        (
            "device schedules and tariffs survive autosave and restart",
            HERE,
            {FILE: _current(_scheduled_settings())},
            [],
            [
                ["new", {}],
                ["get", "devices/home_appliances/pump/effective_num_cycles"],
                ["get", "devices/batteries/bat/capacity_estimate"],
                ["get", "devices/home_appliances/pump/deadline_datetime"],
                ["get", "devices/batteries/bat/reserve_soc_time_windows/windows/0/duration"],
                ["get", "devices/batteries/bat/reserve_soc_time_windows/windows/0/start_time"],
                ["settings_data"],
                ["set", "elecfee/elecfeefixed/feedin_percent_amt/windows/0/value", 3],
                ["set", "devices/batteries/bat/reserve_soc_time_windows/windows/0/value", 57],
                ["set", "devices/home_appliances/pump/deadline_datetime", "2026-07-16T02:00:00Z"],
                ["update"],
                ["state"],
                ["autosave"],
                ["file", FILE],
                ["new", {}],
                ["settings_data"],
                ["set", "devices/home_appliances/pump/deadline_datetime", "2026-01-01T00:00:00Z"],
                ["set", "presence/absences", [{"start": "2026-01-01", "end": "2025-01-01"}]],
                ["set", "devices/batteries/bat/min_soc_percentage", 60],
                ["save"],
                ["file", FILE],
            ],
        )
    )
    return [*sessions, *_life_cycle_sessions()]


def record() -> list[Case]:
    """Record the cases of the configuration."""
    session = Case(
        "config/eos/config_session",
        config_session,
        "ConfigEOS in a temporary folder: the configuration file found or created, migrated "
        "or unreadable, the environment, the command line and init values, nested access, "
        "merges, resets, saves, backups and the reverting to them.",
    )
    for label, environ, files, argv, steps in _sessions():
        session.call(label, environ, files, argv, steps)

    migrate = Case(
        "config/migrate/migrate_file_data",
        migrate_file_data,
        "migrate_file_data of the configuration files of each version in tests/testdata and "
        "of made-up data at the edges: lists of devices, config entity ids, former fields.",
    )
    for name in TESTDATA_FILES:
        migrate.call(name, json.loads(_testdata(name)))
    migrate.call("schedules and capacity estimate", _scheduled_settings())
    migrate.call(
        "legacy fixed rates",
        {
            "elecprice": {
                "elecpricefixed": {
                    "time_windows": {"windows": [{"start_time": "09:00", "value": 0.25}]}
                }
            },
            "feedintariff": {"feedintarifffixed": {"feed_in_tariff_kwh": "0.12"}},
        },
    )
    for label, data in [
        ("empty", {}),
        ("list of pairs", [["general", {"latitude": 1.0}]]),
        ("a number", 1),
        ("device list without ids", {"devices": {"batteries": [{"capacity_wh": 5000}, {}]}}),
        (
            "device list, duplicate ids",
            {"devices": {"batteries": [{"device_id": "a"}, {"device_id": "a"}]}},
        ),
        ("device list, item no object", {"devices": {"inverters": [1]}}),
        ("device id no str", {"devices": {"home_appliances": [{"device_id": 5}]}}),
        (
            "inverter fields",
            {
                "general": {"version": "0.2.0"},
                "devices": {
                    "inverters": [
                        {"device_id": "inv1", "max_power_w": 8000, "ac_to_dc_efficiency": 0},
                    ]
                },
            },
        ),
        (
            "config entity ids by position",
            {
                "devices": {"batteries": [{"device_id": "battery1"}, {}]},
                "adapter": {
                    "homeassistant": {
                        "config_entity_ids": {
                            "devices/batteries/0/min_soc_percentage": "number.a",
                            "devices/batteries/1/capacity_wh": "number.b",
                            "devices/batteries/7/max_charge_power_w": "number.c",
                            "devices/batteries/battery1/cell_chemistry": "sensor.d",
                            "optimization/genetic/horizon_hours": "number.e",
                        }
                    }
                },
            },
        ),
        (
            "solution entity ids",
            {"adapter": {"homeassistant": {"optimization_solution_entity_ids": "sensor.x"}}},
        ),
        ("ev charge rates", {"optimization": {"ev_available_charge_rates_percent": [0, 50, 100]}}),
        ("ev charge rates, no list", {"optimization": {"ev_available_charge_rates_percent": "ab"}}),
        ("logging level", {"logging": {"level": "INFO", "root_level": "DEBUG"}}),
        ("load names", {"measurement": {"load0_name": "a", "load2_name": "c"}}),
        ("unknown fields", {"general": {"nothing": 1}, "nothing": {"a": 1}}),
        ("data folder none", {"general": {"data_folder_path": None}}),
        ("computed fields", {"general": {"timezone": "x", "data_output_path": "/x"}}),
        ("invalid optimization", {"optimization": {"horizon_hours": "x"}}),
        (
            "invalid devices",
            {"devices": {"batteries": {"a": {"min_soc_percentage": 101}, "b": {"device_id": 1}}}},
        ),
        ("invalid zone", {"thermal": {"zones": {"a": {"zone_id": "a", "nothing": 1}}}}),
        ("invalid values left out", {"prediction": {"hours": "x"}, "server": {"port": -1}}),
        (
            "entries keyed by another id",
            {
                "devices": {
                    "batteries": {"0": {"device_id": "bat"}, "ev": {}},
                    "home_appliances": {"x": {"device_id": "dw", "consumption_wh": 1000}},
                },
                "thermal": {"zones": {"z": {"zone_id": "living"}}},
                "adapter": {
                    "homeassistant": {
                        "config_entity_ids": {
                            "devices/batteries/bat/min_soc_percentage": "number.old",
                            "devices/batteries/0/min_soc_percentage": "number.a",
                            "devices/batteries/ev/min_soc_percentage": "number.b",
                            "thermal/zones/z/zone_id": "number.c",
                        },
                        "device_measurement_entity_ids": {"0-soc-factor": "sensor.a"},
                    }
                },
            },
        ),
        (
            "two entries with one id",
            {"devices": {"batteries": {"a": {"device_id": "b"}, "b": {"device_id": "b"}}}},
        ),
        (
            "two zones with one id",
            {"thermal": {"zones": {"a": {"zone_id": "b"}, "b": {}}}},
        ),
        (
            "ev charge rates, fractions",
            {"optimization": {"ev_available_charge_rates_percent": [0, 0.5, 1.0]}},
        ),
        ("ev charge rates, empty", {"optimization": {"ev_available_charge_rates_percent": []}}),
        (
            "nulls that switch something off",
            {
                "database": {"autosave_interval_sec": None, "compaction_interval_sec": None},
                "measurement": {"historic_hours": None, "emr_max_gap_seconds": None},
                "thermal": {"electric_power_block_seconds": None},
                "prediction": {"hours": None},
            },
        ),
        (
            "windows that never allow a run",
            {
                "devices": {
                    "home_appliances": {
                        "dw": {"consumption_wh": 1000, "time_windows": {"windows": []}},
                        "wm": {"consumption_wh": 1000, "time_windows": {}},
                        "td": {"consumption_wh": 1000, "time_windows": None},
                    }
                }
            },
        ),
        (
            "device time at the site of the data",
            {
                "general": {"timezone_override": "Asia/Tokyo", "latitude": "north"},
                "devices": {
                    "home_appliances": {
                        "dw": {"consumption_wh": 1000, "deadline_datetime": "2026-07-01 08:00:00"}
                    }
                },
            },
        ),
    ]:
        migrate.call(label, data)

    empty = Case(
        "config/migrate/remove_empty",
        remove_empty,
        "remove_empty: nested empty values pruned, the battery rates kept as empty lists.",
    )
    empty_values: list[tuple[str, Any]] = [
        ("scalar", 1),
        ("none", None),
        ("nested", {"a": {"b": {}, "c": []}, "d": [None, {}, [], 1], "e": 0, "f": ""}),
        ("rates", {"discharge_rates": [], "grid_export_rates": [], "charge_rates": []}),
        ("list of lists", [[[]], [{}], [1]]),
        ("deep", {"a": [{"b": [{"c": {}}]}]}),
        ("windows", {"dw": {"time_windows": {}, "windows": [], "x": {"cycle_time_windows": {}}}}),
        ("windows of a list", [{"reserve_soc_time_windows": {}}, {"time_windows": []}]),
        (
            "nulls",
            {
                "database": {"autosave_interval_sec": None, "path": None},
                "measurement": {"historic_hours": None, "x": {"historic_hours": None}},
                "x": {"measurement": {"historic_hours": None}},
            },
        ),
    ]
    for label, value in empty_values:
        empty.call(label, value)
    nested = Case(
        "config/eos/nested_value",
        nested_value,
        "ConfigEOS.get_nested_value and set_nested_value as GET and PUT /v1/config/{path} use "
        "them: each path read, each value set and read back, with the runtime settings.",
    )
    for path in GET_PATHS:
        nested.call(f"get {path!r}", HERE, {}, [], [["new", {}], ["get", path]])
    for path, value in SET_VALUES:
        nested.call(
            f"set {path!r} to {json.dumps(value)}",
            HERE,
            {},
            [],
            [["new", {}], ["set", path, value], ["get", path], ["state"]],
        )

    environ_case = Case(
        "config/eos/environment",
        environment,
        "ConfigEOS started with environment variables: nested names, lists, JSON values, "
        "case, unknown and invalid values.",
    )
    for label, environ, path in ENVIRONMENTS:
        environ_case.call(
            label,
            [*HERE, *environ],
            {},
            [],
            [["new", {}], ["get", path], ["config_json"]],
        )
    return [session, migrate, empty, nested, environ_case]
