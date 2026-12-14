import type { Models } from "../schemas";

// The Python recordings do not include the native Models endpoint.
export const forecasts = {
  weather: {
    state: "disabled",
    provider: null,
    active_provider: null,
    last_success_at: null,
    coverage_end: null,
    remaining_hours: null,
    reason: null,
  },
  price_forecast: {
    uses_price_history: false,
    provider: null,
    lookback_days: 35,
    keep_history: false,
    last_fit: null,
    benchmark_source:
      "DE-LU hourly wholesale prices, 2024, 48-hour extrapolation (SMARD / Energy-Charts)",
    benchmark: [],
  },
} satisfies Omit<Models, "models">;
