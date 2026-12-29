/** Native readiness is available even when data queries are queued. */
import { Schema } from "effect";
const text = Schema.NullOr(Schema.String);
const optionalTime = Schema.optionalKey(text);
const flag = Schema.optionalKey(Schema.Boolean);
export const Operation = Schema.Struct({
  id: Schema.String,
  operation: Schema.String,
  state: Schema.Literals(["queued", "running", "completed", "failed"]),
  accepted_at: text,
  finished_at: text,
});
export const Runtime = Schema.Struct({
  started_at: Schema.String,
  revision: Schema.Int,
  queued: Schema.Int,
  draining: Schema.Boolean,
  running: optionalTime,
  stage: Schema.optionalKey(
    Schema.Literals([
      "IDLE",
      "DATA_ACQUISITION",
      "FORECAST_RETRIEVAL",
      "OPTIMIZATION",
      "CONTROL_DISPATCH",
    ]),
  ),
  last_run_at: optionalTime,
  last_save_at: optionalTime,
  save_failed: flag,
  writable: flag,
  dashboard: flag,
  probe_bound: flag,
  solar: flag,
  settings_unreadable: flag,
  /** The configuration file holds the settings in effect. Older servers do not tell. */
  settings_saved: flag,
  /** A request that writes settings or their file is accepted and not finished. */
  settings_pending: flag,
  /** The automatic save will write the settings in effect. */
  settings_autosave: flag,
  storage_imported: flag,
  network_unsupported: flag,
  database_failed: flag,
  utc_fallback: flag,
  storage: Schema.Struct({
    active: Schema.String,
    requested: Schema.String,
    folder_changed: Schema.Boolean,
    restart_required: Schema.Boolean,
    pending: Schema.Int,
  }),
  last_dispatch_at: optionalTime,
  last_acquisition_at: optionalTime,
  last_notification_at: optionalTime,
  missed_notifications: Schema.optionalKey(Schema.Int),
  mapping_errors: Schema.optionalKey(Schema.Int),
  dispatch_errors: Schema.optionalKey(Schema.Int),
  provider_capabilities: Schema.optionalKey(
    Schema.Array(
      Schema.Struct({
        id: Schema.String,
        enabled: Schema.Boolean,
        import: Schema.Boolean,
        price_history: Schema.Boolean,
      }),
    ),
  ),
  providers: Schema.optionalKey(
    Schema.Array(Schema.Struct({ id: Schema.String, failure: text, updated_at: text })),
  ),
  jobs: Schema.Array(
    Schema.Struct({
      name: Schema.String,
      running: Schema.Boolean,
      runs: Schema.Int,
      failed: Schema.Boolean,
      interval_s: Schema.NullOr(Schema.Finite),
      last_duration_s: Schema.Finite,
      last_seen_s: Schema.NullOr(Schema.Finite),
      due_in_s: Schema.NullOr(Schema.Finite),
    }),
  ),
  operations: Schema.Array(Operation),
});
export type Runtime = typeof Runtime.Type;

const metric = Schema.optionalKey(Schema.NullOr(Schema.Finite));
export const Identification = Schema.Struct({
  zone: Schema.String,
  source: optionalTime,
  reason: optionalTime,
  observation_only: Schema.Literal(true),
  basis: Schema.Literal("delivered_heat"),
  state: Schema.Literals(["observed", "insufficient"]),
  start: optionalTime,
  end: optionalTime,
  channels: Schema.optionalKey(Schema.Array(Schema.String)),
  usable: metric,
  examined: metric,
  negative: metric,
  training: metric,
  validation: metric,
  persistence: metric,
  candidate: metric,
  configured: metric,
  parameters: Schema.optionalKey(
    Schema.Struct({
      loss: Schema.Finite,
      exchange: Schema.Finite,
      capacity_ratio: Schema.Finite,
      gain: Schema.Finite,
    }),
  ),
});
