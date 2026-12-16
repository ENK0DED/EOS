/** Both renderers use the same light for the same direction of power flow. */
import type { BatteryState, VehicleState } from "@/domain/appearance";

export const vehicleColors = {
  parked: 0xa6afba,
  connected: 0x72bdfc,
  charging: 0x42edac,
  discharging: 0xffb84c,
} satisfies Record<VehicleState, number>;

export const batteryIndicators = {
  charging: { color: vehicleColors.charging, glow: true },
  discharging: { color: vehicleColors.discharging, glow: true },
  idle: { color: vehicleColors.connected, glow: false },
  mixed: { color: 0xc892ff, glow: true },
  unknown: { color: 0x687584, glow: false },
} satisfies Record<BatteryState, { color: number; glow: boolean }>;

export function ledColor(color: number) {
  return "#" + color.toString(16).padStart(6, "0");
}
