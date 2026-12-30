/** Model management copy. Native server diagnostics stay intact. */
const en = {
  name: {
    "adaptive-pv": "Adaptive PV",
    "residual-load": "Residual-load prices",
    presence: "Presence",
    thermal: "Thermal",
  },
  state: {
    ready: "Ready",
    learning: "Learning",
    training: "Training",
    disabled: "Disabled",
    unavailable: "Unavailable",
    error: "Error",
  },
  loading: "Loading models…",
  unsupported: "This server does not offer model management.",
  weather: {
    title: "Weather forecast",
    active: "Active provider",
    primary: "Primary provider",
    success: "Last successful update",
    coverage: "Remaining coverage",
    end: "Forecast ends",
    state: {
      disabled: "Disabled",
      import: "Import only",
      waiting: "Waiting for data",
      ready: "Ready",
      fallback: "Fallback active",
      stale: "Stale forecast",
      error: "Error",
    },
  },
  price: {
    title: "Price forecast",
    provider: "Configured electricity price provider",
    none: "No provider selected",
    ets: "Uses this lookback for ETS extrapolation when needed. Only available price history is used.",
    unused: "This provider does not use the ETS lookback.",
    window: "Lookback",
    fit: "Last extrapolation",
    inputs: "{samples} observations at {minutes} min intervals for {slots} forecast intervals",
    history: "Price retention with SQLite",
    keep: "Indefinitely",
    cleanup: "Standard cleanup",
    benchmark: "Offline price forecast comparison",
    sample:
      "Hourly wholesale prices for Germany and Luxembourg, tested offline in 48-hour windows covering 2024. These results do not measure live performance at your home.",
  },
  gaps: {
    missing_areas: "No presence readings",
    insufficient_areas: "Too few presence readings",
    stale_areas: "Outdated presence readings",
  },
  trained: "Last successful training",
  progress: "History required for training",
  savedFits: "Saved monthly models",
  count: "{completed} of {total} {unit}",
  history: "Available history",
  noEvidence: "Training history and accuracy are unavailable.",
  accuracy: "Accuracy",
  mae: "The numbers are average errors. Lower is better.",
  averageError: "Average error",
  reasonOther: "The server gives a reason that has no translation yet.",
  pvBaseline: "The baseline is the uncorrected PV forecast.",
  pv: {
    allocation:
      "Allocation covers the entire PV database, including unused pages, on disk or in memory. Journal files are excluded.",
    recent: "Recent accuracy",
    retained: "Retained accuracy",
    sample:
      "Completed forecast pairs for the whole plant over the last 730 UTC calendar days. Only days with pairs count. The baseline is the uncorrected forecast.",
    horizon: "Forecast horizon",
    model: "Error of the model",
    baseline: "Error of the baseline",
    change: "Error vs baseline",
    lower: "{amount} lower",
    higher: "{amount} higher",
    same: "No change",
  },
  model: "Model",
  baseline: "Baseline",
  fallback: "Active fallback",
  settings: "Open {section} settings",
  retrain: {
    label: "Retrain",
    title: "Retrain {name}?",
    hint: "Fit this model again using the measurements available on this server. This can take a few minutes.",
    pending: "Retraining…",
    started: "Training started. Status updates automatically.",
    done: "Training run finished.",
  },
  reset: {
    label: "Reset",
    title: "Reset {name}?",
    hint: "Clear the saved fit and keep measurements and forecast history. Current forecasts stay in place. The next update can train the model again.",
    month:
      "Clear fitted prices for the selected forecast month. Current forecasts and market and weather history stay in place. The next update can train the model again.",
    pending: "Resetting…",
    done: "Model reset. Measurements were kept.",
  },
};

const de: typeof en = {
  name: {
    "adaptive-pv": "Adaptive PV-Prognose",
    "residual-load": "Strompreise nach Residuallast",
    presence: "Anwesenheit",
    thermal: "Gebäudethermik",
  },
  state: {
    ready: "Bereit",
    learning: "Lernt",
    training: "Im Training",
    disabled: "Deaktiviert",
    unavailable: "Nicht verfügbar",
    error: "Fehler",
  },
  loading: "Modelle werden geladen…",
  unsupported: "Dieser Server bietet keine Modellverwaltung an.",
  weather: {
    title: "Wetterprognose",
    active: "Aktiver Anbieter",
    primary: "Hauptanbieter",
    success: "Letzte erfolgreiche Aktualisierung",
    coverage: "Verbleibende Abdeckung",
    end: "Prognoseende",
    state: {
      disabled: "Deaktiviert",
      import: "Nur Import",
      waiting: "Warte auf Daten",
      ready: "Bereit",
      fallback: "Ersatzanbieter aktiv",
      stale: "Veraltete Prognose",
      error: "Fehler",
    },
  },
  price: {
    title: "Preisprognose",
    provider: "Gewählter Strompreisanbieter",
    none: "Kein Anbieter ausgewählt",
    ets: "Nutzt diesen Zeitraum bei Bedarf für die ETS-Extrapolation. Die Prognose verwendet nur bereits verfügbare Preise.",
    unused: "Dieser Anbieter nutzt den ETS-Rückblick nicht.",
    window: "Rückblick",
    fit: "Letzte Extrapolation",
    inputs: "{samples} Werte im Abstand von {minutes} Min. für {slots} Prognoseintervalle",
    history: "Preisverlauf in SQLite",
    keep: "Dauerhaft speichern",
    cleanup: "Normale Bereinigung",
    benchmark: "Offline-Vergleich der Preisprognosen",
    sample:
      "Stündliche Großhandelspreise für Deutschland und Luxemburg, offline in 48-Stunden-Fenstern über das gesamte Jahr 2024 getestet. Die Ergebnisse messen nicht die laufende Prognosegüte bei dir zu Hause.",
  },
  gaps: {
    missing_areas: "Keine Anwesenheitsdaten",
    insufficient_areas: "Zu wenige Anwesenheitsdaten",
    stale_areas: "Veraltete Anwesenheitsdaten",
  },
  trained: "Letztes erfolgreiches Training",
  progress: "Benötigte Trainingsdaten",
  savedFits: "Gespeicherte Monatsmodelle",
  count: "{completed} von {total} {unit}",
  history: "Verfügbare Historie",
  noEvidence: "Trainingsverlauf und Genauigkeit sind nicht verfügbar.",
  accuracy: "Genauigkeit",
  mae: "Die Zahlen sind durchschnittliche Fehler. Je kleiner, desto besser.",
  averageError: "Durchschnittlicher Fehler",
  reasonOther: "Der Server nennt einen Grund, den es noch nicht auf Deutsch gibt.",
  pvBaseline: "Die Referenz ist die unkorrigierte PV-Prognose.",
  pv: {
    allocation:
      "Der reservierte Speicher umfasst die gesamte PV-Datenbank samt ungenutzten Seiten auf dem Datenträger oder im Arbeitsspeicher. Journaldateien sind ausgenommen.",
    recent: "Aktuelle Genauigkeit",
    retained: "Langzeitgenauigkeit",
    sample:
      "Abgeschlossene Prognosepaare für die gesamte Anlage aus den letzten 730 UTC-Kalendertagen. Nur Tage mit Paaren zählen. Die Referenz ist die unkorrigierte Prognose.",
    horizon: "Prognosehorizont",
    model: "Fehler des Modells",
    baseline: "Fehler der Referenz",
    change: "Fehler gegenüber Referenz",
    lower: "{amount} niedriger",
    higher: "{amount} höher",
    same: "Unverändert",
  },
  model: "Modell",
  baseline: "Referenz",
  fallback: "Aktiver Ersatz",
  settings: "Einstellungen für {section} öffnen",
  retrain: {
    label: "Neu trainieren",
    title: "„{name}“ neu trainieren?",
    hint: "Das Modell wird mit den vorhandenen Messdaten auf diesem Server neu trainiert. Das kann einige Minuten dauern.",
    pending: "Training läuft…",
    started: "Training gestartet. Der Status wird automatisch aktualisiert.",
    done: "Trainingslauf abgeschlossen.",
  },
  reset: {
    label: "Zurücksetzen",
    title: "„{name}“ zurücksetzen?",
    hint: "Die gespeicherte Anpassung wird gelöscht. Messdaten und Prognosen bleiben erhalten. Bei der nächsten Aktualisierung kann das Modell erneut trainiert werden.",
    month:
      "Die Preismodelle für den ausgewählten Monat werden gelöscht. Prognosen, Markt- und Wetterdaten bleiben erhalten. Bei der nächsten Aktualisierung können die Modelle erneut trainiert werden.",
    pending: "Wird zurückgesetzt…",
    done: "Modell zurückgesetzt. Die Messdaten bleiben erhalten.",
  },
};

export const modelsMessages = { en, de };

// The native endpoint sends English labels. Leave new labels and technical units intact.
const labelsDe = new Map([
  ["archived_readings", "Archivierte Messwerte"],
  ["archived_long_forecasts", "Archivierte Langzeitprognosen"],
  ["archived_forecasts", "Archivierte Prognosen"],
  ["issued_baselines", "Ausgegebene Referenzprognosen"],
  ["archive_allocation", "Reservierter Archivspeicher"],
  ["eligible_training_history", "Nutzbare Trainingsdaten"],
  ["completed_comparisons", "Abgeschlossene Vergleiche"],
  ["market_history", "Marktdaten"],
  ["reconstructed_issues", "Rekonstruierte Prognosen"],
  ["residual_load_mae", "Durchschnittlicher Fehler der Residuallast"],
  ["configured_areas", "Konfigurierte Bereiche"],
  ["least_supported_area", "Bereich mit den wenigsten Daten"],
  ["enabled_zones", "Aktive Zonen"],
  ["with_configured_parameters", "Mit festgelegten Parametern"],
  ["Weather forecast", "Wetterprognose"],
  ["Calibrated weather forecast", "Kalibrierte Wetterprognose"],
  ["Previous month's price model", "Preismodell des Vormonats"],
  ["Base price extrapolation", "Fortschreibung des Basispreises"],
]);

const labelsEn = new Map([["residual_load_mae", "Average error of the residual load"]]);

/** Render known diagnostics by code. Unknown diagnostics retain their supplied label. */
export function diagnosticLabel(
  item: { code: string; label: string; horizon_minutes?: number | null; pairs?: number | null },
  locale: string,
) {
  if (item.code === "plant_mae" && item.horizon_minutes != null && item.pairs != null) {
    return locale === "de"
      ? `${item.horizon_minutes} min voraus (${item.pairs} Paare)`
      : `${item.horizon_minutes} min ahead (${item.pairs} pairs)`;
  }
  return (locale === "de" ? labelsDe : labelsEn).get(item.code) ?? item.label;
}

/** Preserve unrecognized provider fallback descriptions. */
export function modelLabel(text: string, locale: string) {
  return locale === "de" ? (labelsDe.get(text) ?? text) : text;
}

const unitsDe = new Map([
  ["days", ["Tag", "Tage"]],
  ["hours", ["Stunde", "Stunden"]],
  ["samples", ["Messwert", "Messwerte"]],
  ["records", ["Datensatz", "Datensätze"]],
  ["pairs", ["Paar", "Paare"]],
  ["zones", ["Zone", "Zonen"]],
]);

/** Counts use the singular for one observation. The German progress phrase uses the dative. */
export function modelUnit(unit: string, count: number, locale: string, progress = false) {
  const forms = unitsDe.get(unit);
  if (locale !== "de") return forms && count === 1 ? unit.slice(0, -1) : unit;
  if (!forms) return unit.replace(/^fits for (\d{4}-\d{2})$/, "Modellen für $1");
  if (count === 1) return forms[0];
  return progress && !forms[1].endsWith("n") ? forms[1] + "n" : forms[1];
}
