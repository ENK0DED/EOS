import { describe, expect, it } from "vitest";
import { Effect, Result } from "effect";
import { makeEosApi, makeTransport } from "@/api/client";
import { deriveHome } from "@/domain";
import { kindOrder } from "@/devices/model";
import { loadSnapshot } from "@/snapshot";
import { NOW, sampleFetch } from "./sample";

const api = makeEosApi(makeTransport({ fetch: sampleFetch }));

describe("the sample home", () => {
  it("answers everything the pages read and plans a device of every kind", async () => {
    const result = await loadSnapshot(
      api,
      {
        config: null,
        plan: null,
        health: null,
        predictions: {},
        measurements: {},
        runtime: null,
        offline: false,
        loadError: null,
        lastFull: 0,
        now: NOW,
      },
      true,
      new AbortController().signal,
    );
    if (!result || Result.isFailure(result)) throw new Error(JSON.stringify(result));
    const { plan, details } = result.success;
    expect(details?.freshness.failures).toEqual([]);
    expect(details?.consistent).toBe(true);
    const home = deriveHome({
      config: details!.cfg,
      plan,
      solution: details!.sol,
      thermal: details!.heat,
      report: details!.detail,
      now: NOW,
      statuses: details!.status,
      measurements: details!.meters,
      predictions: details!.forecasts,
    });
    const planned = home.devices.filter(
      (device) => device.entries.length || device.kind === "inverter",
    );
    expect(new Set(planned.map((device) => device.kind))).toEqual(new Set(kindOrder));
    expect(home.current?.sources).toMatchObject({ solar: "measured", vehicle: "measured" });
  });

  it("answers the requests of single panels", async () => {
    const read = Effect.all([
      api.models(),
      api.absences(),
      api.backups(),
      api.workload(),
      api.identify("living"),
      api.logs(60),
      api.providers(),
      api.cache(),
      api.database(),
      api.setConfig("prediction/hours", 24),
      api.modelAction("adaptive-pv", "retrain"),
      api.run({}, "id"),
      api.readiness(),
      api.homeLocation(),
      api.homeAssistantHome(),
      api.predictionOverview(),
      api.failureReports().pipe(Effect.flatMap(([newest]) => api.failureReport(newest!.report_id))),
    ]);
    await expect(Effect.runPromise(read)).resolves.toHaveLength(17);
  });
});
