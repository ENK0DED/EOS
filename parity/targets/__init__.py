"""The recording targets.

A target is a module with a function ``record() -> list[Case]``. It owns one folder below
``parity/golden``: recording a target replaces all case files of that folder. To add a
target, write its module here and add it to ``TARGETS``.
"""

from dataclasses import dataclass


@dataclass(frozen=True)
class Target:
    """A recording target.

    Attributes:
        name: Name on the command line.
        folder: Folder below ``parity/golden`` the target owns. All its case names start
            with it.
        module: Module with the ``record`` function.
        summary: One line for ``--list``.
    """

    name: str
    folder: str
    module: str
    summary: str


TARGETS = {
    target.name: target
    for target in (
        Target(
            "libm",
            "libm",
            "parity.targets.libm",
            "math functions (exp, log, pow, ...) as numba, CPython and numpy compute them",
        ),
        Target(
            "numeric",
            "numeric",
            "parity.targets.numeric",
            "Python, numba and numpy semantics that eos-numeric reproduces",
        ),
        Target(
            "models_inverter",
            "models/inverter",
            "parity.targets.modelsinverter",
            "akkudoktoreos.devices.models.inverter",
        ),
        Target(
            "gbm",
            "gbm",
            "parity.targets.gbm",
            "scikit-learn's HistGradientBoostingRegressor as the residual-load price forecast uses it",
        ),
        Target(
            "models_appliance",
            "models/appliance",
            "parity.targets.modelsappliance",
            "akkudoktoreos.devices.models.appliance",
        ),
        Target(
            "models_storage",
            "models/storage",
            "parity.targets.modelsstorage",
            "akkudoktoreos.devices.models.storage",
        ),
        Target(
            "models_thermal",
            "models/thermal",
            "parity.targets.modelsthermal",
            "akkudoktoreos.devices.models.thermal",
        ),
        Target(
            "kernel_selfconsumption",
            "kernel/selfconsumption",
            "parity.targets.kernelselfconsumption",
            "akkudoktoreos.optimization.kernel.selfconsumption",
        ),
        Target(
            "kernel_core",
            "kernel/core",
            "parity.targets.kernelcore",
            "akkudoktoreos.optimization.kernel.core",
        ),
        Target(
            "kernel_problem",
            "kernel/problem",
            "parity.targets.kernelproblem",
            "akkudoktoreos.optimization.kernel.problem",
        ),
        Target(
            "kernel_simulate",
            "kernel/simulate",
            "parity.targets.kernelsimulate",
            "akkudoktoreos.optimization.kernel.simulate",
        ),
        Target(
            "objective",
            "objective/objective",
            "parity.targets.objective",
            "akkudoktoreos.optimization.objective",
        ),
        Target(
            "objective_terminal",
            "objective/terminalvalue",
            "parity.targets.objectiveterminal",
            "akkudoktoreos.optimization.terminalvalue",
        ),
        Target(
            "objective_tail",
            "objective/tailvalue",
            "parity.targets.objectivetail",
            "akkudoktoreos.optimization.tailvalue and its records of solutionmodel",
        ),
        Target(
            "objective_reserve",
            "objective/reserve",
            "parity.targets.objectivereserve",
            "akkudoktoreos.optimization.reserve and fullcharge",
        ),
        Target(
            "pyfmt",
            "pyfmt",
            "parity.targets.pyfmt",
            "the text Python writes for floats and shapes (messages of the reference)",
        ),
        Target(
            "random",
            "random",
            "parity.targets.numpyrandom",
            "numpy.random.default_rng and standard_normal as optimization/search/warmstart.py uses them",
        ),
        Target(
            "linprog",
            "linprog",
            "parity.targets.linprog",
            "scipy.optimize.linprog with HiGHS as the heat plan calls it",
        ),
        Target(
            "holtwinters",
            "holtwinters",
            "parity.targets.holtwinters",
            "Holt-Winters fallback of the price predictions (priceabc._predict_ets)",
        ),
        Target(
            "pvlib",
            "pvlib",
            "parity.targets.pvlibmodel",
            "the pvlib functions the reference uses and its pvlib call sites",
        ),
        Target(
            "search_basics",
            "search/basics",
            "parity.targets.searchbasics",
            "settings, actions, appliances and checks of akkudoktoreos.optimization.search",
        ),
        Target(
            "search_dp",
            "search/dpkernel",
            "parity.targets.searchdp",
            "the compiled planners of akkudoktoreos.optimization.search.dpkernel",
        ),
        Target(
            "search_heat",
            "search/heatplan",
            "parity.targets.searchheat",
            "the heat plan of akkudoktoreos.optimization.search.heatplan",
        ),
        Target(
            "search_moves",
            "search/moves",
            "parity.targets.searchmoves",
            "the moves of akkudoktoreos.optimization.search.moves",
        ),
        Target(
            "search_warm",
            "search/warmstart",
            "parity.targets.searchwarm",
            "the start plans of akkudoktoreos.optimization.search.warmstart",
        ),
        Target(
            "search_search",
            "search/search",
            "parity.targets.searchsearch",
            "the search of akkudoktoreos.optimization.search.search",
        ),
        Target(
            "search_review",
            "search/review",
            "parity.targets.searchreview",
            "end-to-end searches of akkudoktoreos.optimization.search the reviews found",
        ),
        Target(
            "scipy",
            "scipy",
            "parity.targets.scipypieces",
            "scipy's expm, least_squares and RegularGridInterpolator as the reference uses them",
        ),
        Target(
            "core_gridinterpolator",
            "core/gridinterpolator",
            "parity.targets.coregrid",
            "akkudoktoreos.utils.gridinterpolator: the configured backend and the bundled table",
        ),
        Target(
            "core_logging",
            "core/logging",
            "parity.targets.corelogging",
            "akkudoktoreos.core.logging: read_file_log, loguru lines, track config, intercept",
        ),
        Target(
            "core_version",
            "core/version",
            "parity.targets.corever",
            "akkudoktoreos.core.version: file tree hash, version date and version string",
        ),
        Target(
            "thermalmodels",
            "thermalmodels",
            "parity.targets.thermalmodels",
            "pydantic's validation, errors, dumps and field descriptions of the thermal models",
        ),
        Target(
            "thermaldistribution",
            "thermaldistribution",
            "parity.targets.thermaldistribution",
            "akkudoktoreos.thermal.thermaldistribution: air and water heat distribution",
        ),
        Target(
            "thermallearning",
            "thermallearning",
            "parity.targets.thermallearning",
            "akkudoktoreos.thermal.thermallearning: room-state estimate and RC2 fit",
        ),
        Target(
            "thermaldistributionlearning",
            "thermaldistributionlearning",
            "parity.targets.thermaldistributionlearning",
            "akkudoktoreos.thermal.thermaldistributionlearning: emitter-state observation",
        ),
        Target(
            "thermaldiagnostics",
            "thermaldiagnostics",
            "parity.targets.thermaldiagnostics",
            "akkudoktoreos.thermal.thermaldiagnostics: planning components and the dew point",
        ),
        Target(
            "core_cache",
            "core/cache",
            "parity.targets.corecache",
            "akkudoktoreos.core.cache: the in-memory store and the file cache",
        ),
        Target(
            "core_coreabc",
            "core/coreabc",
            "parity.targets.corecoreabc",
            "akkudoktoreos.core.coreabc: singletons, accessors and mixins",
        ),
        Target(
            "thermalabsences",
            "thermalabsences",
            "parity.targets.thermalabsences",
            "akkudoktoreos.thermal.thermalabsences: the absence store and PresenceAbsence.resolve",
        ),
        Target(
            "thermalcomfort",
            "thermalcomfort",
            "parity.targets.thermalcomfort",
            "akkudoktoreos.thermal.thermalcomfort: comfort bands from presence and windows",
        ),
        Target(
            "thermaltracking",
            "thermaltracking",
            "parity.targets.thermaltracking",
            "akkudoktoreos.thermal.thermaltracking: the tracking pilot and its policy",
        ),
        Target(
            "thermalsettings",
            "thermalsettings",
            "parity.targets.thermalsettings",
            "akkudoktoreos.thermal.thermalsettings: assignments and the control check",
        ),
        Target(
            "datetimeutil",
            "datetimeutil",
            "parity.targets.datetimeutil",
            "akkudoktoreos.utils.datetimeutil and the pendulum, zoneinfo and tzfpy behaviour it uses",
        ),
        Target(
            "timewindow",
            "timewindow",
            "parity.targets.timewindow",
            "the time windows of akkudoktoreos.config.configabc and the Babel day names they read",
        ),
        Target(
            "timewindow_model",
            "timewindow_model",
            "parity.targets.timewindowmodel",
            "the time windows of akkudoktoreos.config.configabc as pydantic models",
        ),
        Target(
            "pandas_series",
            "pandas/series",
            "parity.targets.pandasseries",
            "pandas.Series as the reference uses it: reductions, selection, alignment, missing values",
        ),
        Target(
            "pandas_frame",
            "pandas/frame",
            "parity.targets.pandasframe",
            "pandas.DataFrame as the reference uses it: row reductions, checks, concat",
        ),
        Target(
            "pandas_groupby",
            "pandas/groupby",
            "parity.targets.pandasgroupby",
            "Series.groupby and Series.rolling as the reference uses them",
        ),
        Target(
            "appliance_masks",
            "appliance/masks",
            "parity.targets.appliancemasks",
            "akkudoktoreos.devices.appliancemasks",
        ),
        Target(
            "appliance_history",
            "appliance/history",
            "parity.targets.appliancehistory",
            "akkudoktoreos.devices.appliancehistory",
        ),
        Target(
            "appliance_scheduling",
            "appliance/scheduling",
            "parity.targets.appliancescheduling",
            "akkudoktoreos.devices.appliancescheduling",
        ),
        Target(
            "pandastime",
            "pandastime",
            "parity.targets.pandastime",
            "pandas Timestamp, Timedelta, NaT, to_offset and their arithmetic as EOS uses them",
        ),
        Target(
            "pandasindex",
            "pandasindex",
            "parity.targets.pandasindex",
            "pandas DatetimeIndex and TimedeltaIndex as EOS uses them",
        ),
        Target(
            "pandascoretz",
            "pandascoretz",
            "parity.targets.pandascoretz",
            "pandas Timestamps and DatetimeIndexes whose zone is pydantic_core.TzInfo",
        ),
        Target(
            "measurement_energy",
            "measurement/energy",
            "parity.targets.measurementenergy",
            "akkudoktoreos.measurement.energy: energy intervals and meter readings",
        ),
        Target(
            "elecprice_calibration",
            "elecprice/calibration",
            "parity.targets.elecpricecalibration",
            "akkudoktoreos.prediction.elecpricecalibration: calibration of the raw price quantiles",
        ),
        Target(
            "server_secrets",
            "server/secrets",
            "parity.targets.serversecrets",
            "akkudoktoreos.server.rest.secrets: secrets kept out of REST responses",
        ),
        Target(
            "pydantic_features",
            "pydantic/features",
            "parity.targets.pydanticfeatures",
            "pydantic's validation, errors and dumps, one small model per feature",
        ),
        Target(
            "coremodel_json",
            "coremodel/json",
            "parity.targets.coremodeljson",
            "json.dumps and json.loads of CPython as PydanticBaseModel uses them",
        ),
        Target(
            "coremodel_leaf",
            "coremodel/leaf",
            "parity.targets.coremodelleaf",
            "core/types.py, core/decorators.py, utils/stringutil.py and utils/utils.py",
        ),
        Target(
            "coremodel_base",
            "coremodel/base",
            "parity.targets.coremodelbase",
            "deep_merge, merge_models, PydanticBaseModel and the private attributes of core.pydantic",
        ),
        Target(
            "coremodel_nested",
            "coremodel/nested",
            "parity.targets.coremodelnested",
            "the nested-value mixin of akkudoktoreos.core.pydantic on small and real models",
        ),
        Target(
            "heatpump_functions",
            "heatpump/functions",
            "parity.targets.heatpumpfunctions",
            "the curve, electricity, dew-point and frost functions of devices.heatpump",
        ),
        Target(
            "heatpump_catalog",
            "heatpump/catalog",
            "parity.targets.heatpumpcatalog",
            "the preset catalog of devices.heatpump: package files and broken files",
        ),
        Target(
            "heatpump_inverse",
            "heatpump/inverse",
            "parity.targets.heatpumpinverse",
            "infer_thermal_power_from_electric of devices.heatpump",
        ),
        Target(
            "heatpump_maps",
            "heatpump/maps",
            "parity.targets.heatpumpmaps",
            "evaluate_heat_pump and get_heat_pump_operating_points of devices.heatpump",
        ),
        Target(
            "heatpump_models",
            "heatpump/models",
            "parity.targets.heatpumpmodels",
            "the models of akkudoktoreos.devices.heatpump: validation, validators, frozen, dumps",
        ),
        Target(
            "commonsettings",
            "commonsettings",
            "parity.targets.commonsettings",
            "settings models of core, optimization, utils, server and dash",
        ),
        Target(
            "database_core",
            "database/core",
            "parity.targets.databasecore",
            "pickle, DatabaseTimestamp and gzip compression of core/databaseabc.py",
        ),
        Target(
            "database_records",
            "database/records",
            "parity.targets.databaserecords",
            "the record mixin DatabaseRecordProtocolMixin of core/databaseabc.py",
        ),
        Target(
            "database_sqlite",
            "database/sqlite",
            "parity.targets.databasesqlite",
            "the backend SQLiteDatabase of core/database.py and its files",
        ),
        Target(
            "database_wrapper",
            "database/wrapper",
            "parity.targets.databasewrapper",
            "Database and DatabaseCommonSettings of core/database.py",
        ),
        Target(
            "pydantic_models",
            "pydantic/models",
            "parity.targets.pydanticmodels",
            "pydantic's validation, errors, dumps and field descriptions of date-free EOS models",
        ),
        Target(
            "profile_runtime",
            "profile/runtime",
            "parity.targets.profileruntime",
            "akkudoktoreos.devices.profile: curves, limit maps and the compiled profiles",
        ),
        Target(
            "profile_models",
            "profile/models",
            "parity.targets.profilemodels",
            "pydantic's validation, errors, dumps and field descriptions of the profile documents",
        ),
        Target(
            "profile_store",
            "profile/store",
            "parity.targets.profilestore",
            "akkudoktoreos.devices.profile.profilestore: kinds, names and the store on disk",
        ),
        Target(
            "devsettings_base",
            "devsettings/base",
            "parity.targets.devsettingsbase",
            "akkudoktoreos.devices.settings: devicebasesettings and gridsettings",
        ),
        Target(
            "devsettings_battery",
            "devsettings/battery",
            "parity.targets.devsettingsbattery",
            "akkudoktoreos.devices.settings: batterysettings, batteryresolution and "
            "batterymeasurement",
        ),
        Target(
            "devsettings_inverter",
            "devsettings/inverter",
            "parity.targets.devsettingsinverter",
            "akkudoktoreos.devices.settings: invertersettings, inverterresolution and "
            "invertermeasurement",
        ),
        Target(
            "devsettings_heatsource",
            "devsettings/heatsource",
            "parity.targets.devsettingsheatsource",
            "akkudoktoreos.devices.settings: heatsourcesettings, with the configuration models "
            "of devices/heatpump.py",
        ),
        Target(
            "devsettings_homeappliance",
            "devsettings/homeappliance",
            "parity.targets.devsettingshomeappliance",
            "akkudoktoreos.devices.settings: homeappliancesettings",
        ),
        Target(
            "devsettings_former",
            "devsettings/former",
            "parity.targets.devsettingsformer",
            "akkudoktoreos.devices.settings: formersettings",
        ),
        Target(
            "settings_sources",
            "settings/sources",
            "parity.targets.settingssources",
            "pydantic-settings' sources, their merge and validation, and CPython's json.loads",
        ),
        Target(
            "settings_eos",
            "settings/eos",
            "parity.targets.settingseos",
            "the settings logic of akkudoktoreos.config.config without models",
        ),
        Target(
            "pydantic_schema_features",
            "pydanticschema/features",
            "parity.targets.pydanticschemafeatures",
            "pydantic's and FastAPI's JSON Schema, one small model per feature",
        ),
        Target(
            "pydantic_schema_models",
            "pydanticschema/models",
            "parity.targets.pydanticschemamodels",
            "pydantic's and FastAPI's JSON Schema of date-free EOS models",
        ),
        Target(
            "pydantic_schema_edges",
            "pydanticschema/edges",
            "parity.targets.pydanticschemaedges",
            "pydantic's and FastAPI's JSON Schema at the edges of the first review",
        ),
        Target(
            "pydantic_schema_declarations",
            "pydanticschema/declarations",
            "parity.targets.pydanticschemadeclarations",
            "pydantic's JSON Schema of the declarations of eos-pydantic part 2",
        ),
        Target(
            "pydantic_schema_fieldinfo",
            "pydanticschema/fieldinfo",
            "parity.targets.pydanticschemafieldinfo",
            "pydantic's JSON Schema of a Field(...) inside Annotated, and of union members",
        ),
        Target(
            "pydantic_time",
            "pydantic/time",
            "parity.targets.pydantictime",
            "pydantic's validation, errors and dumps of the date, time, duration and zone fields",
        ),
        Target(
            "pydantic_time_models",
            "pydantic/time_models",
            "parity.targets.pydantictimemodels",
            "pydantic's validation, errors and dumps of five EOS models with date-time validators",
        ),
        Target(
            "emplan_leaf",
            "emplan/leaf",
            "parity.targets.emplanleaf",
            "the enums and leaf value models of akkudoktoreos.core.emplan",
        ),
        Target(
            "emplan_control",
            "emplan/control",
            "parity.targets.emplancontrol",
            "BaseInstruction and the five control types of akkudoktoreos.core.emplan",
        ),
        Target(
            "emplan_plan",
            "emplan/plan",
            "parity.targets.emplanplan",
            "EnergyManagementPlan and ResourceStatus of akkudoktoreos.core.emplan",
        ),
        Target(
            "providersettings",
            "providersettings",
            "parity.targets.providersettings",
            "the settings models of the forecast providers, measurements and adapters",
        ),
        Target(
            "adapterstages",
            "adapterstages",
            "parity.targets.adapterstages",
            "the Home Assistant, Node-RED and MQTT adapters at the stages of a run",
        ),
        Target(
            "mdns",
            "mdns",
            "parity.targets.mdns",
            "the announcement of the server via mDNS: addresses, packets, answers",
        ),
        Target(
            "requests_client",
            "requests/client",
            "parity.targets.requestsclient",
            "requests, urllib3 and urllib.request as the providers, adapters and ems.py use them",
        ),
        Target(
            "data_sequence",
            "data/sequence",
            "parity.targets.datasequence",
            "akkudoktoreos.core.dataabc: DataRecord and DataSequence scripts",
        ),
        Target(
            "data_import",
            "data/import",
            "parity.targets.dataimport",
            "akkudoktoreos.core.dataabc: DataImportMixin and the import models of core/pydantic",
        ),
        Target(
            "data_container",
            "data/container",
            "parity.targets.datacontainer",
            "akkudoktoreos.core.dataabc: providers and containers",
        ),
        Target(
            "data_measurement",
            "data/measurement",
            "parity.targets.measurementdata",
            "akkudoktoreos.measurement.measurement: samples, energy and balances",
        ),
        Target(
            "data_battery",
            "data/battery",
            "parity.targets.batterycapacity",
            "akkudoktoreos.measurement.batterycapacity: estimates and requests",
        ),
        Target(
            "config_eos",
            "config",
            "parity.targets.configeos",
            "akkudoktoreos.config: ConfigEOS and the migration of old configuration files",
        ),
        Target(
            "optimization_grid",
            "optimization/grid",
            "parity.targets.optimizationgrid",
            "the time grid and forecast series of optimization.request.grid and forecast",
        ),
        Target(
            "optimization_planner",
            "optimization/planner",
            "parity.targets.optimizationplanner",
            "run_planning of optimization.planner with every representation of solution.py",
        ),
        Target(
            "optimization_request",
            "optimization/request",
            "parity.targets.optimizationrequest",
            "the planning task and forecasts of optimization.request.request",
        ),
        Target(
            "optimization_devices",
            "optimization/devices",
            "parity.targets.optimizationdevices",
            "configured devices, measurements, thermal inputs and resource history",
        ),
        Target(
            "presencehistory",
            "presencehistory",
            "parity.targets.presencehistory",
            "akkudoktoreos.prediction.presence: the presence forecast and its provider",
        ),
        Target(
            "thermalplanninginput",
            "thermalplanninginput",
            "parity.targets.thermalplanninginput",
            "akkudoktoreos.thermal.planninginput: assemble the optimizer thermal device",
        ),
        Target(
            "pricefeed",
            "pricefeed",
            "parity.targets.pricefeed",
            "Electricity price providers and revisions",
        ),
        Target(
            "residualload",
            "residualload",
            "parity.targets.residualload",
            "Residual-load data, calendar, trained forecasts, calibration and provider",
        ),
        Target(
            "tarifffeed",
            "tarifffeed",
            "parity.targets.tarifffeed",
            "Feed-in tariffs and electricity fees with fixture-backed requests",
        ),
        Target(
            "weather",
            "weather",
            "parity.targets.weather",
            "weather provider requests, records and derived fields",
        ),
        Target("pvfeed", "pvfeed", "parity.targets.pvfeed", "remote PV forecast providers"),
        Target("loadfeed", "loadfeed", "parity.targets.loadfeed", "load forecast providers"),
        Target(
            "pvlocal", "pvlocal", "parity.targets.pvlocal", "PVLib and local Akkudoktor forecasts"
        ),
        Target(
            "pvadapt",
            "pvadapt",
            "parity.targets.pvadapt",
            "Adaptive PV correction and issued forecast archive",
        ),
        Target(
            "http_requests",
            "http/requests",
            "parity.targets.httprequests",
            "FastAPI's reading of query, path and body parameters with the EOS error handlers",
        ),
        Target(
            "http_responses",
            "http/responses",
            "parity.targets.httpresponses",
            "FastAPI's serialization, the response classes and the handlers of server/rest/error.py",
        ),
        Target(
            "http_retention",
            "http/retention",
            "parity.targets.retention",
            "server/retentionmanager.py: registration, intervals, ticks, jobs, shutdown, run loop",
        ),
        Target(
            "http_control",
            "http/control",
            "parity.targets.httpcontrol",
            "the control routes of the REST cases (parity/rest/harness.py, _add_control)",
        ),
        Target(
            "http_cli",
            "http/cli",
            "parity.targets.restcli",
            "server/rest/cli.py: argparse's parse_known_args, its errors, help and layout",
        ),
        Target(
            "http_healthcheck",
            "http/healthcheck",
            "parity.targets.healthcheck",
            "server/containerhealthcheck.py: the probe and the publication of the port",
        ),
        Target(
            "http_lifespan",
            "http/lifespan",
            "parity.targets.lifespan",
            "lifespan(app) of server/eos.py: the order of its steps and jobs",
        ),
        Target(
            "http_access",
            "http/access",
            "parity.targets.httpaccess",
            "uvicorn's access log as eos.py runs uvicorn (access_log=True)",
        ),
        Target(
            "fixed_forecasts",
            "prediction",
            "parity.targets.fixedforecasts",
            "Fixed fee, price and tariff schedules in a shared prediction pass",
        ),
        Target(
            "pricesequence",
            "pricesequence",
            "parity.targets.pricesequence",
            "price and tariff providers over several updates: market changes and source outages",
        ),
        Target(
            "forecastvalidity",
            "forecastvalidity",
            "parity.targets.forecastvalidity",
            "how long a stored forecast value is valid",
        ),
        Target(
            "config_readiness",
            "config/readiness",
            "parity.targets.configreadiness",
            "what the configuration still needs before EOS can predict and optimize",
        ),
        Target(
            "ems_diagnostics",
            "emsdiagnostics",
            "parity.targets.emsdiagnostics",
            "the local reports of failed energy management runs",
        ),
        Target(
            "server_location",
            "server/location",
            "parity.targets.serverlocation",
            "the check of the home coordinates from Home Assistant",
        ),
        Target(
            "prediction_overview",
            "predictionoverview",
            "parity.targets.predictionoverview",
            "the overview of forecasts, measurements and plans for the coming days",
        ),
        Target(
            "optimization_comfort",
            "optimization/comfort",
            "parity.targets.optimizationcomfort",
            "Presence-weighted inputs of optimization.request.thermal.ThermalResolver",
        ),
    )
}
