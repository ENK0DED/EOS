"""Golden cases of the settings logic of ``akkudoktoreos.config.config`` without models.

``rust/crates/eos-settings`` (module ``eosconfig``) reproduces the parts of ``config.py``
that need no other package of EOS: the paths of the data folder and of the configuration
file, the creation of a minimum configuration file, the source order of ``ConfigEOS``, the
choice of the former optimizer section, the merge of runtime settings and what is kept out
of a saved configuration file, and the sources of ``SettingsEOS``.

A call runs in a temporary working folder with the given files, folders, links and modes,
with the given environment as ``os.environ``; ``platformdirs``, ``__version__`` and
``tempfile.mkdtemp`` of ``config.py`` return given values. ``<root>`` stands for the
temporary folder in arguments and results. ``ConfigEOS`` is never instantiated and the real
configuration of the machine is not touched; the class attributes a function sets are
restored.

The closures of ``ConfigEOS.settings_customise_sources`` (``lazy_config_file_settings``,
``lazy_data_folder_path_settings``, ``former_section``, ``loaded_source``) are built from
their code objects with the cells they close over, so their own code runs.
"""

import contextlib
import enum
import os
import resource
import signal
import tempfile
import types
from pathlib import Path
from typing import Any, Callable, Iterator, Mapping, Optional, Sequence
from unittest import mock

from pydantic._internal._utils import deep_update

from akkudoktoreos.config import config, configabc
from akkudoktoreos.core.version import __version__

from parity.case import Case
from parity.pydanticcodec import decode, encode

ROOT = "<root>"


class Penalties(enum.StrEnum):
    """A ``str`` enum whose values are JSON texts, as a former ``penalties`` may be."""

    TEXT = '{"a": [1, 2]}'
    LONE = '"\\ud800"'


ENUMS: dict[str, type[enum.Enum]] = {"Penalties": Penalties}


# --------------------------------------------------------------------------------------
# The world of a call
# --------------------------------------------------------------------------------------
def _text(text: str) -> str | bytes:
    """``text``, or ``os.fsencode(text)`` where it holds a surrogate of a byte of a name.

    A file name that is not UTF-8 reaches Python as ``str`` with surrogates
    (``surrogateescape``), which a golden file cannot hold as text.
    """
    try:
        text.encode("utf-8")
    except UnicodeEncodeError:
        return os.fsencode(text)
    return text


def _rooted(value: Any, root: str) -> Any:
    """Return ``value`` with the temporary folder ``root`` written as ``<root>``.

    A name that is not UTF-8 is returned as its bytes (``_text``).
    """
    if isinstance(value, str):
        return _text(value.replace(root, ROOT))
    if isinstance(value, Path):
        return ["path", type(value).__name__, _text(str(value).replace(root, ROOT))]
    if isinstance(value, dict):
        return {key: _rooted(item, root) for key, item in value.items()}
    if isinstance(value, list):
        return [_rooted(item, root) for item in value]
    return value


@contextlib.contextmanager
def world(
    environ: list[list[str]],
    folders: Sequence[str | bytes],
    files: dict[str, str],
    links: Mapping[str, str | bytes],
    modes: dict[str, int],
) -> Iterator[str]:
    """Run in a temporary working folder with ``environ`` as ``os.environ``.

    Creates the ``folders``, the ``files`` (text), the symbolic ``links`` (name to target)
    and sets the ``modes``, in that order; ``<root>`` in the environment and in link
    targets is the folder. A folder or link target given as ``bytes`` is a name that need
    not be UTF-8. Yields its real path and restores everything afterwards.
    """
    saved_environ = dict(os.environ)
    saved_cwd = os.getcwd()
    with tempfile.TemporaryDirectory(prefix="eos-settings-") as folder:
        root = os.path.realpath(folder)
        for name in folders:
            os.makedirs(os.path.join(os.fsencode(root), os.fsencode(name)), exist_ok=True)
        for name, text in files.items():
            Path(root, name).parent.mkdir(parents=True, exist_ok=True)
            Path(root, name).write_text(text, encoding="utf-8")
        for name, target in links.items():
            os.symlink(
                os.fsencode(target).replace(ROOT.encode(), os.fsencode(root)), Path(root, name)
            )
        for name, mode in modes.items():
            Path(root, name).chmod(mode)
        os.environ.clear()
        for key, value in environ:
            os.environ[key] = value.replace(ROOT, root)
        os.chdir(root)
        try:
            with mock.patch.object(config, "logger", mock.Mock()):
                yield root
        finally:
            os.chdir(saved_cwd)
            os.environ.clear()
            os.environ.update(saved_environ)
            for name in modes:
                Path(root, name).chmod(0o700)


def _platform(root: str, user_data_dir: str, user_config_dir: str) -> contextlib.ExitStack:
    """Patch the ``platformdirs`` functions of ``config.py`` to return the given folders."""
    stack = contextlib.ExitStack()
    data = user_data_dir.replace(ROOT, root)
    conf = user_config_dir.replace(ROOT, root)
    stack.enter_context(mock.patch.object(config, "user_data_dir", lambda *_: data))
    stack.enter_context(mock.patch.object(config, "user_config_dir", lambda *_: conf))
    return stack


def _closure(name: str, cells: dict[str, Any]) -> Callable[..., Any]:
    """Build the closure ``name`` of ``ConfigEOS.settings_customise_sources`` from its code."""
    outer = config.ConfigEOS.settings_customise_sources.__func__.__code__  # type: ignore[attr-defined]
    for const in outer.co_consts:
        if isinstance(const, types.CodeType) and const.co_name == name:
            code = const
            break
        if isinstance(const, types.CodeType):
            inner = [c for c in const.co_consts if isinstance(c, types.CodeType)]
            found = [c for c in inner if c.co_name == name]
            if found:
                code = found[0]
                break
    else:
        raise LookupError(name)
    closure = tuple(types.CellType(cells[var]) for var in code.co_freevars)
    return types.FunctionType(code, config.__dict__, name, None, closure)


def _file_text(root: str, path: Path) -> Optional[str]:
    """The text of the file at ``path`` if it is below ``root``."""
    if str(path).startswith(root) and path.is_file():
        return path.read_text(encoding="utf-8")
    return None


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------
def get_absolute_path(
    basepath: Optional[str], subpath: Optional[str], base_is_path: bool, sub_is_path: bool
) -> Any:
    """``get_absolute_path`` of a ``str`` or a ``Path`` (``*_is_path``) each."""
    base: Optional[Path | str] = (
        Path(basepath) if base_is_path and basepath is not None else basepath
    )
    sub: Optional[Path | str] = Path(subpath) if sub_is_path and subpath is not None else subpath
    result = config.get_absolute_path(base, sub)
    return None if result is None else ["path", type(result).__name__, str(result)]


def is_home_assistant_addon(environ: list[list[str]]) -> bool:
    """``is_home_assistant_addon()`` with ``environ``."""
    with world(environ, [], {}, {}, {}):
        return configabc.is_home_assistant_addon()


def default_data_folder_path(
    environ: list[list[str]],
    folders: list[str],
    files: dict[str, str],
    links: dict[str, str],
    modes: dict[str, int],
    user_data_dir: str,
) -> dict[str, Any]:
    """``default_data_folder_path()``: the path and whether it is a folder afterwards.

    ``is_dir`` only below the temporary folder (``None`` for ``/data`` of the add-on, which
    is a folder of the machine). An exception is returned as ``{"error": [class,
    message]}``, its message with ``<root>``.
    """
    with world(environ, folders, files, links, modes) as root, _platform(root, user_data_dir, ""):
        try:
            path = config.default_data_folder_path()
        except Exception as error:
            return {"error": [type(error).__name__, _rooted(str(error), root)]}
        is_dir = path.is_dir() if str(path).startswith(root) else None
        return {"path": _rooted(path, root), "is_dir": is_dir}


def get_config_file_path(
    environ: list[list[str]],
    folders: list[str],
    files: dict[str, str],
    links: dict[str, str],
    modes: dict[str, int],
    user_config_dir: str,
) -> Any:
    """``ConfigEOS._get_config_file_path()``: the path and whether the file exists.

    An exception is returned as ``{"error": [class, message]}``, its message with
    ``<root>``.
    """
    with world(environ, folders, files, links, modes) as root, _platform(root, "", user_config_dir):
        try:
            path, exists = config.ConfigEOS._get_config_file_path()
        except Exception as error:
            return {"error": [type(error).__name__, _rooted(str(error), root)]}
        return [_rooted(path, root), exists]


@contextlib.contextmanager
def _setup(root: str, version: str, mkdtemp: str) -> Iterator[None]:
    """Patch ``__version__`` and ``tempfile.mkdtemp`` and keep the class attributes."""
    general = config.GeneralSettings
    saved = (general._config_folder_path, general._config_file_path)
    saved_cls = config.ConfigEOS.__dict__.get("_config_file_path")
    with (
        mock.patch.object(config, "__version__", version),
        # Built from the version when the module is imported.
        mock.patch.object(
            config,
            "MINIMUM_CONFIG_CONTENT",
            config.MINIMUM_CONFIG_CONTENT.replace(__version__, version),
        ),
        mock.patch.object(config.tempfile, "mkdtemp", lambda: mkdtemp.replace(ROOT, root)),
    ):
        try:
            yield
        finally:
            general._config_folder_path, general._config_file_path = saved
            config.ConfigEOS._config_file_path = saved_cls


def setup_config_file(
    environ: list[list[str]],
    folders: list[str],
    files: dict[str, str],
    links: dict[str, str],
    modes: dict[str, int],
    user_config_dir: str,
    version: str,
    mkdtemp: str,
) -> dict[str, Any]:
    """``ConfigEOS._setup_config_file()``: the path, its text and the remembered paths.

    An exception is returned as ``{"error": [class, message]}``, its message with
    ``<root>``.
    """
    return _setup_config_file(
        environ, folders, files, links, modes, user_config_dir, version, mkdtemp, False
    )


def setup_config_file_no_space(
    environ: list[list[str]],
    folders: list[str],
    files: dict[str, str],
    links: dict[str, str],
    modes: dict[str, int],
    user_config_dir: str,
    version: str,
    mkdtemp: str,
) -> dict[str, Any]:
    """``ConfigEOS._setup_config_file()`` under a file size limit of 0 bytes.

    Creating a file works, each write to it fails with ``EFBIG`` (``RLIMIT_FSIZE`` of 0,
    ``SIGXFSZ`` ignored). Returns as :func:`setup_config_file`.
    """
    return _setup_config_file(
        environ, folders, files, links, modes, user_config_dir, version, mkdtemp, True
    )


@contextlib.contextmanager
def _no_file_space(enabled: bool) -> Iterator[None]:
    """A file size limit of 0 bytes with ``SIGXFSZ`` ignored, if ``enabled``."""
    if not enabled:
        yield
        return
    soft, hard = resource.getrlimit(resource.RLIMIT_FSIZE)
    handler = signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
    resource.setrlimit(resource.RLIMIT_FSIZE, (0, hard))
    try:
        yield
    finally:
        resource.setrlimit(resource.RLIMIT_FSIZE, (soft, hard))
        signal.signal(signal.SIGXFSZ, handler)


def _setup_config_file(
    environ: list[list[str]],
    folders: list[str],
    files: dict[str, str],
    links: dict[str, str],
    modes: dict[str, int],
    user_config_dir: str,
    version: str,
    mkdtemp: str,
    no_space: bool,
) -> dict[str, Any]:
    """``ConfigEOS._setup_config_file()`` in a world, with no file space if ``no_space``."""
    with (
        world(environ, folders, files, links, modes) as root,
        _platform(root, "", user_config_dir),
        _setup(root, version, mkdtemp),
    ):
        try:
            with _no_file_space(no_space):
                path = config.ConfigEOS._setup_config_file()
        except Exception as error:
            return {"error": [type(error).__name__, _rooted(str(error), root)]}
        general = config.GeneralSettings
        return {
            "path": _rooted(path, root),
            "text": _file_text(root, path),
            "folder": _rooted(general._config_folder_path, root),
            "file": _rooted(general._config_file_path, root),
        }


def lazy_config_file_settings(
    environ: list[list[str]],
    folders: list[str],
    files: dict[str, str],
    links: dict[str, str],
    modes: dict[str, int],
    user_config_dir: str,
    version: str,
    mkdtemp: str,
    package_root: str,
) -> dict[str, Any]:
    """``lazy_config_file_settings()`` of ``ConfigEOS`` below the package root given.

    An exception is returned as ``{"error": [class, message]}``, its message with
    ``<root>``.
    """
    with (
        world(environ, folders, files, links, modes) as root,
        _platform(root, "", user_config_dir),
        _setup(root, version, mkdtemp),
        mock.patch.object(
            config.ConfigEOS, "package_root_path", Path(package_root.replace(ROOT, root))
        ),
    ):
        source = _closure("lazy_config_file_settings", {"cls": config.ConfigEOS})
        try:
            settings = source()
        except Exception as error:
            return {"error": [type(error).__name__, _rooted(str(error), root)]}
        path = config.ConfigEOS._config_file_path
        if path is None:
            raise RuntimeError("lazy_config_file_settings set no path")
        return {
            "settings": encode(settings),
            "path": _rooted(path, root),
            "text": _file_text(root, path),
        }


def lazy_data_folder_path_settings(
    environ: list[list[str]],
    folders: list[str],
    files: dict[str, str],
    links: dict[str, str],
    modes: dict[str, int],
    user_data_dir: str,
) -> Any:
    """``lazy_data_folder_path_settings()`` of ``ConfigEOS``."""
    with world(environ, folders, files, links, modes) as root, _platform(root, user_data_dir, ""):
        return _rooted(_closure("lazy_data_folder_path_settings", {})(), root)


def former_section(loaded: Any) -> str:
    """``former_section()`` of ``ConfigEOS`` over the settings of the sources ``loaded``."""
    settings = decode(loaded, {}, {})
    return str(_closure("former_section", {"loaded_settings": lambda: settings})())


def loaded_source(loaded: Any, position: int) -> Any:
    """``loaded(position)()`` of ``ConfigEOS`` over the settings of the sources ``loaded``."""
    settings = decode(loaded, ENUMS, {})
    loaded_settings = lambda: settings  # noqa: E731
    section = _closure("former_section", {"loaded_settings": loaded_settings})
    source = _closure(
        "loaded_source",
        {"former_section": section, "loaded_settings": loaded_settings, "position": position},
    )
    return encode(source())


def keep_out_of_config_file(
    config_data: Any, unsaved: Any, built: Any, file: Any, init: Any, runtime: Any
) -> Any:
    """``_keep_out_of_config_file(...)``: the configuration to save after the call."""
    values = decode(config_data, {}, {})
    config._keep_out_of_config_file(
        values,
        decode(unsaved, {}, {}),
        decode(built, {}, {}),
        decode(file, {}, {}),
        decode(init, {}, {}),
        decode(runtime, {}, {}),
    )
    return encode(values)


def merge_settings(settings: Any, update: Any) -> Any:
    """``_merge_settings(settings, update)`` of values that are no models."""
    return encode(config._merge_settings(decode(settings, {}, {}), decode(update, {}, {})))


def settings_eos_build(environ: list[list[str]], init: Any) -> dict[str, Any]:
    """The sources of ``SettingsEOS(**init)``: the values of each and the merged values."""
    cls = config.SettingsEOS
    states: list[list[Any]] = []

    def capture(_cls: type, collected: dict[str, dict[str, Any]]) -> None:
        states.extend([name, encode(state)] for name, state in collected.items())

    from pydantic_settings import main as settings_main

    with world(environ, [], {}, {}, {}):
        sources, init_kwargs = cls._settings_init_sources(_init_kwargs=decode(init, {}, {}))
        with (
            mock.patch.object(settings_main, "_settings_debug_enabled", lambda: True),
            mock.patch.object(
                settings_main, "logger", mock.Mock(**{"isEnabledFor.return_value": True})
            ),
            mock.patch.object(cls, "_settings_log_debug", classmethod(capture)),
        ):
            values = cls._settings_build_values(sources, init_kwargs)
    return {"states": states, "values": encode(values)}


def config_eos_sources() -> list[str]:
    """The ``__name__`` of each source ``ConfigEOS.settings_customise_sources`` returns."""
    unused: Any = object()  # the sources are not called
    sources = config.ConfigEOS.settings_customise_sources(
        config.ConfigEOS, unused, unused, unused, unused
    )
    return [str(getattr(source, "__name__")) for source in sources]


def config_eos_source_values(values: Any) -> list[Any]:
    """What each source of ``ConfigEOS`` returns where source ``i`` loads ``values[i]``.

    Each source is ``loaded(position)`` built from its code (``remembered`` only stores
    the settings), named as ``settings_customise_sources`` names it. Returns ``[name,
    settings]`` per source in priority order and, last, the merge pydantic-settings makes
    of them (``state = deep_update(source_state, state)``).
    """
    loaded = decode(values, {}, {})
    names = config_eos_sources()
    loaded_settings = lambda: loaded  # noqa: E731
    section = _closure("former_section", {"loaded_settings": loaded_settings})
    results: list[Any] = []
    state: dict[str, Any] = {}
    for position, name in enumerate(names):
        source = _closure(
            "loaded_source",
            {"former_section": section, "loaded_settings": loaded_settings, "position": position},
        )
        settings = source()
        results.append([name, encode(settings)])
        state = deep_update(settings, state)
    results.append(encode(state))
    return results


# --------------------------------------------------------------------------------------
# The calls
# --------------------------------------------------------------------------------------
def _env(*pairs: str) -> list[list[str]]:
    """Return ``"KEY=value"`` texts as pairs."""
    return [list(pair.split("=", 1)) for pair in pairs]


def _place(
    folders: Optional[list[str | bytes]] = None,
    files: Optional[dict[str, str]] = None,
    links: Optional[dict[str, str | bytes]] = None,
    modes: Optional[dict[str, int]] = None,
) -> tuple[list[str | bytes], dict[str, str], dict[str, str | bytes], dict[str, int]]:
    return folders or [], files or {}, links or {}, modes or {}


CONFIG_FILE = config.ConfigEOS.CONFIG_FILE_NAME

DATA_FOLDER_CALLS: list[tuple[str, list[list[str]], tuple[Any, ...], str]] = [
    ("platform folder", [], _place(), "<root>/user/data"),
    ("platform folder relative", [], _place(), "user/data"),
    ("platform folder exists", [], _place(["user/data"]), "<root>/user/data"),
    ("home assistant", _env("HASSIO_TOKEN=x"), _place(), "<root>/user/data"),
    ("supervisor empty", _env("SUPERVISOR_TOKEN="), _place(), "<root>/user/data"),
    ("data dir", _env("EOS_DATA_DIR=<root>/eos/data"), _place(), "<root>/user/data"),
    ("data dir relative", _env("EOS_DATA_DIR=eos/../data/./x"), _place(), "<root>/user/data"),
    ("data dir empty", _env("EOS_DATA_DIR=", "EOS_DIR=eos"), _place(), "<root>/user/data"),
    ("eos dir", _env("EOS_DIR=<root>/eos"), _place(), "<root>/user/data"),
    ("data dir before eos dir", _env("EOS_DIR=eos", "EOS_DATA_DIR=data"), _place(), "user/data"),
    ("data dir is a file", _env("EOS_DATA_DIR=f", "EOS_DIR=eos"), _place(files={"f": "x"}), "u"),
    ("both files", _env("EOS_DATA_DIR=f", "EOS_DIR=f"), _place(files={"f": "x"}), "<root>/u"),
    ("all files", _env("EOS_DATA_DIR=f", "EOS_DIR=f"), _place(files={"f": "x"}), "f/data"),
    ("under a file", [], _place(files={"f": "x"}), "<root>/f/data"),
    ("read-only", _env("EOS_DATA_DIR=ro/data"), _place(["ro"], modes={"ro": 0o500}), "f/x"),
    ("link", _env("EOS_DATA_DIR=l/data"), _place(["real"], links={"l": "real"}), "u"),
    ("link absolute", _env("EOS_DATA_DIR=l/x"), _place(["real"], links={"l": "<root>/real"}), "u"),
    ("link and dots", _env("EOS_DATA_DIR=l/../x"), _place(["a/b"], links={"l": "a/b"}), "u"),
    ("link chain", _env("EOS_DATA_DIR=l1/y"), _place(["t"], links={"l2": "t", "l1": "l2"}), "u"),
    ("link loop", _env("EOS_DATA_DIR=l1/y"), _place(links={"l2": "l1", "l1": "l2"}), "u"),
    ("dangling link", _env("EOS_DATA_DIR=l/y"), _place(links={"l": "missing/z"}), "u"),
    ("trailing slash", _env("EOS_DATA_DIR=d/"), _place(), "u"),
    ("double slash", _env("EOS_DATA_DIR=<root>//d//e"), _place(), "u"),
    ("not searchable", _env("EOS_DATA_DIR=closed/x"), _place(["closed"], modes={"closed": 0}), "u"),
    ("platform folder with NUL", [], _place(), "u\0x"),
    ("link not UTF-8", _env("EOS_DATA_DIR=link"), _place(links={"link": b"target-\xff"}), "u"),
]

CONFIG_FILE_CALLS: list[tuple[str, list[list[str]], tuple[Any, ...], str]] = [
    ("nothing", [], _place(), "<root>/user/config"),
    ("platform folder", [], _place(["user/config"]), "<root>/user/config"),
    ("platform file", [], _place(files={f"user/config/{CONFIG_FILE}": "{}"}), "user/config"),
    ("working folder file", [], _place(files={CONFIG_FILE: "{}"}), "<root>/user/config"),
    ("home assistant", _env("HASSIO_TOKEN=1"), _place(), "<root>/user/config"),
    ("config dir", _env("EOS_CONFIG_DIR=<root>/c"), _place(["c"]), "u"),
    ("config dir missing", _env("EOS_CONFIG_DIR=<root>/c"), _place(), "u"),
    ("config dir relative", _env("EOS_CONFIG_DIR=c"), _place(["c"]), "u"),
    ("config dir file", _env("EOS_CONFIG_DIR=c"), _place(files={f"c/{CONFIG_FILE}": "1"}), "u"),
    (
        "eos dir and config dir",
        _env("EOS_DIR=<root>/e", "EOS_CONFIG_DIR=c"),
        _place(["e/c", "c"], files={f"e/c/{CONFIG_FILE}": "{}"}),
        "u",
    ),
    (
        "eos dir with relative config dir",
        _env("EOS_DIR=<root>/e", "EOS_CONFIG_DIR=c"),
        _place(["e/c"], files={f"e/{CONFIG_FILE}": "{}"}),
        "u",
    ),
    (
        "eos dir with absolute config dir",
        _env("EOS_DIR=e", "EOS_CONFIG_DIR=<root>/c"),
        _place(["e", "c"], files={f"e/{CONFIG_FILE}": "{}"}),
        "u",
    ),
    ("eos dir", _env("EOS_DIR=e"), _place(["e"]), "u"),
    ("eos dir file", _env("EOS_DIR=e"), _place(files={f"e/{CONFIG_FILE}": ""}), "u"),
    ("config name is a folder", _env("EOS_DIR=e"), _place([f"e/{CONFIG_FILE}"]), "u"),
    ("empty variables", _env("EOS_DIR=", "EOS_CONFIG_DIR="), _place(), "u"),
    (
        "first found wins",
        _env("EOS_CONFIG_DIR=c", "EOS_DIR=e"),
        _place(["c"], files={f"e/{CONFIG_FILE}": "{}", f"u/{CONFIG_FILE}": "{}"}),
        "u",
    ),
    ("link", _env("EOS_CONFIG_DIR=l"), _place(["real"], links={"l": "real"}), "u"),
    (
        "config dir not searchable",
        _env("EOS_CONFIG_DIR=closed"),
        _place(["closed"], modes={"closed": 0}),
        "u",
    ),
    ("parent not searchable", _env("EOS_CONFIG_DIR=a/b"), _place(["a/b"], modes={"a": 0}), "u"),
    (
        "parent not searchable, file below",
        _env("EOS_DIR=a/b"),
        _place(["a/b"], files={f"u/{CONFIG_FILE}": "{}"}, modes={"a": 0}),
        "u",
    ),
    ("name too long", _env("EOS_CONFIG_DIR=" + "x" * 300), _place(), "u"),
    ("link loop", _env("EOS_CONFIG_DIR=l1"), _place(links={"l1": "l2", "l2": "l1"}), "u"),
    ("file in the way", _env("EOS_CONFIG_DIR=f/c"), _place(files={"f": "x"}), "u"),
    ("platform folder with NUL", [], _place(), "u\0x"),
    (
        "config dir missing, file elsewhere",
        _env("EOS_CONFIG_DIR=<root>/c", "EOS_DIR=e"),
        _place(files={f"e/{CONFIG_FILE}": "{}"}),
        "u",
    ),
    (
        "config dir missing, eos dir",
        _env("EOS_CONFIG_DIR=<root>/l/c/d", "EOS_DIR=e"),
        _place(["e", "r"], links={"l": "r"}),
        "u",
    ),
    ("eos dir, no platform folder", _env("EOS_DIR=e"), _place(["e"]), "<root>/u"),
    (
        "no platform folder, read-only",
        [],
        _place(["home"], modes={"home": 0o500}),
        "home/.config/eos",
    ),
    ("no platform folder, file in the way", [], _place(files={"f": "x"}), "f/eos"),
    (
        "link not UTF-8",
        _env("EOS_CONFIG_DIR=link"),
        _place([b"t-\xff"], links={"link": b"t-\xff"}),
        "u",
    ),
    (
        "link not UTF-8 after the file",
        _env("EOS_CONFIG_DIR=c", "EOS_DIR=link"),
        _place(["c", b"t-\xff"], files={f"c/{CONFIG_FILE}": "{}"}, links={"link": b"t-\xff"}),
        "u",
    ),
]


def record() -> list[Case]:
    """Record the cases of ``config.py``."""
    absolute = Case(
        "settings/eos/get_absolute_path",
        get_absolute_path,
        "get_absolute_path of str and Path arguments, absolute and relative, None.",
    )
    for base, sub in [
        (None, None), ("/a", None), (None, "b"), (None, "/b"), ("/a", "b"), ("/a", "/b"),
        ("/a/", "b/c"), ("a", "b"), ("a", ""), ("", "b"), ("/a", "../b"), ("/a", "./b"),
        ("//a", "b"), ("///a", "b"), ("/a/./", "b//c/"), (".", "b"), ("/", "b"), ("~", "b"),
    ]:  # fmt: skip
        for base_is_path in (False, True):
            for sub_is_path in (False, True):
                absolute.call(
                    f"{base!r} {sub!r} {base_is_path} {sub_is_path}",
                    base,
                    sub,
                    base_is_path,
                    sub_is_path,
                )
    addon = Case(
        "settings/eos/is_home_assistant_addon",
        is_home_assistant_addon,
        "The add-on is detected by the presence of either token, even an empty one.",
    )
    for label, environ in [
        ("nothing", []),
        ("hassio", _env("HASSIO_TOKEN=x")),
        ("supervisor", _env("SUPERVISOR_TOKEN=x")),
        ("empty", _env("HASSIO_TOKEN=")),
        ("other case", _env("hassio_token=x", "Supervisor_Token=y")),
    ]:
        addon.call(label, environ)

    data_folder = Case(
        "settings/eos/default_data_folder_path",
        default_data_folder_path,
        "default_data_folder_path: the add-on, EOS_DATA_DIR, EOS_DIR, the platform folder and "
        "the working folder, with relative paths, links, files in the way and read-only "
        "folders.",
    )
    data_settings = Case(
        "settings/eos/lazy_data_folder_path_settings",
        lazy_data_folder_path_settings,
        "lazy_data_folder_path_settings of ConfigEOS: the data folder as a nested setting.",
    )
    for label, environ, place, user_dir in DATA_FOLDER_CALLS:
        data_folder.call(label, environ, *place, user_dir)
    for label, environ, place, user_dir in DATA_FOLDER_CALLS[:6]:
        data_settings.call(label, environ, *place, user_dir)

    config_file = Case(
        "settings/eos/get_config_file_path",
        get_config_file_path,
        "ConfigEOS._get_config_file_path: the folders in priority order, the first file "
        "found, the add-on, missing folders, links.",
    )
    for label, environ, place, user_dir in CONFIG_FILE_CALLS:
        config_file.call(label, environ, *place, user_dir)

    setup = Case(
        "settings/eos/setup_config_file",
        setup_config_file,
        "ConfigEOS._setup_config_file: an existing file, a new minimum file, a folder that "
        "cannot be written and the temporary folder in its place.",
    )
    for label, environ, place, user_dir in [
        *CONFIG_FILE_CALLS[:4],
        *CONFIG_FILE_CALLS[5:10],
        *(c for c in CONFIG_FILE_CALLS if "missing, " in c[0] or "no platform folder" in c[0]),
        ("read-only folder", _env("EOS_CONFIG_DIR=ro"), _place(["ro", "tmp"], modes={"ro": 0o500}), "u"),
        ("read-only and no temporary folder", _env("EOS_CONFIG_DIR=ro"), _place(["ro"], modes={"ro": 0o500}), "u"),
        ("config dir not searchable", _env("EOS_CONFIG_DIR=closed"), _place(["closed", "tmp"], modes={"closed": 0}), "u"),
        ("link not UTF-8", _env("EOS_CONFIG_DIR=link"), _place([b"t-\xff"], links={"link": b"t-\xff"}), "u"),
    ]:  # fmt: skip
        setup.call(label, environ, *place, user_dir, "1.2.3", "<root>/tmp")
    setup.call(
        "read-only and a file as temporary folder",
        _env("EOS_CONFIG_DIR=ro"),
        *_place(["ro"], files={"f": "x"}, modes={"ro": 0o500}),
        "u",
        "1.2.3",
        "<root>/f",
    )
    no_space = Case(
        "settings/eos/setup_config_file_no_space",
        setup_config_file_no_space,
        "ConfigEOS._setup_config_file with a file size limit of 0 bytes: the file is "
        "created, writing to it fails, in the folder and in the temporary folder. The "
        "worlds hold no files, so that a replay can run all of it under the limit.",
    )
    no_space.call(
        "config dir and temporary folder",
        _env("EOS_CONFIG_DIR=c"),
        *_place(["c", "tmp"]),
        "u",
        "1.2.3",
        "<root>/tmp",
    )
    no_space.call(
        "temporary folder not there",
        _env("EOS_CONFIG_DIR=c"),
        *_place(["c"]),
        "u",
        "1.2.3",
        "<root>/tmp",
    )
    lazy_file = Case(
        "settings/eos/lazy_config_file_settings",
        lazy_config_file_settings,
        "lazy_config_file_settings of ConfigEOS: as _setup_config_file, but never a new file "
        "below the package root.",
    )
    for label, environ, place, user_dir, package_root in [
        ("new file", [], _place(["user/config"]), "<root>/user/config", "<root>/pkg"),
        ("existing file", [], _place(files={f"pkg/{CONFIG_FILE}": "{}"}), "pkg", "<root>/pkg"),
        ("new file in package", [], _place(["pkg/conf"]), "pkg/conf", "<root>/pkg"),
        ("package is the folder", _env("EOS_CONFIG_DIR=pkg"), _place(["pkg"]), "u", "<root>/pkg"),
        ("package prefix only", _env("EOS_CONFIG_DIR=pkg2"), _place(["pkg2"]), "u", "<root>/pkg"),
        ("package is root", [], _place(["user/config"]), "<root>/user/config", "/"),
        ("read-only", _env("EOS_CONFIG_DIR=ro"), _place(["ro", "tmp"], modes={"ro": 0o500}), "u", "<root>/pkg"),
    ]:  # fmt: skip
        lazy_file.call(label, environ, *place, user_dir, "2.0", "<root>/tmp", package_root)

    former = Case(
        "settings/eos/former_section",
        former_section,
        "former_section of ConfigEOS: the algorithm of the first source that names one.",
    )
    for label, loaded in [
        ("nothing", []),
        ("empty sources", [{}, {}]),
        ("genetic0", [{}, {"optimization": {"algorithm": "GENETIC0"}}]),
        ("genetic", [{"optimization": {"algorithm": "GENETIC"}}]),
        ("other", [{"optimization": {"algorithm": "LP"}}, {"optimization": {"algorithm": "GENETIC0"}}]),
        ("first wins", [{"optimization": {"algorithm": "GENETIC0"}}, {"optimization": {"algorithm": "X"}}]),
        ("not a dict", [{"optimization": None}, {"optimization": ["algorithm"]}, {"optimization": {"algorithm": "GENETIC0"}}]),
        ("no algorithm", [{"optimization": {"horizon": 1}}, {"optimization": {"algorithm": None}}]),
        ("lower case", [{"optimization": {"algorithm": "genetic0"}}]),
    ]:  # fmt: skip
        former.call(label, encode(loaded))
    loaded_case = Case(
        "settings/eos/loaded_source",
        loaded_source,
        "loaded(position)() of ConfigEOS: the settings of the source, with the planning values "
        "of a former optimizer section that is a dict moved to the top of optimization "
        "(former_planning_values), the top-level values first.",
    )
    for label, loaded, position in [
        ("empty", [{}], 0),
        ("values", [{"a": 1}, {"b": {"c": 2}}], 1),
        ("optimization without section", [{"optimization": {"algorithm": "GENETIC0", "genetic": {}}}], 0),
        ("section not a dict", [{"optimization": {"genetic": 5}}], 0),
        ("other section", [{"optimization": {"algorithm": "GENETIC0", "genetic": {"x": 1}}}], 0),
        ("optimization not a dict", [{"optimization": [1]}], 0),
        ("former genetic", [{"optimization": {"genetic": {"horizon_hours": "36"}}}], 0),
        ("former genetic empty", [{"optimization": {"genetic": {}}}], 0),
        ("former genetic all fields", [{"optimization": {"genetic": {"population_size": 5, "penalties": {"p": 1}, "terminal_value_window_hours": 7, "terminal_value_euro_per_kwh": 0.1, "terminal_value_mode": "x", "measurement_max_age_seconds": 60, "tail_horizon_hours": 2, "horizon_hours": 36, "interval_sec": 900}}}], 0),
        ("top level first", [{"optimization": {"horizon_hours": 48, "genetic": {"horizon_hours": 36, "interval_sec": 900}}}], 0),
        ("genetic0 without horizon", [{"optimization": {"algorithm": "GENETIC0", "genetic0": {"horizon_hours": 36, "interval_sec": 3600}}}], 0),
        ("genetic0 named above", [{"optimization": {"algorithm": "GENETIC0"}}, {"optimization": {"genetic0": {"interval_sec": 60}, "genetic": {"interval_sec": 1}}}], 1),
        ("penalties text", [{"optimization": {"genetic": {"penalties": '{"a": [1, 2]}'}}}], 0),
        ("penalties number text", [{"optimization": {"genetic": {"penalties": "5"}}}], 0),
        ("penalties broken", [{"optimization": {"genetic": {"penalties": "{"}}}], 0),
        ("penalties not text", [{"optimization": {"genetic": {"penalties": {"a": "1"}}}}], 0),
        ("penalties too deep", [{"optimization": {"genetic": {"penalties": "[" * 10000}}}], 0),
        ("penalties str enum", [{"optimization": {"genetic": {"penalties": Penalties.TEXT}}}], 0),
        ("penalties replaced, lone surrogate", [{"optimization": {"penalties": 7, "genetic": {"penalties": '"\\ud800"'}}}], 0),
        ("penalties replaced, lone surrogate in a list", [{"optimization": {"penalties": 7, "genetic": {"penalties": '["\\udc00"]'}}}], 0),
        ("penalties replaced, broken", [{"optimization": {"penalties": 7, "genetic": {"penalties": "{"}}}], 0),
        ("penalties replaced, str enum of a lone surrogate", [{"optimization": {"genetic": {"penalties": Penalties.LONE}, "penalties": 7}}], 0),
        ("penalties replaced below the section", [{"optimization": {"z": 1, "genetic": {"penalties": '"\\ud800"', "interval_sec": 5}, "penalties": {"b": 2}}}], 0),
        ("other keys kept in place", [{"a": 1, "optimization": {"z": 0, "genetic": {"interval_sec": 1}}, "b": 2}], 0),
    ]:  # fmt: skip
        loaded_case.call(label, encode(loaded), position)

    keep = Case(
        "settings/eos/keep_out_of_config_file",
        keep_out_of_config_file,
        "_keep_out_of_config_file: values of an unsaved source replaced by those of the file, "
        "sections no other source holds left out, runtime and changed values kept.",
    )
    for label, args in [
        ("nothing", ({}, {}, {}, {}, {}, {})),
        ("unchanged, not in file", ({"a": 1, "b": 2}, {"a": 1}, {"a": 1, "b": 2}, {}, {}, {})),
        ("unchanged, in file", ({"a": 1}, {"a": 1}, {"a": 1}, {"a": 5}, {}, {})),
        ("changed since built", ({"a": 2}, {"a": 1}, {"a": 1}, {"a": 5}, {}, {})),
        ("set at runtime", ({"a": 1}, {"a": 1}, {"a": 1}, {"a": 5}, {}, {"a": 1})),
        ("runtime dict below", ({"s": {"x": 1, "y": 2}}, {"s": {"x": 1}}, {"s": {"x": 1, "y": 2}}, {}, {}, {"s": {"y": 2}})),
        ("section only from source", ({"s": {"x": 1, "id": "d"}}, {"s": {"x": 1}}, {"s": {"x": 1, "id": "d"}}, {}, {}, {})),
        ("section held by file", ({"s": {"x": 1, "y": 2}}, {"s": {"x": 1}}, {"s": {"x": 1, "y": 2}}, {"s": {"y": 2}}, {}, {})),
        ("section held by init", ({"s": {"x": 1, "y": 2}}, {"s": {"x": 1}}, {"s": {"x": 1, "y": 2}}, {}, {"s": {"y": 3}}, {})),
        ("section emptied", ({"s": {"x": 1}}, {"s": {"x": 1}}, {"s": {"x": 1}}, {"s": {}}, {}, {})),
        ("removed since built", ({}, {"s": {"x": 1}}, {"s": {"x": 1}}, {"s": {"x": 2}}, {}, {})),
        ("removed since built, file below", ({}, {"s": {"x": 1}}, {"s": {}}, {"s": {"x": 2}}, {}, {})),
        ("section changed", ({"s": {"x": 1, "y": 9}}, {"s": {"x": 1}}, {"s": {"x": 1, "y": 2}}, {}, {}, {})),
        ("section not a dict now", ({"s": 5}, {"s": {"x": 1}}, {"s": {"x": 1}}, {"s": {"x": 2}}, {}, {})),
        ("empty dict unsaved", ({"s": {}}, {"s": {}}, {"s": {}}, {}, {}, {})),
        ("deep", ({"a": {"b": {"c": 1, "d": 2}}}, {"a": {"b": {"c": 1}}}, {"a": {"b": {"c": 1, "d": 2}}}, {"a": {"b": {"c": 7}}}, {}, {})),
        ("list values", ({"a": [1, 2]}, {"a": [1, 2]}, {"a": [1, 2]}, {"a": [3]}, {}, {})),
        ("missing everywhere", ({}, {"a": 1}, {}, {}, {}, {})),
        ("file not a dict", ({"a": 1}, {"a": 1}, {"a": 1}, None, None, None)),
        ("order", ({"z": 1, "a": 2, "m": 3}, {"a": 2, "z": 1}, {"z": 1, "a": 2, "m": 3}, {"a": 9}, {}, {})),
        ("equal numbers", ({"a": 1.0, "b": True}, {"a": 1, "b": 1}, {"a": 1, "b": 1}, {"a": 2, "b": 3}, {}, {})),
    ]:  # fmt: skip
        keep.call(label, *(encode(arg) for arg in args))

    merge = Case(
        "settings/eos/merge_settings",
        merge_settings,
        "_merge_settings of dicts and other values: an update merged into the settings.",
    )
    for label, settings, update in [
        ("empty", {}, {}),
        ("new keys", {"a": 1}, {"b": 2}),
        ("replace", {"a": 1, "b": 2}, {"a": 3}),
        ("deep", {"a": {"b": 1, "c": 2}}, {"a": {"c": 3, "d": 4}}),
        ("dict over value", {"a": 1}, {"a": {"b": 2}}),
        ("value over dict", {"a": {"b": 2}}, {"a": 1}),
        ("list", {"a": [1, 2]}, {"a": [3]}),
        ("None", {"a": {"b": 1}}, {"a": None}),
        ("scalar", 1, 2),
        ("dict into scalar", 1, {"a": 1}),
        ("order", {"b": 1, "a": 2}, {"c": 3, "a": 4}),
    ]:
        merge.call(label, encode(settings), encode(update))

    eos_build = Case(
        "settings/eos/settings_eos_build",
        settings_eos_build,
        "The sources of SettingsEOS: only the init values, normalized, the environment ignored.",
        causes=True,
    )
    for label, environ, init in [
        ("nothing", [], {}),
        ("environment ignored", _env("EOS_GENERAL__VERSION=1", "EOS_SERVER__PORT=2"), {}),
        ("init values", [], {"general": {"version": "1"}, "server": {"port": 1}}),
        ("init upper case", [], {"GENERAL": {"x": 1}, "Server": None}),
        ("init unknown", [], {"unknown": 1, "general": None}),
        ("init int key", [], {1: 2}),
    ]:
        eos_build.call(label, environ, encode(init))

    sources = Case(
        "settings/eos/config_eos_sources",
        config_eos_sources,
        "The sources of ConfigEOS by name in priority order.",
    )
    sources.call("names")
    source_values = Case(
        "settings/eos/config_eos_source_values",
        config_eos_source_values,
        "The settings each source of ConfigEOS returns, by name in priority order, and their "
        "merge: the source with the highest priority wins.",
    )
    source_values.call(
        "distinct values",
        encode([{"x": i, "only": {f"s{i}": i}, "nested": {"x": i}} for i in range(1, 10)]),
    )
    return [
        absolute,
        addon,
        data_folder,
        data_settings,
        config_file,
        setup,
        no_space,
        lazy_file,
        former,
        loaded_case,
        keep,
        merge,
        eos_build,
        sources,
        source_values,
    ]
