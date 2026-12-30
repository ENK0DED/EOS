import { Effect } from "effect";
import { computed, createSSRApp, shallowRef } from "vue";
import { renderToString } from "vue/server-renderer";
import { createI18n } from "vue-i18n";
import { createMemoryHistory, createRouter } from "vue-router";
import { describe, expect, it, vi } from "vitest";
import { deriveHome } from "@/domain";
import config from "@/domain/fixtures/configured/config.json";
import plan from "@/domain/fixtures/configured/plan.json";
import report from "@/domain/fixtures/configured/report.json";
import solution from "@/domain/fixtures/configured/solution.json";
import Devices from "./Devices.vue";
import { translations } from "@/messages";

// The recordings of integ/all:parity/rest/golden/e/configured.json run at this moment.
const now = Date.parse("2026-09-16T08:20:30.123456Z");

const home: {
  config: ReturnType<typeof shallowRef<unknown>>;
  thermal: ReturnType<typeof shallowRef<unknown>>;
  report: ReturnType<typeof shallowRef<unknown>>;
  statuses: ReturnType<typeof shallowRef<Record<string, unknown>>>;
  [key: string]: unknown;
} = {
  config: shallowRef<unknown>(config),
  plan: shallowRef<unknown>(plan),
  solution: shallowRef<unknown>(solution),
  report: shallowRef<unknown>(report),
  thermal: shallowRef<unknown>([]),
  statuses: shallowRef<Record<string, unknown>>({}),
  measurements: shallowRef<Record<string, unknown>>({}),
  now: shallowRef(now),
  timezone: computed(() => "Europe/Berlin"),
  expired: computed(() => false),
  loading: shallowRef(false),
  busy: shallowRef<string | null>(null),
  error: shallowRef<string | null>(null),
  model: computed(() =>
    deriveHome({
      config: home.config.value,
      plan,
      solution,
      thermal: home.thermal.value,
      now,
      statuses: home.statuses.value ?? {},
      measurements: {},
      predictions: {},
      report: home.report.value,
    }),
  ),
  read: vi.fn(() => Promise.reject(new Error("offline in tests"))),
  execute: vi.fn((_effect: Effect.Effect<unknown, unknown>) => Promise.resolve(undefined)),
  run: vi.fn(() => Promise.resolve(true)),
};

vi.mock("@/state", () => ({ useHome: () => home }));

const modes = {
  IDLE: ["Hold", "Halten"],
  SELF_CONSUMPTION: ["Self-consumption", "Eigenverbrauch"],
  NON_EXPORT: ["Avoid export", "Einspeisung vermeiden"],
  FORCED_CHARGE: ["Charge", "Laden"],
  GRID_SUPPORT_IMPORT: ["Charge from grid", "Netzladen"],
  OFF: ["Off", "Aus"],
  RUN: ["Run", "Betrieb"],
} as const;

async function render(path: string, locale: "en" | "de"): Promise<string> {
  const index = locale === "en" ? 0 : 1;
  const ui = Object.fromEntries(Object.entries(modes).map(([key, pair]) => [key, pair[index]]));
  const all = translations[locale];
  const i18n = createI18n({
    legacy: false,
    locale,
    messages: { [locale]: { ...all, ui: { ...all.ui, ...ui, close: "×", failed: "!" } } },
  });
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: "/devices", name: "devices", component: Devices },
      { path: "/devices/:id", name: "device", component: Devices },
      { path: "/settings/:section?", name: "settings", component: Devices },
    ],
  });
  await router.push(path);
  await router.isReady();
  const page = createSSRApp(Devices).use(i18n).use(router);
  return renderToString(page);
}

describe("devices page", () => {
  it("lists every configured device with what the plan does now", async () => {
    const html = await render("/devices", "en");
    for (const id of ["bat1", "bat2", "ev1", "dishwasher", "inv1", "inv2"])
      expect(html).toContain(`/devices/${id}`);
    expect(html).toContain("Batteries");
    expect(html).toContain("Plan now");
    expect(html).toContain("Now: ");
  });

  it("words a note of the planner by what the sentence of the server says", async () => {
    const note = (code: string, message: string) => ({ code, devices: ["ev1"], message });
    const warnings = [
      note(
        "vehicle_target_unreachable",
        "The target of ev1 (80.0 %) is not reached by the end of the horizon: the plan charges as much as possible and reaches 79.8 % (short by 0.2 percentage points).",
      ),
      note(
        "thermal_heat_plan_failed",
        "The heat plan could not be computed 2 times during the search (solver failure, see the log); the heat plan of the other results was kept.",
      ),
    ];
    home.report.value = { ...report, warnings };
    const html = await render("/devices/ev1", "en");
    home.report.value = report;
    expect(html).toContain("reaches 79.8 % in time, not 80.0 %");
    expect(html).toContain("The other results count.");
  });

  it("shows a battery with its schedule, limits, warnings and readings in German", async () => {
    const html = await render("/devices/bat1", "de");
    expect(html).toContain("Speicher");
    expect(html).toContain("Ablauf");
    expect(html).toContain("Mindestladestand");
    expect(html).toContain("10 %");
    expect(html).toContain("8 kWh");
    expect(html).toContain("Kein aktueller Ladestand");
    expect(html).toContain("No usable fresh state of charge for bat1");
    expect(html).toContain("bat1-soc-factor");
    expect(html).toContain("/settings/devices?path=devices/batteries/bat1/min_soc_percentage");
    expect(html).not.toContain("devices.");
  });

  it("shows the appliance run planned at night", async () => {
    const html = await render("/devices/dishwasher", "en");
    expect(html).toContain("Run");
    expect(html).toContain("Energy per run");
    expect(html).toContain("1.5 kWh");
    expect(html).not.toContain("dishwasher.cycles_completed");
  });

  it("shows a heat source with its room plan and the absences", async () => {
    // Schema-shaped (HeatSourceSettings, ThermalZoneSettings, ThermalPlan): no recording has one.
    const heated = structuredClone(config) as Record<string, any>;
    heated.devices.heat_sources = {
      hp1: {
        device_id: "hp1",
        kind: "heat_pump",
        enabled: true,
        max_electric_power_w: 3000,
        zone_ids: ["living"],
      },
    };
    heated.thermal.zones = {
      living: { zone_id: "living", room_temperature_measurement_key: "living-temperature-degc" },
    };
    const interval = (start: string, end: string, target: number) => ({
      start_datetime: start,
      end_datetime: end,
      min_temperature_c: 19,
      target_temperature_c: target,
      max_temperature_c: 23,
      heating_allowed: true,
    });
    home.config.value = heated;
    home.thermal.value = [
      {
        zone_id: "living",
        plan_id: "p1",
        source: "hp1",
        revision: 1,
        basis_control_revision: 0,
        issued_at: "2026-09-16T08:20:30Z",
        valid_until: "2026-09-16T08:50:30Z",
        intervals: Array.from({ length: 9 }, (_, i) => {
          const start = Date.parse("2026-09-16T08:15:00Z") + i * 3_600_000;
          return interval(
            new Date(start).toISOString(),
            new Date(start + 3_600_000).toISOString(),
            i % 2 ? 20.5 : 21,
          );
        }),
      },
    ];
    try {
      const html = await render("/devices/hp1", "en");
      expect(html).toContain("Living");
      expect(html).toMatch(/<button[^>]*aria-expanded="false"[^>]*>/);
      expect(html).toContain("Show all 9 intervals");
      expect(html).toContain("Now 21.0 °C, allowed 19.0–23.0 °C");
      expect(html).toContain("Absences");
      expect(html).toContain("Report absence");
      expect(html).toContain("living-temperature-degc");
      expect(html).toContain("Heat pump");
    } finally {
      home.config.value = config;
      home.thermal.value = [];
    }
  });

  it.each([
    ["FORCED_CHARGE", "2026-09-16T08:20:00Z", true],
    ["IDLE", "2026-09-16T08:20:00Z", false],
    ["CUSTOM", "2026-09-16T08:20:00Z", false],
    ["FORCED_CHARGE", "2026-09-16T07:20:00Z", false],
    ["FORCED_CHARGE", "2026-09-16T08:20:35Z", false],
    ["FORCED_CHARGE", null, false],
  ] as const)("compares %s at %s only for current known modes", async (mode, at, differs) => {
    home.statuses.value = {
      bat1: {
        type: "FRBCActuatorStatus",
        active_operation_mode_id: mode,
        operation_mode_factor: 1,
        transition_timestamp: at,
      },
    };
    try {
      const html = await render("/devices/bat1", "en");
      expect(html).toContain("Planned now");
      expect(html).toContain("Reported mode");
      expect(html.includes("Reported mode differs from the plan")).toBe(differs);
      expect(html).not.toContain("Measured power");
      if (mode === "CUSTOM") expect(html).toContain("CUSTOM");
    } finally {
      home.statuses.value = {};
    }
  });

  it("tells a measured power from the planned mode", async () => {
    home.statuses.value = {
      bat1: {
        type: "PowerMeasurement",
        measurement_timestamp: "2026-09-16T08:20:00Z",
        values: [{ commodity_quantity: "ELECTRIC.POWER.L1", value: -300.0 }],
      },
    };
    try {
      const html = await render("/devices/bat1", "en");
      expect(html).toContain("Planned now");
      expect(html).toContain("Measured power");
      expect(html).toContain("-0.30 kW");
      expect(html).not.toContain(">Measured<");
      expect(html).not.toContain("Mode now, measured");
    } finally {
      home.statuses.value = {};
    }
  });

  it("explains plug-in times on a vehicle and offers the run dialog", async () => {
    const html = await render("/devices/ev1", "de");
    expect(html).toContain("Anschlusszeiten");
    expect(html).toContain("die ganze Zeit angeschlossen");
    expect(html).toContain("Anschlusszeiten eingeben");
    expect(html).not.toContain("devices.");
  });

  it("writes appliance windows as text", async () => {
    const windowed = structuredClone(config) as Record<string, any>;
    Object.assign(windowed.devices.home_appliances.dishwasher, {
      time_windows: { windows: [{ start_time: "22:00:00.000000", duration: "PT8H" }] },
      cycle_time_windows: {
        windows: [{ start_time: "12:00:00.000000", duration: "PT2H", value: 0, day_of_week: 0 }],
      },
    });
    home.config.value = windowed;
    try {
      const html = await render("/devices/dishwasher", "en");
      expect(html).toContain("22:00–06:00 next day");
      expect(html).toContain("Run 1: Monday, 12:00–14:00");
      expect(html).not.toContain("start_time");
    } finally {
      home.config.value = config;
    }
  });

  it("says so for an unknown device", async () => {
    const html = await render("/devices/heatpump9", "en");
    expect(html).toContain("There is no device “heatpump9” in the configuration.");
  });
});
