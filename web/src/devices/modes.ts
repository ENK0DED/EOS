/** Labels and colour classes of the operation modes of the plan. */

import { modeCode } from "@/domain/modes";
import type { DeviceKind } from "@/domain/types";

const charge = new Set(["FORCED_CHARGE", "GRID_SUPPORT_IMPORT"]);
const discharge = new Set([
  "FORCED_DISCHARGE",
  "GRID_SUPPORT_EXPORT",
  "PEAK_SHAVING",
  "OUTAGE_SUPPLY",
]);
const auto = new Set([
  "SELF_CONSUMPTION",
  "NON_EXPORT",
  "RESERVE_BACKUP",
  "RAMP_RATE_CONTROL",
  "FREQUENCY_REGULATION",
  "TARGET",
]);
const run = new Set(["RUN", "HEAT", "FORCED_RUN", "RESUME", "LIMIT_POWER"]);

export type Band = "band-charge" | "band-discharge" | "band-auto" | "band-run" | "band-off";

/** The colour class of a wire mode: charging, discharging, automatic, running or off. */
export function bandClass(mode: string): Band {
  if (charge.has(mode)) return "band-charge";
  if (discharge.has(mode)) return "band-discharge";
  if (auto.has(mode)) return "band-auto";
  if (run.has(mode)) return "band-run";
  return "band-off";
}

/** The translated name of a wire mode, or the mode itself when no translation exists. */
export function modeLabel(
  kind: DeviceKind,
  mode: string,
  t: (key: string) => string,
  te: (key: string) => boolean,
): string {
  const code = modeCode(kind, mode);
  if (code === "battery.grid_support_import") return t("ui.gridSupportImport");
  if (code === "vehicle.charge") return t("ui.FORCED_CHARGE");
  return te(`ui.${mode}`) ? t(`ui.${mode}`) : mode;
}

/** A planning warning (`PlanningWarning`) as the pages show it. */
export interface Warning {
  readonly code: string;
  readonly message: string;
}
