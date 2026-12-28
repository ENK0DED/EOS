import { Effect, Result, Schema } from "effect";
import { Config, type ApiError, type Tagged } from "@/api";
import { DecodeError, HttpError, NetworkError, ProblemError } from "@/api/errors";
import {
  acceptServer,
  applyEdits,
  createSecretTags,
  guardedWrite,
  refusal,
  saveEdits,
} from "./editor";
import { describe, expect, it } from "vitest";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import { changes, getAt, pathText, rebase, setAt, takeOver, writable } from "./draft";
import { nodeAt, rootNode } from "./schema";
import { MASK } from "./secrets";

const root = rootNode();
const edit = (base: unknown, path: string, value: unknown) => setAt(base, path.split("/"), value);
const writes = (base: unknown, draft: unknown) =>
  changes(root, base, draft).map((change) => [pathText(change.path), change.value]);

describe("changes", () => {
  it("writes one changed value at its own path", () => {
    expect(writes(fresh, edit(fresh, "general/latitude", 48.1))).toEqual([
      ["general/latitude", 48.1],
    ]);
  });

  it("never writes a computed field", () => {
    expect(writes(fresh, edit(fresh, "general/timezone", "Europe/Vienna"))).toEqual([]);
    expect(writes(fresh, edit(fresh, "elecprice/providers", []))).toEqual([]);
  });

  it("never writes the mask back and writes a new secret", () => {
    expect(getAt(fresh, ["load", "vrm", "token"])).toBe(MASK);
    const untouched = edit(fresh, "load/vrm/site_id", 7);
    expect(writes(fresh, untouched)).toEqual([["load/vrm/site_id", 7]]);
    expect(writes(fresh, edit(fresh, "load/vrm/token", "example-credential"))).toEqual([
      ["load/vrm/token", "example-credential"],
    ]);
    expect(writes(fresh, edit(fresh, "load/vrm/token", null))).toEqual([["load/vrm/token", null]]);
  });

  it("writes a new device map as a whole when there was none", () => {
    expect(getAt(fresh, ["devices", "batteries"])).toBeNull();
    const draft = edit(fresh, "devices/batteries", { bat0: { device_id: "bat0" } });
    expect(writes(fresh, draft)).toEqual([["devices/batteries", { bat0: { device_id: "bat0" } }]]);
  });

  it("adds and changes entries of an existing map one by one, without computed fields", () => {
    const added = edit(configured, "devices/batteries/bat3", { device_id: "bat3" });
    expect(writes(configured, added)).toEqual([["devices/batteries/bat3", { device_id: "bat3" }]]);
    const changed = edit(configured, "devices/batteries/bat1/max_soc_percentage", 90);
    expect(writes(configured, changed)).toEqual([
      ["devices/batteries/bat1/max_soc_percentage", 90],
    ]);
  });

  it("replaces a map without a removed entry and strips its computed fields", () => {
    const batteries = getAt(configured, ["devices", "batteries"]) as Record<
      string,
      Record<string, unknown>
    >;
    const { bat2: _removed, ...rest } = batteries;
    const [write] = changes(root, configured, edit(configured, "devices/batteries", rest));
    expect(pathText(write!.path)).toBe("devices/batteries");
    const kept = (write!.value as Record<string, Record<string, unknown>>).bat1!;
    expect(Object.keys(write!.value as object)).toEqual(["bat1"]);
    expect(kept.device_id).toBe("bat1");
    expect(kept).not.toHaveProperty("effective_nominal_capacity_wh");
    expect(kept).not.toHaveProperty("measurement_keys");
  });

  it("writes a changed list as a whole", () => {
    const draft = edit(fresh, "pvforecast/planes", [{ peakpower: 5, surface_azimuth: 180 }]);
    expect(writes(fresh, draft)).toEqual([
      ["pvforecast/planes", [{ peakpower: 5, surface_azimuth: 180 }]],
    ]);
  });

  it("finds nothing to write in an unchanged configuration", () => {
    expect(changes(root, fresh, structuredClone(fresh))).toEqual([]);
    expect(changes(root, configured, structuredClone(configured))).toEqual([]);
  });
});

describe("writable", () => {
  it("drops masked secrets and computed fields from a section", () => {
    const vrm = getAt(fresh, ["load", "vrm"]);
    expect(writable(nodeAt(["load", "vrm"]), vrm)).toEqual({ site_id: 12345 });
    const value = writable(nodeAt(["general"]), getAt(fresh, ["general"])) as Record<
      string,
      unknown
    >;
    expect(value).not.toHaveProperty("timezone");
    expect(value).toHaveProperty("latitude", 52.52);
  });
});

describe("rebase", () => {
  it("keeps open changes over a configuration the server changed meanwhile", () => {
    const draft = edit(fresh, "general/latitude", 48.1);
    const open = changes(root, fresh, draft);
    const server = edit(fresh, "prediction/hours", 24);
    const next = rebase(server, open);
    expect(getAt(next, ["general", "latitude"])).toBe(48.1);
    expect(getAt(next, ["prediction", "hours"])).toBe(24);
    expect(changes(root, server, next).map((change) => pathText(change.path))).toEqual([
      "general/latitude",
    ]);
  });

  it("keeps the computed fields of a merged object", () => {
    const open = [
      {
        path: ["devices", "batteries", "bat1"],
        value: { device_id: "bat1", max_soc_percentage: 80 },
      },
    ];
    const next = rebase(configured, open);
    expect(getAt(next, ["devices", "batteries", "bat1", "max_soc_percentage"])).toBe(80);
    expect(getAt(next, ["devices", "batteries", "bat1", "measurement_keys"])).toEqual(
      getAt(configured, ["devices", "batteries", "bat1", "measurement_keys"]),
    );
  });
});

it("keeps all edits when the first selected write fails", async () => {
  const changes = ["latitude", "longitude"].map((key) => ({ path: ["general", key], value: 11 }));
  const result = await Effect.runPromise(
    applyEdits(changes, [["general", "longitude"]], (path) =>
      Effect.fail(new NetworkError({ method: "PUT", url: path, status: 0, message: "lost reply" })),
    )!,
  );
  expect(result).toEqual({
    last: null,
    accepted: new Set(),
    remaining: changes,
    failed: {
      path: "general/longitude",
      error: expect.objectContaining({ message: "lost reply" }),
    },
    persistence: "unchanged",
  });
});

it("retries only unconfirmed paths after a partial settings apply", async () => {
  const server = Schema.decodeUnknownSync(Config)(fresh);
  const changes = ["latitude", "longitude"].map((key) => ({ path: ["general", key], value: 11 }));
  changes.push({ path: ["prediction", "price_lookback_days"], value: 45 });
  const calls: string[] = [];
  const send = (path: string) => {
    calls.push(path);
    if (calls.length === 2)
      return Effect.fail(
        new NetworkError({ method: "PUT", url: path, status: 0, message: "lost reply" }),
      );
    return Effect.succeed(server);
  };
  const partial = await Effect.runPromise(applyEdits(changes, [[]], send)!);
  expect(partial.last).toBe(server);
  expect(partial.persistence).toBe("pending");
  expect(partial.accepted).toEqual(new Set(["general/latitude"]));
  expect(partial.failed?.path).toBe("general/longitude");
  expect(partial.remaining).toHaveLength(2);
  const { base, draft } = acceptServer(server, partial.remaining);
  expect(base.prediction.price_lookback_days).toBe(35);
  expect(draft.prediction?.price_lookback_days).toBe(45);
  const retry = await Effect.runPromise(applyEdits(partial.remaining, [[]], send)!);
  expect(retry.failed).toBeNull();
  expect(retry.remaining).toEqual([]);
  expect(retry.persistence).toBe("pending");
  const failed = saveEdits(() =>
    Effect.fail(new NetworkError({ method: "PUT", url: "save", status: 0, message: "lost reply" })),
  );
  await expect(Effect.runPromise(failed)).rejects.toBeDefined();
  const saved = await Effect.runPromise(saveEdits(() => Effect.succeed(server)));
  expect(saved.persistence).toBe("saved");
  expect(calls).toEqual([
    "general/latitude",
    "general/longitude",
    "general/longitude",
    "prediction/price_lookback_days",
  ]);
});

it("validates the whole selection before constructing any write", () => {
  const edits = [
    { path: ["general", "latitude"], value: 51 },
    { path: ["prediction", "price_lookback_days"], value: 366 },
  ];
  expect(
    applyEdits(edits, [[]], () => {
      throw new Error("unexpected write");
    }),
  ).toBeNull();
});

it.each([
  ["devices/batteries/bat1/battery_profile", ""],
  ["adapter/homeassistant/device_measurement_entity_ids/bat1-soc-factor", "   "],
  ["thermal/electric_power_block_seconds", 901],
  ["pvforecast/akkudoktor/weather_models", []],
  ["presence/absences", Array.from({ length: 33 }, () => ({ start: "2026-12-24T08:00:00+01:00" }))],
] as const)("sends no writes if a later %s edit is invalid", async (path, value) => {
  const calls: string[] = [];
  const pending = applyEdits(
    [
      { path: ["general", "latitude"], value: 51 },
      { path: path.split("/"), value },
    ],
    [[]],
    (key) => {
      calls.push(key);
      return Effect.succeed(Schema.decodeUnknownSync(Config)(fresh));
    },
  );
  if (pending) await Effect.runPromise(pending);
  expect(calls).toEqual([]);
  expect(pending).toBeNull();
});

it("checks the selected heating distribution before sending unrelated changes", () => {
  const block = {
    kind: "air",
    air_capacity_j_per_k: 1,
    air_temperature_bounds: { min_temperature_c: 5, max_temperature_c: 40 },
    fan_levels: [{ level_id: "quiet", conductance_w_per_k: 2 }],
    default_fan_level_id: "quiet",
  };
  const prepare = (value: unknown) =>
    applyEdits(
      [
        { path: ["general", "latitude"], value: 51 },
        { path: ["thermal", "zones", "living", "distribution"], value },
      ],
      [[]],
      () => {
        throw new Error("unexpected write");
      },
    );
  expect(prepare({ ...block, fan_levels: [] })).toBeNull();
  expect(prepare({ ...block, default_fan_level_id: "" })).toBeNull();
  expect(prepare(block)).not.toBeNull();
  expect(prepare({ kind: "direct" })).not.toBeNull();
  expect(prepare(null)).not.toBeNull();
});

it("distinguishes a nullable list from nullable list members in JSON fields", () => {
  const steps = "devices/batteries/bat1/soc_value_steps";
  const windows = "presence/zones/desk/ignore_windows";
  const prepare = (path: string, value: unknown) =>
    applyEdits(
      [
        { path: ["general", "latitude"], value: 51 },
        { path: path.split("/"), value },
      ],
      [[]],
      () => {
        throw new Error("unexpected write");
      },
    );
  expect(prepare(steps, null)).not.toBeNull();
  expect(prepare(steps, [[50, 0.2]])).not.toBeNull();
  expect(prepare(steps, [null])).toBeNull();
  expect(prepare(steps, [[50, null]])).toBeNull();
  expect(prepare(windows, null)).toBeNull();
  expect(prepare(windows, [])).not.toBeNull();
});

it("never expands a step selection into an atomic parent write", () => {
  const edits = [{ path: ["general"], value: { latitude: 51, config_save_interval_sec: 900 } }];
  expect(
    applyEdits(edits, [["general", "latitude"]], () => {
      throw new Error("unexpected write");
    }),
  ).toBeNull();
});

it("blocks malformed JSON through parent writes and permits unrelated selections", () => {
  const invalid = [{ path: ["devices", "items", "0", "options"], text: "{" }];
  const write = () => Effect.succeed(Schema.decodeUnknownSync(Config)(configured));
  const edits = [{ path: ["devices", "items"], value: [] }];
  expect(applyEdits([], [["devices"]], write, invalid)).toBeNull();
  expect(applyEdits(edits, [["devices", "items", "1"]], write, invalid)).toBeNull();
  expect(applyEdits(edits, [["general"]], write, invalid)).not.toBeNull();
});

describe("pending map removals", () => {
  const path = ["devices", "batteries"];
  const batteries = configured.devices.batteries;
  const draft = edit(configured, "devices/batteries", {
    bat1: { ...batteries.bat1, max_soc_percentage: 81 },
  });
  const open = changes(root, configured, draft);
  it("replays removals and individual edits without overwriting concurrent changes", () => {
    const server = edit(configured, "devices/batteries", {
      ...batteries,
      bat1: { ...batteries.bat1, min_soc_percentage: 19 },
      bat3: { device_id: "bat3" },
    });
    const next = rebase(server, open);
    expect(getAt(next, path)).toEqual({
      bat1: { ...batteries.bat1, min_soc_percentage: 19, max_soc_percentage: 81 },
      bat3: { device_id: "bat3" },
    });
    expect(writes(server, next)[0]?.[0]).toBe("devices/batteries");
  });
  it("keeps a failed removal through partial save and accepts its eventual success", async () => {
    const server = edit(configured, "general/latitude", 49) as Config;
    const writes = changes(root, configured, edit(draft, "general/latitude", 49));
    const result = await Effect.runPromise(
      applyEdits(writes, [[]], (key) =>
        key === "general/latitude"
          ? Effect.succeed(server)
          : Effect.fail(
              new NetworkError({ method: "PUT", url: key, status: 0, message: "lost reply" }),
            ),
      )!,
    );
    expect(result.accepted.has("general/latitude")).toBe(true);
    const retry = acceptServer(server, result.remaining);
    expect(getAt(retry.draft, [...path, "bat2"])).toBeUndefined();
    const accepted = acceptServer(retry.draft, []);
    expect(changes(root, accepted.base, accepted.draft)).toEqual([]);
  });
  it("accepts a concurrent removal of the last entry even if the server clears the map", () => {
    const clear = changes(root, configured, edit(configured, "devices/batteries", {}));
    const server = edit(configured, "devices/batteries", null);
    expect(rebase(server, clear)).toEqual(server);
  });

  it("stops before deleting an entry changed in the previous write's reply", async () => {
    const server = edit(configured, "devices/batteries/bat2/max_soc_percentage", 81) as Config;
    const edits = changes(root, configured, edit(draft, "general/latitude", 49));
    const result = await Effect.runPromise(applyEdits(edits, [[]], () => Effect.succeed(server))!);
    expect([...result.accepted]).toEqual(["general/latitude"]);
    expect(acceptServer(server, result.remaining).conflicts).toEqual([[...path, "bat2"]]);
  });
});

describe("values that changed on the server", () => {
  const shown = { base: configured as unknown as Config, draft: configured as unknown as Config };
  const state = (path: string, value: unknown) => {
    const draft = edit(configured, path, value) as Config;
    return { shown: { ...shown, draft }, open: changes(root, configured, draft) };
  };

  it("names an edit whose value changed and keeps the edit until a decision", () => {
    const { shown: old, open } = state("general/latitude", 48);
    const moved = edit(configured, "general/latitude", 47) as Config;
    const next = acceptServer(moved, open, old);
    expect(next.changed).toEqual([["general", "latitude"]]);
    expect(getAt(next.draft, ["general", "latitude"])).toBe(48);
    expect(writes(next.base, takeOver(next.draft, next.base, next.changed[0]!))).toEqual([]);
    const same = edit(configured, "general/latitude", 48) as Config;
    expect(acceptServer(same, open, old).changed).toEqual([]);
  });

  it("keeps an edited entry whole when somebody removed it", () => {
    const { shown: old, open } = state("devices/batteries/bat2/max_soc_percentage", 77);
    const path = ["devices", "batteries", "bat2"];
    const { bat2: _gone, ...rest } = configured.devices.batteries;
    const next = acceptServer(edit(configured, "devices/batteries", rest) as Config, open, old);
    expect(next.changed).toEqual([path]);
    expect(getAt(next.draft, path)).toEqual({
      ...configured.devices.batteries.bat2,
      max_soc_percentage: 77,
    });
    expect(writes(next.base, takeOver(next.draft, next.base, path))).toEqual([]);
  });

  it("writes the whole map for a name that has no path", () => {
    const map = "adapter/homeassistant/config_entity_ids";
    const base = edit(configured, map, { a: "sensor.a" });
    const draft = setAt(base, [...map.split("/"), "devices/b"], "sensor.b");
    expect(writes(base, draft)).toEqual([[map, { a: "sensor.a", "devices/b": "sensor.b" }]]);
  });

  it("writes only over the value it shows", async () => {
    const config = configured as unknown as Config;
    const missing = new HttpError({
      status: 404,
      message: "",
      body: "",
      method: "GET",
      url: "",
    });
    const attempt = async (
      path: string,
      now: Effect.Effect<Tagged<unknown>, ApiError>,
      server = config,
    ) => {
      const sent: unknown[] = [];
      const write = guardedWrite(
        {
          configValue: () => now,
          setConfig: (...put) => {
            sent.push(put);
            return Effect.succeed(config);
          },
        },
        server,
      );
      const result = await Effect.runPromise(Effect.result(write(path, 1)));
      return Result.isFailure(result) ? refusal(result.failure) : sent;
    };
    const latitude = config.general!.latitude;
    const value = (value: unknown, etag: string | null = null) => Effect.succeed({ value, etag });
    expect(await attempt("general/latitude", value(latitude, '"t"'))).toEqual([
      ["general/latitude", 1, '"t"'],
    ]);
    expect(await attempt("general/latitude", value(latitude))).toEqual([
      ["general/latitude", 1, null],
    ]);
    expect(await attempt("general/latitude", value(1.5))).toBe("stale");
    expect(await attempt("devices/batteries/bat1", Effect.fail(missing))).toBe("stale");
    expect(await attempt("devices/batteries/new", Effect.fail(missing))).toHaveLength(1);
    expect(await attempt("devices/batteries/new", value({ device_id: "new" }))).toBe("stale");
    // The server leaves out settings that have their default.
    const { base } = acceptServer(config, []);
    expect(
      await attempt("prediction/price_lookback_days", Effect.fail(missing), base),
    ).toHaveLength(1);
    const offline = new NetworkError({ method: "GET", url: "", status: 0, message: "" });
    expect(await attempt("general/latitude", Effect.fail(offline))).toBe("unsent");
    // Without the value of the server nothing is written, also over a missing or default one.
    const problem = { type: "", title: "", detail: null, instance: null, reportId: null };
    const request = { method: "GET", url: "", message: "" };
    const unusable = [500, 503, 422].map(
      (status) => new ProblemError({ ...problem, ...request, status }),
    );
    for (const error of [...unusable, new DecodeError({ ...request, status: 200 })]) {
      expect(await attempt("general/latitude", Effect.fail(error))).toBe("unchecked");
      expect(await attempt("devices/batteries/new", Effect.fail(error))).toBe("unchecked");
    }
    const garbled = new DecodeError({ ...request, method: "PUT", status: 200 });
    expect(refusal(garbled)).toBe("unanswered");
  });

  it("replaces a hidden secret only while it has the tag of the start of the edit", async () => {
    const path = "load/vrm/token";
    let etag: string | null = '"old"';
    const configValue = () => Effect.succeed({ value: MASK as unknown, etag });
    const tags = createSecretTags((key) =>
      Effect.runPromise(configValue()).then((now) => {
        expect(key).toBe(path);
        return now;
      }),
    );
    const sent: unknown[] = [];
    const setConfig = (...put: unknown[]) => {
      sent.push(put);
      return Effect.succeed(configured as unknown as Config);
    };
    const attempt = async () => {
      const write = guardedWrite({ configValue, setConfig }, fresh as unknown as Config, tags);
      const result = await Effect.runPromise(Effect.result(write(path, "new")));
      return Result.isFailure(result) ? refusal(result.failure) : sent.at(-1);
    };
    tags.begin(path);
    expect(await attempt()).toEqual([path, "new", '"old"']);
    etag = '"rotated"';
    tags.begin(path);
    expect(await attempt()).toBe("stale");
    tags.forget(path);
    tags.begin(path);
    expect(await attempt()).toEqual([path, "new", '"rotated"']);
  });

  it("stops before an edit whose value the previous answer shows changed", async () => {
    const { bat2: _removed, ...rest } = configured.devices.batteries;
    const lower = { ...rest.bat1, max_soc_percentage: 77 };
    const draft = edit(edit(configured, "general/latitude", 49), "devices/batteries", {
      bat1: lower,
    });
    const server = edit(
      edit(configured, "general/latitude", 49),
      "devices/batteries/bat1/max_soc_percentage",
      88,
    ) as Config;
    const edits = changes(root, configured, draft);
    const sent: string[] = [];
    const write = (path: string) => {
      sent.push(path);
      return Effect.succeed(server);
    };
    const result = await Effect.runPromise(applyEdits(edits, [[]], write, [], shown.base)!);
    expect(sent).toEqual(["general/latitude"]);
    const next = acceptServer(server, result.remaining, { ...shown, draft: draft as Config });
    expect(next.changed).toEqual([["devices", "batteries", "bat1", "max_soc_percentage"]]);
  });

  it("names a value that changed while its field held no valid JSON", () => {
    const path = ["optimization", "penalties"];
    const moved = setAt(configured, [...path, "ev_soc_miss"], 25) as unknown as Config;
    const invalid = [{ path, text: "{" }];
    expect(acceptServer(moved, [], { ...shown, invalid }).changed).toEqual([path]);
    expect(acceptServer(shown.base, [], { ...shown, invalid }).changed).toEqual([]);
  });
});
