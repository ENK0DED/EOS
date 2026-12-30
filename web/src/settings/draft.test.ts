import { Effect, Result, Schema } from "effect";
import { Config, makeEosApi, makeTransport } from "@/api";
import { NetworkError, ProblemError } from "@/api/errors";
import { golden } from "@/api/fixtures/golden";
import {
  acceptServer,
  applyEdits,
  createSecretTags,
  guardedWrite,
  hiddenPaths,
  refusal,
} from "./editor";
import { describe, expect, it } from "vitest";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import {
  changes,
  getAt,
  inEffect,
  joined,
  pathText,
  carryOver,
  problemsIn,
  rebase,
  setAt,
  takeOver,
  writable,
} from "./draft";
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

  it("adds a device with its whole group, as the server demands, and changes one directly", () => {
    const added = edit(configured, "devices/batteries/bat3", { device_id: "bat3" });
    const [write, ...others] = writes(configured, added);
    expect(others).toEqual([]);
    expect(write![0]).toBe("devices/batteries");
    expect(Object.keys(write![1] as object)).toEqual(["bat1", "bat2", "bat3"]);
    const alias = edit(configured, "eosdash/plan/alias/soc", "Charge");
    expect(writes(configured, alias)).toEqual([["eosdash/plan/alias/soc", "Charge"]]);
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

it("keeps all edits when the first write fails", async () => {
  const changes = ["latitude", "longitude"].map((key) => ({ path: ["general", key], value: 11 }));
  const result = await Effect.runPromise(
    applyEdits(changes, (path) =>
      Effect.fail(new NetworkError({ method: "PUT", url: path, status: 0, message: "lost reply" })),
    )!,
  );
  expect(result).toEqual({
    last: null,
    accepted: new Set(),
    remaining: changes,
    failed: {
      path: "general/latitude",
      error: expect.objectContaining({ message: "lost reply" }),
    },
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
  const partial = await Effect.runPromise(applyEdits(changes, send)!);
  expect(partial.last).toBe(server);
  expect(partial.accepted).toEqual(new Set(["general/latitude"]));
  expect(partial.failed?.path).toBe("general/longitude");
  expect(partial.remaining).toHaveLength(2);
  const { base, draft } = acceptServer(server, partial.remaining);
  expect(base.prediction.price_lookback_days).toBe(35);
  expect(draft.prediction?.price_lookback_days).toBe(45);
  const retry = await Effect.runPromise(applyEdits(partial.remaining, send)!);
  expect(retry.failed).toBeNull();
  expect(retry.remaining).toEqual([]);
  expect(calls).toEqual([
    "general/latitude",
    "general/longitude",
    "general/longitude",
    "prediction/price_lookback_days",
  ]);
});

it("validates all edits before constructing any write", () => {
  const edits = [
    { path: ["general", "latitude"], value: 51 },
    { path: ["prediction", "price_lookback_days"], value: 366 },
  ];
  expect(
    applyEdits(edits, () => {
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

it("writes nothing while a text is no valid JSON", () => {
  const invalid = [{ path: ["devices", "items", "0", "options"], text: "{" }];
  const write = () => Effect.succeed(Schema.decodeUnknownSync(Config)(configured));
  const edits = [{ path: ["general", "latitude"], value: 51 }];
  expect(applyEdits(edits, write, invalid)).toBeNull();
  expect(applyEdits(edits, write)).not.toBeNull();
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
      applyEdits(writes, (key) =>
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
    const result = await Effect.runPromise(applyEdits(edits, () => Effect.succeed(server))!);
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

  type Reply = [status: number, body: string, type?: string, etag?: string];
  const problem = (status: number, title: string, detail = "", type = "about:blank"): Reply => [
    status,
    JSON.stringify({ type, title, status, detail, instance: "/v1/config/x" }),
    "application/problem+json",
  ];
  /** Write over the shown configuration: what was sent, or why the write is not confirmed. */
  const attempt = async (path: string, get: Reply | null, put?: Reply, server = shown.base) => {
    const sent: unknown[] = [];
    const answer = ([status, body, type = "application/json", etag]: Reply) =>
      new Response(body, {
        status,
        headers: { "content-type": type, ...(etag ? { etag } : {}) },
      });
    const fetch = async (_url: string, { method, body, headers }: RequestInit) => {
      if (method === "GET") return get ? answer(get) : Promise.reject(new TypeError("offline"));
      sent.push([body, (headers as Record<string, string>)["If-Match"]]);
      return answer(put ?? [200, JSON.stringify(configured)]);
    };
    const write = guardedWrite(makeEosApi(makeTransport({ fetch })), server);
    const result = await Effect.runPromise(Effect.result(write(path, 1)));
    const reason = Result.isFailure(result) ? (refusal(result.failure) ?? "refused") : null;
    expect(sent).toHaveLength(put || !reason ? 1 : 0);
    return reason ?? sent[0];
  };
  const recordedGone = golden("c/groups").get("former battery")!;
  const gone: Reply = [recordedGone.status, recordedGone.body, recordedGone.contentType];

  it("writes only over the value it shows", async () => {
    const latitude = String(shown.base.general!.latitude);
    const tagged: Reply = [200, latitude, "application/json", '"t"'];
    expect(await attempt("general/latitude", tagged)).toEqual(["1", '"t"']);
    expect(await attempt("general/latitude", [200, latitude])).toEqual(["1", undefined]);
    expect(await attempt("general/latitude", [200, "1.5"])).toBe("stale");
    expect(await attempt("general/latitude", null)).toBe("unsent");
    const [bat, added] = ["devices/batteries/bat1", "devices/batteries/new"];
    expect(await attempt(bat, gone)).toBe("stale");
    expect(await attempt(added, gone)).toEqual(["1", undefined]);
    expect(await attempt(added, [200, '{"device_id":"new"}'])).toBe("stale");
    // A missing value and null differ, unless null is the default the configuration left out.
    expect(await attempt(added, [200, "null"])).toBe("stale");
    const unset = edit(configured, "general/timezone_override", null) as Config;
    expect(await attempt("general/timezone_override", gone, undefined, unset)).toBe("stale");
    expect(await attempt("general/timezone_override", [200, "null"], undefined, unset)).toEqual([
      "1",
      undefined,
    ]);
    // The server leaves out settings that have their default, and older servers lack some.
    const { base } = acceptServer(shown.base, []);
    const lookback = "prediction/price_lookback_days";
    expect(await attempt(lookback, gone, undefined, base)).toEqual(["1", undefined]);
    const older = "Error on config value retrieval";
    const index = "Invalid list index at 'x/7': 7; list index out of range,'x/7', ";
    expect(await attempt(added, problem(400, older, index))).toHaveLength(2);
    // Anything else does not tell the value, so nothing is written.
    const html = "text/html";
    for (const unusable of [
      [404, "<html>Not found</html>", html],
      [400, "", html],
      [404, '{"title":"Error on config value retrieval","status":404}'],
      problem(404, "Not Found"),
      problem(400, older, "The value cannot be read"),
      problem(503, "Busy"),
      [200, ""],
      [200, "<html></html>", html],
    ] satisfies Reply[])
      for (const path of ["general/latitude", added, lookback])
        expect(await attempt(path, unusable, undefined, base), String(unusable)).toBe("unchecked");
  });

  it("counts a write as refused only if the server itself says so", async () => {
    const now: Reply = [200, String(shown.base.general!.latitude)];
    const write = (put: Reply) => attempt("general/latitude", now, put);
    expect(await write(problem(400, "Error on update of configuration"))).toBe("refused");
    const invalid = problem(422, "Validation Error", "", "/problems/validation");
    expect(await write(invalid)).toBe("refused");
    expect(await write(problem(412, "Configuration changed meanwhile"))).toBe("stale");
    for (const uncertain of [
      [502, '{"title":"Bad gateway","status":502}'],
      problem(503, "Busy"),
      problem(500, "Internal Server Error"),
      [404, "<html>Not found</html>", "text/html"],
      [412, '{"title":"Precondition failed","status":412}'],
      [200, ""],
    ] satisfies Reply[])
      expect(await write(uncertain), String(uncertain)).toBe("unanswered");
  });

  it("finds every hidden credential of an entry", () => {
    const entry = { name: "a", access: { token: MASK, api_key: "typed" }, list: [{ dsn: MASK }] };
    expect(hiddenPaths(["x"], entry).map(pathText)).toEqual(["x/access/token", "x/list/0/dsn"]);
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
      sent.push(put.slice(0, 3));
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
    const result = await Effect.runPromise(applyEdits(edits, write, [], shown.base)!);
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

describe("settings that the server checks against each other", () => {
  const [battery] = Object.keys(configured.devices.batteries);
  const at = `devices/batteries/${battery}`;

  it("are one write, which keeps what somebody else changes meanwhile", async () => {
    const edits = [`${at}/min_soc_percentage`, `${at}/max_soc_percentage`].map((path, index) => ({
      path: path.split("/"),
      value: [70, 90][index],
    }));
    const other = { path: ["ems", "interval"], value: 600 };
    const [whole, alone, ...rest] = joined([edits[0]!, other, edits[1]!], configured);
    expect(rest).toEqual([]);
    expect(alone).toBe(other);
    // The server takes a device only with its group.
    expect(pathText(whole!.path)).toBe("devices/batteries");
    const written = getAt(whole!.value, [battery!]);
    expect(written).toMatchObject({ min_soc_percentage: 70, max_soc_percentage: 90 });
    expect(written).not.toHaveProperty("effective_nominal_capacity_wh");
    const next = setAt(configured, `${at}/charging_efficiency`.split("/"), 0.5);
    expect(getAt(rebase(next, [whole!]), at.split("/"))).toMatchObject({
      charging_efficiency: 0.5,
      min_soc_percentage: 70,
    });
  });

  it("are written in an order that the server takes, whatever refers to what", async () => {
    const presence = (areas: Record<string, string>, provider: string | null) => {
      const keys = Object.values(areas).map((key) => [key, { quantity: "presence", unit: "1" }]);
      const zones = Object.entries(areas).map(([id, key]) => [id, { measurement_key: key }]);
      const named = edit(fresh, "measurement/channels", Object.fromEntries(keys));
      const placed = edit(named, "presence/zones", Object.fromEntries(zones));
      return edit(placed, "presence/provider", provider) as Config;
    };
    const save = async (base: Config, draft: Config) => {
      let server = base;
      const write = (path: string, value: unknown) => {
        const next = edit(server, path, value) as Config;
        const [zones, channels] = ["presence/zones", "measurement/channels"].map((own) =>
          Object.entries((getAt(next, own.split("/")) ?? {}) as Record<string, unknown>),
        );
        const known = channels!.map(([key]) => key);
        const keys = zones!.map(([, zone]) => getAt(zone, ["measurement_key"]) as string);
        const active = getAt(next, ["presence", "provider"]) != null;
        if (active && (keys.length === 0 || keys.some((key) => !known.includes(key))))
          return Effect.fail(
            new ProblemError({
              status: 400,
              type: "about:blank",
              title: "Error on update of configuration",
              detail: null,
              instance: null,
              reportId: null,
              fromServer: true,
              method: "PUT",
              url: path,
              message: "refused",
            }),
          );
        server = next;
        return Effect.succeed(next);
      };
      const edits = joined(changes(root, base, draft), base);
      const result = await Effect.runPromise(applyEdits(edits, write, [], base)!);
      expect(result.remaining).toEqual([]);
      expect(result.failed).toBeNull();
      expect(changes(root, server, draft)).toEqual([]);
    };
    const [none, one] = [presence({}, null), presence({ hall: "a" }, "PresenceHistory")];
    const two = presence({ hall: "a", den: "b" }, "PresenceHistory");
    await save(none, one);
    await save(two, one);
    await save(one, presence({ hall: "c" }, "PresenceHistory"));
    await save(one, none);
    // Without a source for the presence the server refuses the last area alone, in any order.
    expect(problemsIn([{ path: ["presence", "zones"], value: {} }], presence({}, "x"))).toEqual([
      { path: ["presence", "zones"], problem: { code: "required" } },
    ]);
  });

  it("are repeated on another version, which keeps what only it has", () => {
    const [before, other] = [
      { a: 1, l: ["x"] },
      { a: 1, l: ["w", "x"], b: 2 },
    ];
    expect(carryOver(before, { a: 3, l: ["x", "y"] }, other)).toEqual({
      a: 3,
      l: ["w", "x", "y"],
      b: 2,
    });
    expect(carryOver(before, { l: [] }, other)).toEqual({ l: ["w"], b: 2 });
    expect(carryOver(before, { ...before }, other)).toBe(other);
  });

  it("replace another kind and lose a removed number", () => {
    const penalties = ["optimization", "penalties"];
    const had = setAt(fresh, penalties, { ev_soc_miss: 20 });
    const cleared = { path: penalties, value: {} };
    expect(getAt(rebase(had, [cleared]), penalties)).toEqual({});
    expect(inEffect(had, cleared)).toBe(false);
    expect(inEffect(setAt(had, penalties, {}), cleared)).toBe(true);
    const distribution = ["thermal", "zones", "living", "distribution"];
    const air = setAt(fresh, distribution, { kind: "air", air_flow_m3_per_h: 100 });
    const direct = { path: distribution, value: { kind: "direct" } };
    expect(getAt(rebase(air, [direct]), distribution)).toEqual({ kind: "direct" });
  });
});
