/**
 * The sample home of the component gallery.
 *
 * The gallery shows the real components, so they need the answers of a server. {@link install}
 * replaces the network, the clock and the run receipt of this page: nothing in the gallery can
 * read or change the household.
 */
import type {
  Config,
  ConfigBackups,
  Health,
  Model,
  Models,
  FailureReports,
  HomeAssistantEntity,
  HomeAssistantHome,
  HomeLocation,
  Ohmrakel42Solution,
  Overview,
  Plan,
  Readiness,
  Series,
  Solution,
  Status,
  Thermal,
  Workload,
} from "@/api";
import type { Absences, Logs } from "@/api/schemas";
import type { Identification, Runtime } from "@/api/runtime";
import configured from "@/domain/fixtures/configured/config.json";

const SLOT = 900_000;
const HOURS = SLOT / 3_600_000;
const COUNT = 144;
const CAPACITY = { bat1: 10_000, ev1: 58_000 };
/** Midnight of the sample day in Berlin. */
const START = Date.parse("2026-09-16T00:00:00+02:00");
/** The moment the gallery shows. */
export const NOW = START + (12 * 60 + 20) * 60_000;
const END = START + COUNT * SLOT;
const iso = (at: number) => new Date(at).toISOString();
const bell = (hour: number, center: number, width: number) =>
  Math.exp(-(((hour - center) / width) ** 2));

type Mode = [mode: string, power: number];
function batteryMode(hour: number, surplus: number): Mode {
  if (hour < 2) return ["IDLE", 0];
  if (hour < 4) return ["FORCED_CHARGE", 2];
  if (hour >= 9 && hour < 15) return ["NON_EXPORT", Math.min(3, Math.max(0, surplus))];
  if (hour >= 15 && hour < 17) return ["GRID_SUPPORT_EXPORT", -2];
  return ["SELF_CONSUMPTION", Math.max(-2, Math.min(0, surplus))];
}

/** One slot of the sample day: forecasts, what each device does and the grid balance [kW]. */
function simulate() {
  let battery = 0.35;
  let vehicle = 0.42;
  return Array.from({ length: COUNT }, (_, index) => {
    const at = START + index * SLOT;
    const hour = (index * HOURS) % 24;
    const solar = 7.4 * Math.max(0, Math.sin((Math.PI * (hour - 6.5)) / 13)) ** 1.4;
    const load = 0.34 + 0.5 * bell(hour, 7.5, 1.2) + 1.1 * bell(hour, 19, 1.8);
    const dishwasher = hour >= 13 && hour < 15 ? 0.75 : 0;
    const charging = hour >= 11 && hour < 14 && vehicle < 0.8;
    const ev1 = charging ? 3.6 : 0;
    const heating = (hour >= 4 && hour < 7) || (hour >= 12 && hour < 13) || hour >= 18;
    const heatpump = heating && hour < 22 ? 1.1 : 0;
    const used = load + dishwasher + ev1 + heatpump;
    let [mode, bat1] = batteryMode(hour, solar - used);
    const room = ((bat1 > 0 ? 1 : 0.1) - battery) * (CAPACITY.bat1 / 1000);
    bat1 = bat1 > 0 ? Math.min(bat1, room / HOURS) : Math.max(bat1, room / HOURS);
    const slot = {
      at,
      solar,
      load,
      grid: used + bat1 - solar,
      price: 0.31 + 0.07 * bell(hour, 19, 2.5) - 0.09 * bell(hour, 13, 3),
      dishwasher,
      heatpump,
      bat1: { mode, soc: battery },
      ev1: { mode: charging ? "GRID_SUPPORT_IMPORT" : "IDLE", soc: vehicle, power: ev1 },
    };
    battery += (bat1 * HOURS * 1000) / CAPACITY.bat1;
    vehicle += (ev1 * HOURS * 1000) / CAPACITY.ev1;
    return slot;
  });
}
const slots = simulate();
const wh = (kw: number) => kw * HOURS * 1000;
const active = (id: string, mode: string) => ({
  [`${id}_${mode.toLowerCase()}_op_mode`]: 1,
  [`${id}_${mode.toLowerCase()}_op_factor`]: 1,
});

const run = { plan: "plan-gallery", solution: "optimization-gallery" };
const solution: Solution = {
  id: run.solution,
  generated_at: iso(NOW - 600_000),
  valid_from: iso(START),
  valid_until: iso(END),
  total_losses_energy_wh: 1840,
  total_revenues_amt: 1.62,
  total_costs_amt: 4.87,
  fitness_score: [3.25],
  solution: {
    data: Object.fromEntries(
      slots.map((slot) => [
        iso(slot.at),
        {
          load_energy_wh: wh(slot.load + slot.dishwasher + slot.ev1.power + slot.heatpump),
          grid_consumption_energy_wh: wh(Math.max(0, slot.grid)),
          grid_feedin_energy_wh: wh(Math.max(0, -slot.grid)),
          costs_amt: Math.max(0, slot.grid) * HOURS * slot.price,
          revenue_amt: Math.max(0, -slot.grid) * HOURS * 0.0786,
          bat1_soc_factor: slot.bat1.soc,
          bat1_pv_charge_limit_w: 2000,
          ...active("bat1", slot.bat1.mode),
          ev1_soc_factor: slot.ev1.soc,
          ev1_energy_wh: wh(slot.ev1.power),
          ...active("ev1", slot.ev1.mode),
          dishwasher_energy_wh: wh(slot.dishwasher),
          ...active("dishwasher", slot.dishwasher ? "RUN" : "OFF"),
        },
      ]),
    ),
  },
  prediction: {
    data: Object.fromEntries(
      slots.map((slot) => [
        iso(slot.at),
        {
          pvforecast_ac_energy_wh: wh(slot.solar),
          loadforecast_energy_wh: wh(slot.load),
          elec_price_amt_kwh: slot.price,
          feed_in_tariff_amt_kwh: 0.0786,
          heatpump_planned_electric_w: slot.heatpump * 1000,
          heatpump_planned_heat_w: slot.heatpump * 3400,
          heatpump_room_temperature_c: 20.5,
        },
      ]),
    ),
  },
};

const plan: Plan = {
  id: run.plan,
  generated_at: solution.generated_at,
  valid_from: iso(START),
  valid_until: iso(END),
  instructions: [],
};

const report: Ohmrakel42Solution = {
  id: "ohmrakel42-gallery",
  generated_at: solution.generated_at,
  start_datetime: iso(START),
  observation_datetime: iso(START),
  interval_seconds: SLOT / 1000,
  first_slot_fraction: 1,
  energy_management_plan_id: run.plan,
  optimization_solution_id: run.solution,
  warnings: [
    {
      code: "battery_soc_missing",
      message: "No usable fresh state of charge for bat1. It is planned as 35 %.",
      devices: ["bat1"],
    },
    {
      code: "vehicle_target_unreachable",
      message: "ev1 reaches 78 % instead of 80 % by 07:00.",
      devices: ["ev1"],
    },
    {
      code: "presence_missing",
      message: "No presence readings for living. The zone is planned as occupied.",
      devices: ["living"],
    },
  ],
};

const thermal: Thermal = ["living", "bedroom"].map((zone, room) => ({
  zone_id: zone,
  plan_id: "heatpump@" + zone,
  source: "heatpump",
  revision: 1,
  basis_control_revision: 1,
  issued_at: solution.generated_at,
  valid_until: iso(END),
  // The living room has more bands than the table shows at once.
  intervals: Array.from({ length: room ? 4 : 12 }, (_, index) => {
    const length = (room ? 6 : 3) * 3_600_000;
    const target = index % 4 === 3 ? 18 : 20.5 + (index % 2);
    return {
      start_datetime: iso(START + index * length),
      end_datetime: iso(START + (index + 1) * length),
      min_temperature_c: target - 1,
      target_temperature_c: target,
      max_temperature_c: target + 1.5,
      heating_allowed: index % 4 !== 3,
    };
  }),
}));

const { batteries, electric_vehicles, home_appliances, inverters } = configured.devices;
export const config: Config = {
  ...configured,
  general: {
    ...configured.general,
    version: "0.4.0",
    data_folder_path: "/data",
    data_output_path: "/data/output",
    config_folder_path: "/data/config",
    config_file_path: "/data/config/EOS.config.json",
  },
  ems: { ...configured.ems, mode: "OPTIMIZATION" },
  devices: {
    ...configured.devices,
    batteries: {
      bat1: {
        ...batteries.bat1,
        name: "Home battery",
        effective_nominal_capacity_wh: CAPACITY.bat1,
      },
    },
    electric_vehicles: {
      ev1: {
        ...electric_vehicles.ev1,
        name: "Family car",
        min_soc_percentage: 80,
        min_soc_deadline_datetime: iso(START + 31 * 3_600_000),
        effective_nominal_capacity_wh: CAPACITY.ev1,
      },
    },
    home_appliances: {
      dishwasher: {
        ...home_appliances.dishwasher,
        name: "Dishwasher",
        cycles_completed_measurement_key: "dishwasher-cycles",
        time_windows: { windows: [{ start_time: "10:00", duration: "6 hours", day_of_week: 2 }] },
      },
    },
    inverters: { inv1: { ...inverters.inv1, name: "Hybrid inverter" } },
    heat_sources: {
      heatpump: {
        device_id: "heatpump",
        name: "Heat pump",
        kind: "heat_pump",
        enabled: true,
        max_electric_power_w: 2400,
        min_electric_power_w: 600,
        electric_power_measurement_key: "heatpump-power",
        zone_ids: ["living", "bedroom"],
      },
    },
  },
  thermal: {
    ...configured.thermal,
    zones: {
      living: {
        zone_id: "living",
        enabled: true,
        room_temperature_measurement_key: "living-temperature",
      },
      bedroom: { zone_id: "bedroom", enabled: true },
    },
  },
  prediction: {
    ...configured.prediction,
    price_lookback_days: 35,
    keep_price_history: true,
    weather_fallback_providers: ["BrightSky", "ClearOutside"],
    weather_max_age_hours: 3,
  },
  weather: { ...configured.weather, provider: "OpenMeteo" },
  measurement: {
    ...configured.measurement,
    pv_production_emr_keys: ["pv-meter"],
    load_emr_keys: ["load-meter"],
  },
};

/** A meter that counts the simulated energy up to now [kWh]. */
function meter(key: "solar" | "load"): Series {
  let total = 4200;
  const data: Record<string, number> = { [iso(START)]: total };
  for (const slot of slots) {
    if (slot.at + SLOT > NOW) break;
    total += slot[key] * HOURS;
    data[iso(slot.at + SLOT)] = total;
  }
  return { data, tz: "UTC" };
}
const reading = (value: number): Series => ({ data: { [iso(NOW - 60_000)]: value }, tz: "UTC" });
const measurements: Record<string, Series> = {
  "pv-meter": meter("solar"),
  "load-meter": meter("load"),
  "bat1-soc-factor": reading(0.64),
  "bat1-charge-power-w": reading(1850),
  "ev1-soc-factor": reading(0.51),
  "dishwasher-cycles": reading(0),
  "heatpump-power": reading(1080),
  "living-temperature": reading(21.2),
};

const series = (value: (slot: (typeof slots)[number]) => number): Series => ({
  data: Object.fromEntries(slots.map((slot) => [iso(slot.at), value(slot)])),
  tz: "UTC",
});
const predictions: Record<string, Series> = {
  pvforecast_ac_power: series((slot) => slot.solar * 1000),
  loadforecast_power_w: series((slot) => slot.load * 1000),
  elecprice_marketprice_wh: series((slot) => slot.price / 1000),
  feed_in_tariff_wh: series(() => 0.0786 / 1000),
  // No weather series: the System page shows OpenMeteo without data.
};

const statuses: Record<string, Status> = {
  // Reports another mode than planned.
  bat1: {
    type: "FRBCActuatorStatus",
    active_operation_mode_id: "SELF_CONSUMPTION",
    operation_mode_factor: 1,
    transition_timestamp: iso(NOW - 120_000),
  },
  ev1: {
    type: "PowerMeasurement",
    measurement_timestamp: iso(NOW - 45_000),
    values: [{ commodity_quantity: "ELECTRIC.POWER.L1", value: 3540 }],
  },
};

const noModel = {
  reason: null,
  fallback: null,
  last_trained_at: null,
  progress: null,
  coverage: [],
  metrics: [],
  actions: [],
} satisfies Partial<Model>;
/** One model in each state. */
export const models: Record<Model["state"], Model> = {
  ready: {
    ...noModel,
    id: "adaptive-pv",
    state: "ready",
    last_trained_at: iso(NOW - 4 * 3_600_000),
    coverage: [
      { code: "archived_readings", label: "Archived readings", value: 8064, unit: "samples" },
      {
        code: "eligible_training_history",
        label: "Eligible training history",
        value: 84,
        unit: "days",
      },
    ],
    metrics: [
      {
        code: "plant_mae",
        scope: "plant",
        horizon_minutes: 30,
        pairs: 25,
        label: "Plant MAE · 30 min (25 pairs)",
        value: 102.5,
        baseline: 124.3,
        unit: "W",
      },
      {
        code: "plant_mae",
        scope: "plant",
        horizon_minutes: 60,
        pairs: 4,
        label: "Plant MAE · 60 min (4 pairs)",
        value: 96,
        baseline: null,
        unit: "W",
      },
    ],
    accuracy_history: [
      [30, 102.5, 124.3],
      [60, 131, 122.8],
      [360, 180, null],
    ].map(([horizon, adaptive, raw]) => ({
      horizon_minutes: horizon!,
      n: 1240,
      days: 84,
      adaptive_mae_w: adaptive!,
      raw_mae_w: raw,
      target_from_ms: START - 84 * 86_400_000,
      target_until_ms: START,
    })),
    actions: ["retrain", "reset"],
  },
  learning: {
    ...noModel,
    id: "residual-load",
    state: "learning",
    reason: "The monthly model is incomplete. Each fit needs at least 1,500 eligible hours.",
    fallback: "Base price extrapolation",
    progress: { completed: 12, total: 30, unit: "fits for 2026-09" },
    coverage: [{ code: "market_history", label: "Market history", value: 288, unit: "hours" }],
  },
  training: {
    ...noModel,
    id: "adaptive-pv",
    state: "training",
    last_trained_at: iso(NOW - 26 * 3_600_000),
    actions: ["reset"],
  },
  unavailable: {
    ...noModel,
    id: "presence",
    state: "unavailable",
    reason: "A configured presence area has no matching measurement channel.",
    diagnostics: {
      missing_areas: ["living"],
      insufficient_areas: [],
      stale_areas: ["bedroom", "office"],
    },
  },
  error: {
    ...noModel,
    id: "thermal",
    state: "error",
    reason: "The fit did not converge.",
    fallback: "Configured parameters",
    actions: ["retrain"],
  },
  disabled: {
    ...noModel,
    id: "thermal",
    state: "disabled",
    reason: "No heating zones configured.",
  },
};

export const prices: Models["price_forecast"] = {
  uses_price_history: true,
  provider: "ElecPriceEnergyCharts",
  lookback_days: 35,
  keep_history: true,
  last_fit: { samples: 3360, interval_seconds: 900, forecast_slots: 96 },
  benchmark_source: "Sample",
  benchmark: [
    { days: 14, mae_eur_mwh: 21.4 },
    { days: 35, mae_eur_mwh: 18.9 },
    { days: 90, mae_eur_mwh: 19.6 },
  ],
};

type Weather = Models["weather"];
const weather: Weather = {
  state: "ready",
  provider: "OpenMeteo",
  active_provider: "OpenMeteo",
  last_success_at: iso(NOW - 1_200_000),
  coverage_end: iso(END),
  remaining_hours: 23.6,
  reason: null,
};
const noWeather = {
  active_provider: null,
  last_success_at: null,
  coverage_end: null,
  remaining_hours: null,
};
/** The weather forecast in each state. */
export const weathers: Record<Weather["state"], Weather> = {
  ready: weather,
  fallback: {
    ...weather,
    state: "fallback",
    active_provider: "BrightSky",
    reason: "OpenMeteo did not answer. BrightSky supplies the forecast.",
  },
  stale: {
    ...weather,
    state: "stale",
    remaining_hours: 1.5,
    reason: "All weather sources failed. The last forecast is still in use.",
  },
  error: {
    ...weather,
    ...noWeather,
    state: "error",
    reason: "No weather source delivered a forecast.",
  },
  waiting: { ...weather, ...noWeather, state: "waiting" },
  import: { ...weather, ...noWeather, state: "import", provider: "WeatherImport" },
  disabled: { ...weather, ...noWeather, state: "disabled", provider: null },
};

const identification: typeof Identification.Type = {
  zone: "living",
  source: "heatpump",
  observation_only: true,
  basis: "delivered_heat",
  state: "observed",
  start: iso(START - 14 * 86_400_000),
  end: iso(START),
  channels: ["living-temperature", "heatpump-power"],
  usable: 1290,
  examined: 1344,
  negative: 12,
  training: 960,
  validation: 330,
  persistence: 0.31,
  candidate: 0.18,
  configured: 0.24,
  parameters: { loss: 0.0124, exchange: 0.31, capacity_ratio: 4.2, gain: 0.43 },
};

const job = { running: false, failed: false, last_seen_s: 42, last_duration_s: 1.8 };
export const runtime: Runtime = {
  started_at: iso(START - 86_400_000),
  revision: 7,
  queued: 0,
  draining: false,
  stage: "IDLE",
  last_run_at: iso(NOW - 600_000),
  last_save_at: iso(NOW - 3_600_000),
  settings_saved: true,
  settings_pending: false,
  settings_autosave: true,
  storage: {
    active: "SQLite",
    requested: "SQLite",
    folder_changed: false,
    restart_required: false,
    pending: 0,
  },
  last_dispatch_at: iso(NOW - 30_000),
  last_acquisition_at: iso(NOW - 60_000),
  last_notification_at: iso(NOW - 600_000),
  missed_notifications: 0,
  mapping_errors: 0,
  dispatch_errors: 1,
  provider_capabilities: [
    { id: "PVForecastImport", enabled: true, import: true, price_history: false },
    { id: "ElecPriceImport", enabled: true, import: true, price_history: true },
  ],
  providers: [
    { id: "OpenMeteo", failure: "timeout", updated_at: iso(NOW - 7_200_000) },
    { id: "ElecPriceImport", failure: null, updated_at: iso(NOW - 1_200_000) },
  ],
  jobs: [
    { ...job, name: "autosave_config", runs: 22, interval_s: 60, due_in_s: 18 },
    { ...job, name: "manage_energy", runs: 144, failed: true, interval_s: 300, due_in_s: 120 },
  ],
  operations: [
    {
      id: "3f1c9a52",
      operation: "run",
      state: "completed",
      accepted_at: iso(NOW - 640_000),
      finished_at: iso(NOW - 600_000),
    },
  ],
};

const health: Health = {
  status: "alive",
  pid: 4242,
  version: "0.4.0",
  started_at: runtime.started_at,
  "energy-management": { last_run_datetime: runtime.last_run_at },
};

const trip = {
  id: "trip",
  start: iso(NOW - 3_600_000),
  end: iso(NOW + 5 * 3_600_000),
  zone_ids: ["living"],
  label: "Office",
};
const holiday = {
  id: "holiday",
  start: iso(NOW + 3 * 86_400_000),
  end: null,
  zone_ids: [],
  label: "Holiday",
};
const absences: Absences = { active: trip, next: holiday, absences: [trip, holiday] };

const backups: ConfigBackups = {
  "20260915-2140": { date_time: iso(NOW - 52_000_000), version: "0.4.0" },
  "20260901-0800": { date_time: iso(NOW - 15 * 86_400_000), version: "0.3.0", invalid: true },
};

const logs: Logs = (
  [
    ["INFO", "Plan computed in 41.2 s."],
    ["WARNING", "OpenMeteo did not answer within 30 s."],
    ["ERROR", "Control value for ev1 was refused."],
  ] as const
).map(([name, message], index) => ({
  time: iso(NOW - (3 - index) * 240_000),
  level: { name },
  message,
}));

const workload: Workload = {
  control_slots: 96,
  tail_slots: 48,
  forecast_slots: 144,
  cycle_slots: null,
  warnings: [
    "Planning 96 control slots and 48 tail slots may be slow. Shorten optimization.horizon_hours or optimization.tail_horizon_hours.",
  ],
  errors: [],
};

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
/** The price model estimates everything after the first day and a half. */
const estimatedFrom = START + 36 * HOUR;
const outlook = Array.from({ length: 96 }, (_, index): [number, number] => {
  const hour = index % 24;
  return [START + index * HOUR, 31 + 8 * bell(hour, 19, 2.5) - 9 * bell(hour, 13, 3)];
});
const energy = (forecast_kwh: number, measured_kwh: number) => ({
  forecast_kwh,
  measured_kwh,
  mean_abs_error_w: 140,
  bias_w: 60,
  samples: 24,
});
export const overview: Overview = {
  timezone: "Europe/Berlin",
  today: START,
  price: {
    unit: "ct/kWh",
    price: outlook.slice(0, 72),
    estimate_beyond_horizon: outlook.slice(72),
    estimated_from: estimatedFrom,
    band: outlook
      .filter(([at]) => at >= estimatedFrom)
      .map(([time, p50]) => ({
        time,
        p10: p50 - 9,
        p25: p50 - 4,
        p50,
        p75: p50 + 5,
        p90: p50 + 11,
      })),
    daily: Array.from({ length: 4 }, (_, index) => ({
      day: START + index * DAY,
      lowest: 22 + index / 2,
      lowest_at: START + index * DAY + 13 * HOUR,
      highest: 39 + index / 3,
      highest_at: START + index * DAY + 19 * HOUR,
      mean: 31.2,
    })),
  },
  days: [
    { day: START - 2 * DAY, pv: energy(38.4, 34.9), load: energy(12.1, 12.8) },
    {
      day: START - DAY,
      pv: energy(41.2, 38.7),
      load: energy(11.8, 12.2),
      temperature: { mean_abs_error_k: 1.3, bias_k: 0.4, samples: 24 },
    },
    { day: START, pv: energy(14.6, 13.1), load: null },
  ],
};

export const readiness: Readiness = {
  ready: false,
  areas: {
    location: [],
    horizon: [],
    pv: ["Plane 0 of pvforecast.planes has no peakpower."],
    weather: ["No weather provider is selected."],
    prices: ["elecprice.tibber.access_token is not set."],
    load: [],
    devices: ["bat1 has no inverter: set battery_id of an inverter to it."],
    measurements: [],
    homeassistant: ["A sentence this page does not know yet."],
  },
  hints: {
    prices: [
      "No feed-in tariff provider is selected, so EOS plans with a feed-in tariff of 0. Select one if you are paid for the energy you feed into the grid.",
    ],
  },
};
const failed = "00000000-0000-4000-8000-000000000001";
export const reports: FailureReports = [
  { report_id: failed, timestamp: iso(NOW - 5 * HOUR) },
  { report_id: "00000000-0000-4000-8000-000000000002", timestamp: iso(NOW - 30 * HOUR) },
];
const home: HomeLocation = { latitude: 52.5, longitude: 13.4 };

type Told = [id: string, name: string, state: string, unit?: string | null, kind?: string | null];
/** Entities of one device; the kind of a sensor in kWh decides how its state counts. */
function told(
  area: string | null,
  device: string | null,
  integration: string,
  entities: Told[],
): HomeAssistantEntity[] {
  return entities.map(([entity_id, name, state, unit = null, kind = null], index) => ({
    entity_id,
    name,
    area,
    device,
    integration,
    unit,
    device_class: kind,
    state_class:
      kind === "energy"
        ? "total_increasing"
        : unit && entity_id.startsWith("sensor.")
          ? "measurement"
          : null,
    state,
    changed: iso(NOW - (index + 1) * 20_000),
  }));
}
/** An inverter with roof strings on MPPT 1 and 3 and the battery on MPPT 4 and 5. */
export const homeAssistant: HomeAssistantHome = {
  entities: [
    ...told("Cellar", "Hybrid inverter", "modbus", [
      ["sensor.inverter_pv_power", "Inverter solar power", "5230", "W", "power"],
      ["sensor.inverter_mppt_1_power", "Inverter MPPT 1 power", "2980", "W", "power"],
      ["sensor.inverter_mppt_3_power", "Inverter MPPT 3 power", "2250", "W", "power"],
      ["sensor.inverter_mppt_4_power", "Inverter MPPT 4 power", "1840", "W", "power"],
      ["sensor.inverter_mppt_5_power", "Inverter MPPT 5 power", "0", "W", "power"],
      ["sensor.inverter_mppt_1_energy", "Inverter MPPT 1 energy", "8412.6", "kWh", "energy"],
      ["sensor.inverter_mppt_3_energy", "Inverter MPPT 3 energy", "6120.3", "kWh", "energy"],
      ["sensor.inverter_mppt_4_energy", "Inverter MPPT 4 energy", "3104.8", "kWh", "energy"],
      ["sensor.inverter_mppt_5_energy", "Inverter MPPT 5 energy", "2873.1", "kWh", "energy"],
      ["sensor.inverter_temperature", "Inverter temperature", "41.5", "°C", "temperature"],
      ["sensor.inverter_status", "Inverter status", "running", null, "enum"],
    ]),
    ...told("Cellar", "Home battery", "modbus", [
      ["sensor.battery_soc", "Battery charge level", "61", "%", "battery"],
      ["sensor.battery_capacity", "Battery capacity", "10.0", "kWh", "energy_storage"],
      ["sensor.battery_power", "Battery power", "1840", "W", "power"],
      ["number.battery_reserve", "Battery reserve", "10", "%"],
      ["switch.battery_grid_charge", "Battery charging from the grid", "off"],
    ]),
    ...told("Hallway", "Electricity meter", "mqtt", [
      ["sensor.meter_import", "Grid import", "12874.2", "kWh", "energy"],
      ["sensor.meter_export", "Grid export", "9031.7", "kWh", "energy"],
      ["sensor.meter_power", "Grid power", "-1210", "W", "power"],
    ]),
    ...told(null, null, "template", [
      ["sensor.house_consumption", "House consumption", "18266.4", "kWh", "energy"],
      ["sensor.solar_production", "Solar production", "14532.9", "kWh", "energy"],
      ["input_number.energy_reserve", "Energy to keep", "2", "kWh"],
      ["input_boolean.holiday", "Holiday mode", "off"],
    ]),
    ...told(null, "Electricity contract", "tibber", [
      ["sensor.electricity_price", "Electricity price", "0.243", "EUR/kWh", "monetary"],
    ]),
    ...told("Garage", "Family car", "mqtt", [
      ["sensor.car_battery_level", "Car charge level", "54", "%", "battery"],
      ["sensor.car_range", "Car range", "212", "km", "distance"],
      ["binary_sensor.car_plugged_in", "Car plugged in", "on", null, "plug"],
    ]),
    ...told("Garage", "Wallbox", "mqtt", [
      ["sensor.wallbox_energy", "Wallbox energy", "2210.5", "kWh", "energy"],
      ["switch.wallbox", "Wallbox", "on"],
    ]),
    ...told("Living room", "Living room thermostat", "zha", [
      ["sensor.living_room_temperature", "Living room temperature", "21.4", "°C", "temperature"],
      ["sensor.living_room_humidity", "Living room humidity", "47", "%", "humidity"],
      ["climate.living_room", "Living room heating", "heat"],
    ]),
    ...told("Bedroom", "Bedroom sensor", "zha", [
      ["sensor.bedroom_temperature", "Bedroom temperature", "18.9", "°C", "temperature"],
      ["sensor.bedroom_battery", "Bedroom sensor battery", "88", "%", "battery"],
    ]),
    ...told("Garden", "Weather station", "mqtt", [
      ["sensor.outdoor_temperature", "Outdoor temperature", "16.2", "°C", "temperature"],
      ["sensor.wind_speed", "Wind speed", "9", "km/h", "wind_speed"],
    ]),
    ...told("Kitchen", "Dishwasher", "mqtt", [
      ["sensor.dishwasher_energy", "Dishwasher energy", "318.4", "kWh", "energy"],
      ["binary_sensor.dishwasher_door", "Dishwasher door", "off", null, "door"],
    ]),
    ...told(null, null, "person", [["person.sample", "Sample person", "home"]]),
    ...told(null, null, "met", [["weather.home", "Weather at home", "partlycloudy"]]),
    ...told("Hallway", "Router", "upnp", [
      ["sensor.router_download", "Router download", "12.4", "Mbit/s", "data_rate"],
    ]),
  ],
  energy: {
    energy_sources: [
      {
        type: "grid",
        flow_from: [
          {
            stat_energy_from: "sensor.meter_import",
            stat_cost: null,
            entity_energy_price: "sensor.electricity_price",
            number_energy_price: null,
          },
        ],
        flow_to: [
          {
            stat_energy_to: "sensor.meter_export",
            stat_compensation: null,
            entity_energy_price: null,
            number_energy_price: 0.079,
          },
        ],
        cost_adjustment_day: 0,
      },
      {
        type: "solar",
        stat_energy_from: "sensor.inverter_mppt_1_energy",
        config_entry_solar_forecast: null,
      },
      {
        type: "solar",
        stat_energy_from: "sensor.inverter_mppt_3_energy",
        config_entry_solar_forecast: null,
      },
      {
        type: "battery",
        stat_energy_from: "sensor.inverter_mppt_5_energy",
        stat_energy_to: "sensor.inverter_mppt_4_energy",
      },
    ],
    device_consumption: [
      { stat_consumption: "sensor.wallbox_energy" },
      { stat_consumption: "sensor.dishwasher_energy", name: "Dishwasher" },
    ],
  },
  country: "DE",
  currency: "EUR",
};
/** What the place search finds in the gallery, for every text. */
const places = {
  results: [
    { name: "Musterstadt", admin1: "Hessen", country: "Germany", latitude: 51.25, longitude: 9.5 },
    { name: "Musterdorf", country: "Germany", latitude: 50.1, longitude: 8.2 },
  ],
};

const enabled = ["PVForecastImport", "ElecPriceImport", "LoadImport", "OpenMeteo"];
const answers: Record<string, unknown> = {
  runtime,
  health,
  config,
  models: {
    models: [models.ready, models.learning, models.unavailable],
    weather,
    price_forecast: prices,
  } satisfies Models,
  "config/readiness": readiness,
  "homeassistant/location": home,
  "homeassistant/home": homeAssistant,
  "prediction/overview": overview,
  "energy-management/reports": reports,
  [`energy-management/reports/${failed}`]: {
    report_id: failed,
    error: "ValueError",
    message: "Missing or invalid PV forecast",
  },
  "energy-management/plan": plan,
  "energy-management/run": plan,
  "energy-management/workload": workload,
  "energy-management/thermal-plan": thermal,
  "energy-management/optimization/solution": solution,
  "energy-management/optimization/solution/OHMRAKEL42": report,
  "measurement/keys": Object.keys(measurements),
  "measurement/value": reading(1),
  "prediction/keys": Object.keys(predictions),
  "thermal/absences": absences,
  "thermal/absences/back": { ended: [trip] },
  "config/backup": backups,
  "logging/log": logs,
  "admin/cache": { files: 12, size_bytes: 48_210 },
  "admin/database/stats": { Measurement: { enabled: true, records: 48_210 } },
  "admin/server/restart": { message: "Restarting" },
};

/** The answer of the sample home to a request below `v1/`. */
function answer(name: string, query: URLSearchParams): unknown {
  switch (name) {
    case "measurement/series":
      return measurements[query.get("key") ?? ""];
    case "prediction/series":
      return predictions[query.get("key") ?? ""];
    case "resource/status":
      return statuses[query.get("resource_id") ?? ""];
    case "prediction/providers":
      return query.has("enabled") ? enabled : [...enabled, "ClearOutside", "LoadAkkudoktor"];
  }
  if (name in answers) return answers[name];
  // Every write succeeds and changes nothing.
  if (name.startsWith("config/")) return config;
  if (name.startsWith("models/")) return answers.models;
  if (name.startsWith("prediction/update") || name.startsWith("admin/")) return {};
  if (name.startsWith("thermal/absences/")) return trip;
  if (name.includes("identif")) return identification;
}

/** Serve one API request from the sample home. */
export async function sampleFetch(input: string): Promise<Response> {
  const url = new URL(input, "http://sample/");
  const body = answer(url.pathname.replace(/^.*?\/v1\//, ""), url.searchParams);
  return body === undefined
    ? Response.json({ title: "Not in the sample home", status: 404 }, { status: 404 })
    : Response.json(body);
}

/** Cut this page off from the household. Call before the app starts, leaving needs a reload. */
export function install() {
  const network = globalThis.fetch;
  globalThis.fetch = (input: RequestInfo | URL, init?: RequestInit) => {
    const url = input instanceof Request ? input.url : String(input);
    if (url.startsWith("https://geocoding-api.")) return Promise.resolve(Response.json(places));
    return /(^|\/)v1\//.test(url) ? sampleFetch(url) : network(input, init);
  };
  // Practically still, but no two calls agree: Vue drops an event as old as its listener.
  let now = NOW;
  Date.now = () => now++;
  // A run the household has not confirmed yet must not show here or be dismissed here.
  Object.defineProperty(globalThis, "sessionStorage", { value: undefined });
}
