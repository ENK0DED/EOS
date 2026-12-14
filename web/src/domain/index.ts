/**
 * Domain layer of the frontend: derivation, aggregation and conversion of the answers of EOS.
 *
 * Pure functions only; no network. See `../.scratch/feat/wattwerk-frontend/domain.md`.
 */
export { deriveHome, type DeriveInput } from "./derive";
export { requests, predictionKeys, type Requests } from "./requests";
export { segments, type Segment } from "./segments";
export { applianceModes, batteryModes, heatModes, modeCode, modeCodes } from "./modes";
export { alignStart, dayKey, windows, zoneOffset } from "./time";
export { epoch } from "./wire";
export type {
  Device,
  DeviceKind,
  Entry,
  Home,
  Limits,
  Notice,
  Provenance,
  Quantity,
  Reading,
  Slot,
  Temperature,
} from "./types";
