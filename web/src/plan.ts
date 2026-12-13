import { Array as Arr, Effect, HashSet, Ref, Schema } from "effect";
import { computed, shallowRef } from "vue";

const Variant = Schema.Literals(["A", "B", "C"]);
export type Variant = typeof Variant.Type;
export const designs = { A: "Power flow", B: "Day planner", C: "Devices" };
export const parseVariant = (value: unknown) =>
  Schema.decodeUnknownEffect(Variant)(value).pipe(
    Effect.orElseSucceed(() => "A" as const),
    Effect.runSync,
  );

const Appliance = Schema.Struct({
  id: Schema.Literals(["dishwasher", "ev", "washer"]),
  name: Schema.String,
  start: Schema.Number,
  end: Schema.Number,
  kw: Schema.Number,
  reason: Schema.String,
});
export type Device = typeof Appliance.Type;
export const devices = Effect.runSync(
  Schema.decodeUnknownEffect(Schema.Array(Appliance))([
    {
      id: "dishwasher",
      name: "Dishwasher",
      start: 13,
      end: 15,
      kw: 0.65,
      reason: "Runs during the strongest sunshine of the day.",
    },
    {
      id: "ev",
      name: "EV charger",
      start: 14,
      end: 17,
      kw: 3.6,
      reason: "Uses the afternoon solar surplus before the evening price rise.",
    },
    {
      id: "washer",
      name: "Washing machine",
      start: 16,
      end: 18,
      kw: 0.5,
      reason: "Finishes before the evening peak, while the panels are still producing.",
    },
  ]),
);

export const time = (hour: number) => String(hour).padStart(2, "0") + ":00";
export const now = 12;
export const battery = { percent: 68, capacity: 10, kw: 3.2 };
const solar = [
  0, 0, 0, 0, 0, 0, 0.12, 0.52, 1.4, 2.1, 4.05, 4.8, 6.42, 7.23, 6.8, 5.1, 4.7, 3.3, 1.85, 0.78,
  0.22, 0, 0, 0,
];
const base = [
  0.48, 0.36, 0.3, 0.35, 0.29, 0.38, 0.65, 1.94, 1.23, 0.8, 1.24, 0.92, 1.84, 1.1, 0.79, 0.75, 0.95,
  1.35, 2.75, 2.04, 1.5, 1.84, 0.94, 0.58,
];
const price = [
  23, 21, 19, 18, 19, 21, 24, 28, 31, 27, 24, 21, 18.4, 15, 14, 16, 19, 24, 32, 36, 33, 30, 27, 25,
];

const skipped = Ref.makeUnsafe(HashSet.empty<Device["id"]>());
const paused = shallowRef(Effect.runSync(Ref.get(skipped)));
export const isSkipped = (device: Device) => HashSet.has(paused.value, device.id);
export const toggle = (device: Device) =>
  Effect.runSync(
    Effect.gen(function* () {
      paused.value = yield* Ref.updateAndGet(skipped, (ids) =>
        HashSet.has(ids, device.id) ? HashSet.remove(ids, device.id) : HashSet.add(ids, device.id),
      );
    }),
  );
export const scheduled = computed(() => Arr.filter(devices, (d) => !isSkipped(d)));
export const hours = computed(() =>
  Arr.map(solar, (pv, hour) => ({
    hour,
    pv,
    price: price[hour],
    load: Arr.reduce(scheduled.value, base[hour], (kw, d) =>
      hour >= d.start && hour < d.end ? kw + d.kw : kw,
    ),
  })),
);
export const today = computed(() => ({
  solar: Arr.reduce(hours.value, 0, (sum, h) => sum + h.pv),
  usage: Arr.reduce(hours.value, 0, (sum, h) => sum + h.load),
  flexible: Arr.reduce(scheduled.value, 0, (sum, d) => sum + (d.end - d.start) * d.kw),
}));
export const current = computed(() => hours.value[now]);
export const exporting = computed(() => current.value.pv - current.value.load - battery.kw);
