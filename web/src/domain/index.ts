/**
 * Domain layer of the frontend: derivation, aggregation and conversion of the answers of EOS.
 *
 * Pure functions only; no network. See `../.scratch/feat/wattwerk-frontend/domain.md`.
 */
export { deriveHome } from "./derive";
export { requests, predictionKeys } from "./requests";
export { segments } from "./segments";
export type { Device, Slot } from "./types";
