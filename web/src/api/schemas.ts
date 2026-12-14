/**
 * Schemas of the EOS REST answers.
 *
 * The schemas follow `openapi.json` at the repository root and the answers recorded from the
 * Python reference server (`parity/rest/golden/` on `integ/all`). They validate the wire shape
 * and convert nothing: timestamps stay ISO strings, energies stay Wh, powers W, prices money
 * per kWh or per Wh as the server sends them. Conversion belongs to `@/domain`.
 *
 * Effect Schema strips undeclared keys by default. Objects whose keys the pages need to keep
 * (configuration, solution, statistics, provider settings) are declared with {@link open},
 * which keeps every undeclared key with its raw value, at every level that is declared open.
 */
import { Schema } from "effect";

/** Keep undeclared keys of an object with their raw values. */
const Rest = Schema.Record(Schema.String, Schema.Unknown);

/**
 * Declare an object with known fields that keeps all other keys unchanged.
 *
 * @param fields - The declared fields.
 * @returns A struct schema with a string index signature of unknown values.
 */
export function open<const Fields extends Schema.Struct.Fields>(fields: Fields) {
  return Schema.StructWithRest(Schema.Struct(fields), [Rest]);
}

/** An optional key whose value may also be `null`. */
function maybe<S extends Schema.Top>(schema: S) {
  return Schema.optionalKey(Schema.NullOr(schema));
}

/** An ISO 8601 date-time string as the server writes it, kept as a string. */
export const DateTimeString = Schema.String.check(
  Schema.makeFilter((value: string) =>
    /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}/.test(value) && !Number.isNaN(Date.parse(value))
      ? true
      : `Expected an ISO 8601 date-time, got ${JSON.stringify(value)}`,
  ),
);

/** A scalar value of a series or data-frame cell (numbers, datetime strings, null for NaN). */
export const Scalar = Schema.Union([Schema.Number, Schema.String, Schema.Boolean, Schema.Null]);
export type Scalar = typeof Scalar.Type;

const Strings = Schema.Array(Schema.String);

// ---------------------------------------------------------------------------------------------
// Health

/** `GET /v1/health`. */
export const Health = open({
  status: Schema.String,
  pid: Schema.optionalKey(Schema.Number),
  started_at: maybe(DateTimeString),
  version: maybe(Schema.String),
  "energy-management": Schema.optionalKey(
    open({
      start_datetime: maybe(DateTimeString),
      last_run_datetime: maybe(DateTimeString),
    }),
  ),
});
export type Health = typeof Health.Type;

// ---------------------------------------------------------------------------------------------
// Local learning models (native server)

export const ModelId = Schema.Literals(["adaptive-pv", "residual-load", "presence", "thermal"]);
export const ModelAction = Schema.Literals(["retrain", "reset"]);
export type ModelAction = typeof ModelAction.Type;
const measurement = {
  code: Schema.String,
  label: Schema.String,
  value: Schema.Finite,
  unit: Schema.String,
};
const lookbackDays = Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 365 }));
const maeWatts = Schema.Finite.check(Schema.isGreaterThanOrEqualTo(0));
const pvAccuracy = Schema.Struct({
  horizon_minutes: Schema.Int.check(Schema.isGreaterThan(0)),
  n: Schema.Int.check(Schema.isGreaterThan(0)),
  days: Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 730 })),
  adaptive_mae_w: maeWatts,
  raw_mae_w: maybe(maeWatts),
  target_from_ms: Schema.Int,
  target_until_ms: Schema.Int,
});

/** Snapshot of one model. Only advertised actions are available for this model. */
export const Model = Schema.Struct({
  id: ModelId,
  state: Schema.Literals(["disabled", "unavailable", "learning", "training", "ready", "error"]),
  reason: Schema.NullOr(Schema.String),
  fallback: Schema.NullOr(Schema.String),
  last_trained_at: Schema.NullOr(DateTimeString),
  progress: Schema.NullOr(
    Schema.Struct({
      completed: Schema.Finite.check(Schema.isGreaterThanOrEqualTo(0)),
      total: Schema.Finite.check(Schema.isGreaterThanOrEqualTo(0)),
      unit: Schema.String,
    }),
  ),
  coverage: Schema.Array(Schema.Struct(measurement)),
  metrics: Schema.Array(
    Schema.Struct({
      ...measurement,
      scope: Schema.String,
      horizon_minutes: Schema.NullOr(Schema.Int),
      pairs: Schema.NullOr(Schema.Int),
      baseline: Schema.NullOr(Schema.Finite),
    }),
  ),
  accuracy_history: Schema.optionalKey(Schema.Array(pvAccuracy)),
  actions: Schema.Array(ModelAction),
  zones: Schema.optionalKey(Strings),
  diagnostics: Schema.optionalKey(
    Schema.Struct({
      missing_areas: Strings,
      insufficient_areas: Strings,
      stale_areas: Strings,
    }),
  ),
});
export type Model = typeof Model.Type;

/** GET /v1/models and the refreshed snapshot after a model action. */
export const Models = Schema.Struct({
  models: Schema.Array(Model),
  weather: Schema.Struct({
    state: Schema.Literals([
      "disabled",
      "import",
      "waiting",
      "ready",
      "fallback",
      "stale",
      "error",
    ]),
    provider: Schema.NullOr(Schema.String),
    active_provider: Schema.NullOr(Schema.String),
    last_success_at: Schema.NullOr(DateTimeString),
    coverage_end: Schema.NullOr(DateTimeString),
    remaining_hours: Schema.NullOr(Schema.Finite),
    reason: Schema.NullOr(Schema.String),
  }),
  price_forecast: Schema.Struct({
    uses_price_history: Schema.Boolean,
    provider: Schema.NullOr(Schema.String),
    lookback_days: lookbackDays,
    benchmark_source: Schema.String,
    last_fit: Schema.NullOr(
      Schema.Struct({
        samples: Schema.Int,
        interval_seconds: Schema.Int,
        forecast_slots: Schema.Int,
      }),
    ),
    keep_history: Schema.Boolean,
    benchmark: Schema.Array(
      Schema.Struct({
        days: lookbackDays,
        mae_eur_mwh: Schema.Finite.check(Schema.isGreaterThanOrEqualTo(0)),
      }),
    ),
  }),
});
export type Models = typeof Models.Type;

// ---------------------------------------------------------------------------------------------
// Configuration

/** Battery or electric vehicle (`BatteriesCommonSettings-Output`). */
export const BatterySettings = open({
  device_id: Schema.optionalKey(Schema.String),
  battery_profile: maybe(Schema.String),
  min_soc_percentage: maybe(Schema.Number),
  max_soc_percentage: maybe(Schema.Number),
  min_soc_deadline_datetime: maybe(Schema.String),
  charge_start_datetime: maybe(Schema.String),
  full_charge_soc_percentage: maybe(Schema.Number),
  levelized_cost_of_storage_amt_kwh: maybe(Schema.Number),
  effective_nominal_capacity_wh: maybe(Schema.Number),
  effective_max_charge_power_w: maybe(Schema.Number),
  effective_max_discharge_power_w: maybe(Schema.Number),
  effective_min_soc_percentage: maybe(Schema.Number),
  effective_max_soc_percentage: maybe(Schema.Number),
  measurement_key_soc_factor: maybe(Schema.String),
  measurement_key_charge_power_w: maybe(Schema.String),
  measurement_key_discharge_power_w: maybe(Schema.String),
  measurement_keys: maybe(Strings),
});
export type BatterySettings = typeof BatterySettings.Type;

/** Inverter (`InverterCommonSettings-Output`). */
export const InverterSettings = open({
  device_id: Schema.optionalKey(Schema.String),
  inverter_profile: maybe(Schema.String),
  battery_id: maybe(Schema.String),
  effective_nominal_power_w: maybe(Schema.Number),
  effective_max_power_w: maybe(Schema.Number),
  measurement_keys: maybe(Strings),
});
export type InverterSettings = typeof InverterSettings.Type;

/** Shiftable home appliance (`HomeApplianceCommonSettings-Output`). */
export const HomeApplianceSettings = open({
  device_id: Schema.optionalKey(Schema.String),
  consumption_wh: maybe(Schema.Number),
  duration_h: maybe(Schema.Number),
  num_cycles: maybe(Schema.Number),
  schedule_mode: maybe(Schema.String),
  time_windows: Schema.optionalKey(Schema.Unknown),
  cycle_time_windows: Schema.optionalKey(Schema.Unknown),
  earliest_start_datetime: maybe(Schema.String),
  deadline_datetime: maybe(Schema.String),
  deadline_policy: maybe(Schema.String),
  measurement_keys: maybe(Strings),
});
export type HomeApplianceSettings = typeof HomeApplianceSettings.Type;

/** Heat source such as a heat pump (`HeatSourceSettings`). */
export const HeatSourceSettings = open({
  device_id: Schema.optionalKey(Schema.String),
  kind: maybe(Schema.String),
  enabled: maybe(Schema.Boolean),
  max_electric_power_w: maybe(Schema.Number),
  min_electric_power_w: maybe(Schema.Number),
  electric_power_measurement_key: maybe(Schema.String),
  zone_ids: maybe(Strings),
});
export type HeatSourceSettings = typeof HeatSourceSettings.Type;

/** Thermal zone (`ThermalZoneSettings`). */
export const ThermalZoneSettings = open({
  zone_id: Schema.optionalKey(Schema.String),
  enabled: maybe(Schema.Boolean),
  room_temperature_measurement_key: maybe(Schema.String),
});
export type ThermalZoneSettings = typeof ThermalZoneSettings.Type;

/**
 * Devices of one kind. The reference server answers a map keyed by device id, or `null` when
 * none is configured; a list is accepted too, as the configuration input allows it.
 */
function devicesOf<S extends Schema.Top>(item: S) {
  return maybe(Schema.Union([Schema.Record(Schema.String, item), Schema.Array(item)]));
}

/** PV plane of `pvforecast.planes`. */
export const PvPlaneSettings = open({
  name: maybe(Schema.String),
  peakpower: maybe(Schema.Number),
  surface_azimuth: maybe(Schema.Number),
  surface_tilt: maybe(Schema.Number),
  measurement_key: maybe(Schema.String),
});
export type PvPlaneSettings = typeof PvPlaneSettings.Type;

/** A provider section: the selected provider and the ids available. */
const ProviderSection = {
  provider: maybe(Schema.String),
  providers: maybe(Strings),
};

/**
 * `GET /v1/config` (`ConfigEOS`), secrets masked by the server. Every section and every
 * level declared here keeps its undeclared keys, so a settings editor sees the whole answer.
 */
export const Config = open({
  general: Schema.optionalKey(
    open({
      version: maybe(Schema.String),
      latitude: maybe(Schema.Number),
      longitude: maybe(Schema.Number),
      timezone: maybe(Schema.String),
      timezone_override: maybe(Schema.String),
      config_save_mode: maybe(Schema.String),
      config_file_path: maybe(Schema.String),
    }),
  ),
  ems: Schema.optionalKey(
    open({
      mode: maybe(Schema.String),
      interval: maybe(Schema.Number),
      startup_delay: maybe(Schema.Number),
    }),
  ),
  devices: Schema.optionalKey(
    open({
      batteries: devicesOf(BatterySettings),
      electric_vehicles: devicesOf(BatterySettings),
      inverters: devicesOf(InverterSettings),
      home_appliances: devicesOf(HomeApplianceSettings),
      heat_sources: devicesOf(HeatSourceSettings),
      grid_connection: maybe(
        open({
          import_limit_w: maybe(Schema.Number),
          export_limit_w: maybe(Schema.Number),
        }),
      ),
      measurement_keys: maybe(Strings),
    }),
  ),
  thermal: Schema.optionalKey(
    open({
      mode: maybe(Schema.String),
      zones: maybe(Schema.Record(Schema.String, ThermalZoneSettings)),
    }),
  ),
  measurement: Schema.optionalKey(
    open({
      keys: maybe(Strings),
      load_emr_keys: maybe(Strings),
      grid_import_emr_keys: maybe(Strings),
      grid_export_emr_keys: maybe(Strings),
      pv_production_emr_keys: maybe(Strings),
    }),
  ),
  optimization: Schema.optionalKey(
    open({
      interval_sec: maybe(Schema.Number),
      horizon_hours: maybe(Schema.Number),
      horizon: maybe(Schema.Number),
      keys: maybe(Strings),
    }),
  ),
  prediction: Schema.optionalKey(
    open({
      hours: maybe(Schema.Number),
      historic_hours: maybe(Schema.Number),
      price_lookback_days: Schema.optionalKey(lookbackDays),
      keep_price_history: Schema.optionalKey(Schema.Boolean),
      weather_fallback_providers: Schema.optionalKey(
        Schema.Array(Schema.Literals(["OpenMeteo", "BrightSky", "ClearOutside"])).check(
          Schema.isUnique(),
        ),
      ),
      weather_max_age_hours: Schema.optionalKey(
        Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 24 })),
      ),
    }),
  ),
  elecprice: Schema.optionalKey(open(ProviderSection)),
  feedintariff: Schema.optionalKey(open(ProviderSection)),
  elecfee: Schema.optionalKey(open(ProviderSection)),
  load: Schema.optionalKey(open(ProviderSection)),
  weather: Schema.optionalKey(open(ProviderSection)),
  pvforecast: Schema.optionalKey(
    open({
      ...ProviderSection,
      planes: maybe(Schema.Array(PvPlaneSettings)),
      max_planes: maybe(Schema.Number),
    }),
  ),
  cache: Schema.optionalKey(Rest),
  database: Schema.optionalKey(Rest),
  logging: Schema.optionalKey(Rest),
  presence: Schema.optionalKey(Rest),
  server: Schema.optionalKey(Rest),
  utils: Schema.optionalKey(Rest),
  adapter: Schema.optionalKey(Rest),
  eosdash: Schema.optionalKey(
    open({ plan: maybe(open({ price_minor_unit: maybe(Schema.Boolean) })) }),
  ),
});
export type Config = typeof Config.Type;

/** `GET /v1/config/backup`: backups keyed by backup id. */
export const ConfigBackups = Schema.Record(
  Schema.String,
  open({
    invalid: Schema.optionalKey(Schema.Boolean),
    date_time: maybe(DateTimeString),
    version: maybe(Schema.String),
  }),
);
export type ConfigBackups = typeof ConfigBackups.Type;

// ---------------------------------------------------------------------------------------------
// Energy management plan

const InstructionBase = {
  id: maybe(Schema.String),
  execution_time: DateTimeString,
  abnormal_condition: Schema.optionalKey(Schema.Boolean),
  resource_id: Schema.String,
};

/** Fill-rate based control, used for batteries and vehicles. */
export const FRBCInstruction = open({
  ...InstructionBase,
  type: Schema.Literal("FRBCInstruction"),
  actuator_id: Schema.String,
  operation_mode_id: Schema.String,
  operation_mode_factor: Schema.Number,
  peak_shaving_threshold_w: maybe(Schema.Number),
});

/** Demand driven control. */
export const DDBCInstruction = open({
  ...InstructionBase,
  type: Schema.Literal("DDBCInstruction"),
  actuator_id: Schema.String,
  operation_mode_id: Schema.String,
  operation_mode_factor: Schema.Number,
});

/** Operation mode control, used for appliances and heat sources. */
export const OMBCInstruction = open({
  ...InstructionBase,
  type: Schema.Literal("OMBCInstruction"),
  operation_mode_id: Schema.String,
  operation_mode_factor: Schema.Number,
});

const PpbcFields = {
  ...InstructionBase,
  power_profile_id: Schema.String,
  sequence_container_id: Schema.String,
  power_sequence_id: Schema.String,
};

/** Power profile control: schedule a sequence. */
export const PPBCScheduleInstruction = open({
  ...PpbcFields,
  type: Schema.Literal("PPBCScheduleInstruction"),
});

/** Power profile control: interrupt a sequence. */
export const PPBCStartInterruptionInstruction = open({
  ...PpbcFields,
  type: Schema.Literal("PPBCStartInterruptionInstruction"),
});

/** Power profile control: resume an interrupted sequence. */
export const PPBCEndInterruptionInstruction = open({
  ...PpbcFields,
  type: Schema.Literal("PPBCEndInterruptionInstruction"),
});

/** Power envelope control. The envelopes are kept as sent. */
export const PEBCInstruction = open({
  ...InstructionBase,
  type: Schema.Literal("PEBCInstruction"),
  power_constraints_id: Schema.String,
  power_envelopes: Schema.Array(Rest),
});

const KNOWN_INSTRUCTION_TYPES: ReadonlySet<string> = new Set([
  "FRBCInstruction",
  "DDBCInstruction",
  "OMBCInstruction",
  "PPBCScheduleInstruction",
  "PPBCStartInterruptionInstruction",
  "PPBCEndInterruptionInstruction",
  "PEBCInstruction",
]);

/**
 * An instruction of a type this client does not know yet. A known type that is malformed is
 * not accepted here, so that it fails instead of passing silently.
 */
export const OtherInstruction = open({
  ...InstructionBase,
  type: Schema.String.check(
    Schema.makeFilter((value: string) =>
      KNOWN_INSTRUCTION_TYPES.has(value) ? `Malformed ${value}` : true,
    ),
  ),
});

/** Any control instruction of a plan. */
export const Instruction = Schema.Union([
  FRBCInstruction,
  DDBCInstruction,
  OMBCInstruction,
  PPBCScheduleInstruction,
  PPBCStartInterruptionInstruction,
  PPBCEndInterruptionInstruction,
  PEBCInstruction,
  OtherInstruction,
]);
export type Instruction = typeof Instruction.Type;

/** `GET /v1/energy-management/plan` and the answer of `POST /v1/energy-management/run`. */
export const Plan = open({
  id: Schema.String,
  generated_at: DateTimeString,
  valid_from: maybe(DateTimeString),
  valid_until: maybe(DateTimeString),
  instructions: Schema.Array(Instruction),
  comment: maybe(Schema.String),
});
export type Plan = typeof Plan.Type;

const slotCount = Schema.NullOr(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)));

/** GET /v1/energy-management/workload estimates work for the current settings. */
export const Workload = Schema.Struct({
  control_slots: slotCount,
  tail_slots: slotCount,
  forecast_slots: slotCount,
  cycle_slots: slotCount,
  warnings: Strings,
  errors: Strings,
});
export type Workload = typeof Workload.Type;

// ---------------------------------------------------------------------------------------------
// Optimization solution

/** A row of a data frame: column name to cell value. */
export const DataFrameRow = Schema.Record(Schema.String, Scalar);
export type DataFrameRow = typeof DataFrameRow.Type;

/** `PydanticDateTimeDataFrame`: rows keyed by their ISO timestamp. */
export const DataFrame = open({
  data: Schema.Record(Schema.String, DataFrameRow),
  dtypes: Schema.optionalKey(Schema.Record(Schema.String, Schema.String)),
  tz: maybe(Schema.String),
  datetime_columns: Schema.optionalKey(Strings),
});
export type DataFrame = typeof DataFrame.Type;

/**
 * `GET /v1/energy-management/optimization/solution`. See `solution_frames` in
 * `optimization/solution.py` for the split grid columns and one-hot operation modes.
 */
export const Solution = open({
  id: Schema.String,
  generated_at: DateTimeString,
  comment: maybe(Schema.String),
  valid_from: maybe(DateTimeString),
  valid_until: maybe(DateTimeString),
  total_losses_energy_wh: Schema.Number,
  total_revenues_amt: Schema.Number,
  total_costs_amt: Schema.Number,
  fitness_score: Schema.Array(Schema.Number),
  prediction: DataFrame,
  solution: DataFrame,
});
export type Solution = typeof Solution.Type;

/** A note that part of the planning was left out or degraded (`PlanningWarning`). */
export const PlanningWarning = open({
  code: Schema.String,
  message: Schema.String,
  devices: Schema.optionalKey(Strings),
});
export type PlanningWarning = typeof PlanningWarning.Type;

/**
 * `GET /v1/energy-management/optimization/solution/OHMRAKEL42` (`Ohmrakel42Solution`): the
 * detail of the default optimizer, the only answer that carries the planning warnings.
 */
export const Ohmrakel42Solution = open({
  algorithm: Schema.optionalKey(Schema.String),
  id: Schema.String,
  generated_at: DateTimeString,
  start_datetime: DateTimeString,
  observation_datetime: DateTimeString,
  interval_seconds: Schema.Number,
  first_slot_fraction: Schema.Number,
  battery_ids: Schema.optionalKey(Strings),
  vehicle_ids: Schema.optionalKey(Strings),
  appliance_ids: Schema.optionalKey(Strings),
  thermal_ids: Schema.optionalKey(Strings),
  energy_management_plan_id: maybe(Schema.String),
  optimization_solution_id: maybe(Schema.String),
  storage_limits: Schema.optionalKey(
    Schema.Record(
      Schema.String,
      open({
        capacity_wh: maybe(Schema.Number),
        initial_soc_percentage: maybe(Schema.Number),
        min_soc_percentage: maybe(Schema.Number),
        max_charge_power_w: maybe(Schema.Number),
        max_discharge_power_w: maybe(Schema.Number),
      }),
    ),
  ),
  controls: Schema.optionalKey(Schema.Record(Schema.String, Schema.Array(Schema.Number))),
  objective: Schema.optionalKey(Schema.Record(Schema.String, Schema.Number)),
  statistics: Schema.optionalKey(Rest),
  warm_started: Schema.optionalKey(Schema.Boolean),
  warnings: Schema.optionalKey(Schema.Array(PlanningWarning)),
});
export type Ohmrakel42Solution = typeof Ohmrakel42Solution.Type;

// ---------------------------------------------------------------------------------------------
// Thermal plan

/** One slot of a thermal plan. */
export const TemperatureInterval = open({
  start_datetime: DateTimeString,
  end_datetime: DateTimeString,
  min_temperature_c: Schema.Number,
  target_temperature_c: Schema.Number,
  max_temperature_c: Schema.Number,
  heating_allowed: Schema.optionalKey(Schema.Boolean),
});
export type TemperatureInterval = typeof TemperatureInterval.Type;

/** The room temperature plan of one zone (`ThermalPlan`). */
export const ThermalPlan = open({
  zone_id: Schema.String,
  plan_id: Schema.String,
  source: Schema.String,
  revision: Schema.Number,
  basis_control_revision: Schema.Number,
  issued_at: DateTimeString,
  valid_until: DateTimeString,
  intervals: Schema.Array(TemperatureInterval),
  defrost_flags: Schema.optionalKey(Strings),
});
export type ThermalPlan = typeof ThermalPlan.Type;

/** `GET /v1/energy-management/thermal-plan`: one plan per zone. */
export const Thermal = Schema.Array(ThermalPlan);
export type Thermal = typeof Thermal.Type;

// ---------------------------------------------------------------------------------------------
// Resource status

/** A measured value with its commodity quantity, such as `ELECTRIC.POWER.L1` in W. */
export const PowerValue = open({
  commodity_quantity: Schema.String,
  value: Schema.Number,
});
export type PowerValue = typeof PowerValue.Type;

/** Power measured at a resource. */
export const PowerMeasurement = open({
  type: Schema.Literal("PowerMeasurement"),
  measurement_timestamp: DateTimeString,
  values: Schema.Array(PowerValue),
});

/** Energy counter of a resource. */
export const EnergyMeasurement = open({
  type: Schema.Literal("EnergyMeasurement"),
  measurement_timestamp: DateTimeString,
  last_reset: maybe(DateTimeString),
  values: Schema.Array(PowerValue),
});

const ActuatorFields = {
  active_operation_mode_id: Schema.String,
  operation_mode_factor: Schema.Number,
  previous_operation_mode_id: maybe(Schema.String),
  transition_timestamp: maybe(DateTimeString),
};

/** Active operation mode of an OMBC resource. */
export const OMBCStatus = open({ type: Schema.Literal("OMBCStatus"), ...ActuatorFields });
/** Active operation mode of an FRBC actuator. */
export const FRBCActuatorStatus = open({
  type: Schema.Literal("FRBCActuatorStatus"),
  ...ActuatorFields,
});
/** Active operation mode of a DDBC actuator. */
export const DDBCActuatorStatus = open({
  type: Schema.Literal("DDBCActuatorStatus"),
  ...ActuatorFields,
});
/** Fill level of a storage, such as the state of charge factor. */
export const FRBCStorageStatus = open({
  type: Schema.Literal("FRBCStorageStatus"),
  present_fill_level: Schema.Number,
});
/** Import and export energy counters. */
export const FRBCEnergyStatus = open({
  type: Schema.Literal("FRBCEnergyStatus"),
  import_total: maybe(EnergyMeasurement),
  export_total: maybe(EnergyMeasurement),
});
/** Timer of an FRBC actuator. */
export const FRBCTimerStatus = open({
  type: Schema.Literal("FRBCTimerStatus"),
  actuator_id: Schema.String,
  timer_id: Schema.String,
  finished_at: DateTimeString,
});
/** Status of the sequences of a power profile. */
export const PPBCPowerProfileStatus = open({
  type: Schema.Literal("PPBCPowerProfileStatus"),
  sequence_container_status: Schema.Array(Rest),
});

/** `GET /v1/resource/status`: the last status reported for a resource. */
export const Status = Schema.Union([
  PowerMeasurement,
  EnergyMeasurement,
  OMBCStatus,
  FRBCActuatorStatus,
  DDBCActuatorStatus,
  FRBCStorageStatus,
  FRBCEnergyStatus,
  FRBCTimerStatus,
  PPBCPowerProfileStatus,
]);
export type Status = typeof Status.Type;

// ---------------------------------------------------------------------------------------------
// Measurements and predictions

/** `PydanticDateTimeSeries`: values keyed by ISO timestamp. */
export const Series = open({
  data: Schema.Record(Schema.String, Scalar),
  dtype: Schema.optionalKey(Schema.String),
  tz: maybe(Schema.String),
});
export type Series = typeof Series.Type;

/** `GET /v1/measurement/keys`, `GET /v1/prediction/keys`, `GET /v1/prediction/providers`. */
export const Keys = Strings;
export type Keys = typeof Keys.Type;

// ---------------------------------------------------------------------------------------------
// Logging and administration

/** One entry of `GET /v1/logging/log`. */
export const LogEntry = open({
  time: Schema.String,
  level: Schema.Union([open({ name: Schema.String }), Schema.String]),
  message: Schema.String,
});
export type LogEntry = typeof LogEntry.Type;

/** `GET /v1/logging/log`. */
export const Logs = Schema.Array(LogEntry);
export type Logs = typeof Logs.Type;

/** Answers of the cache and database endpoints: free-form objects, kept as sent. */
export const AdminReport = Rest;
export type AdminReport = typeof AdminReport.Type;

/** `POST /v1/admin/server/restart`. */
export const RestartReport = open({
  message: Schema.String,
  pid: Schema.optionalKey(Schema.Number),
});
export type RestartReport = typeof RestartReport.Type;

// ---------------------------------------------------------------------------------------------
// Absences

/** A reported absence of the household. */
export const Absence = open({
  id: Schema.String,
  start: DateTimeString,
  end: maybe(DateTimeString),
  zone_ids: Schema.optionalKey(Strings),
  label: maybe(Schema.String),
});
export type Absence = typeof Absence.Type;

/** `GET /v1/thermal/absences`. */
export const Absences = open({
  now: maybe(DateTimeString),
  timezone: maybe(Schema.String),
  active: maybe(Absence),
  next: maybe(Absence),
  absences: Schema.Array(Absence),
});
export type Absences = typeof Absences.Type;

/** `POST /v1/thermal/absences/back`. */
export const AbsencesEnded = open({ ended: Schema.Array(Absence) });
export type AbsencesEnded = typeof AbsencesEnded.Type;
