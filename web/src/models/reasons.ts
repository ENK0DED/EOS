/** The sentences with which the server explains the state of a model, in German. */

const sentences: Readonly<Record<string, string>> = {
  "Select the adaptive Akkudoktor PV provider to learn from production.":
    "Wähle die lernende Solarprognose, damit Wattwerk aus deiner Erzeugung lernt.",
  "Check the site coordinates, PV planes, measurement channels and archive.":
    "Prüfe Standort, Dachseiten, Messwerte und Archiv.",
  "Waiting for enough eligible production measurements paired with issued forecasts.":
    "Wartet auf genug Messwerte deiner Erzeugung, die sich mit früheren Prognosen vergleichen lassen.",
  "The last forecast lacked recent reference measurements.":
    "Bei der letzten Prognose fehlten aktuelle Messwerte zum Vergleich.",
  "Local corrections were inactive at night on the last forecast.":
    "Die letzte Prognose entstand nachts. Dann greifen die eigenen Korrekturen nicht.",
  "Select the residual-load electricity price provider.":
    "Wähle als Strompreisquelle den Börsenpreis mit Wetterprognose.",
  "Cannot open the local price model cache.":
    "Der gespeicherte Stand der Preismodelle lässt sich nicht öffnen.",
  "Fitting price models from local history.":
    "Die Preismodelle werden aus dem gespeicherten Verlauf berechnet.",
  "Refreshing market and weather history and monthly models.":
    "Marktdaten, Wetterverlauf und Monatsmodelle werden aktualisiert.",
  "The market data service limited requests. Automatic refresh will retry.":
    "Der Dienst für Marktdaten nimmt gerade keine weiteren Anfragen an. Wattwerk versucht es von selbst noch einmal.",
  "The last training or refresh failed. Previously fitted prices are still available.":
    "Die letzte Aktualisierung ist gescheitert. Die früher berechneten Preise gelten weiter.",
  "Price model refresh failed. Check market and weather history.":
    "Die Preismodelle ließen sich nicht aktualisieren. Prüfe Marktdaten und Wetterverlauf.",
  "The monthly model is incomplete. Each fit needs at least 1,500 eligible hours.":
    "Das Monatsmodell ist noch nicht vollständig. Jeder Teil braucht mindestens 1.500 nutzbare Stunden.",
  "Waiting for cached market measurements and weather forecasts.":
    "Wartet auf Marktdaten und Wetterprognosen.",
  "Select PresenceHistory to learn occupancy from local measurements.":
    "Wähle bei Anwesenheit „Aus Anwesenheitssensoren gelernt“, damit Wattwerk lernt, wann jemand zu Hause ist.",
  "A configured presence area has no matching measurement channel.":
    "Einem Anwesenheitsbereich fehlt der passende Messwert.",
  "Configure a presence zone and its measurement channel.":
    "Lege einen Anwesenheitsbereich mit seinem Sensor an.",
  "Presence is fitted on demand. No completed forecast for these settings yet.":
    "Die Anwesenheit wird bei Bedarf berechnet. Für diese Einstellungen gibt es noch keine Prognose.",
  "Historical occupancy estimates need more observed quarter hours.":
    "Für eine Schätzung sind noch zu wenige Viertelstunden beobachtet.",
  "Presence update failed. Check the zone bindings and measured history.":
    "Die Anwesenheit ließ sich nicht aktualisieren. Prüfe die Sensoren der Bereiche und ihren Verlauf.",
  "No thermal zones configured.": "Es sind noch keine Räume für die Heizung eingerichtet.",
  "No enabled thermal zones.": "Kein Raum ist für die Heizungsplanung eingeschaltet.",
  "Thermal planning uses configured building parameters. The runtime has no automatic parameter training.":
    "Die Heizungsplanung nutzt die eingestellten Gebäudewerte. Sie lernt sie nicht von selbst.",
  "Could not prepare or publish weather data. Check settings and storage.":
    "Die Wetterdaten ließen sich nicht aufbereiten. Prüfe Einstellungen und Speicherplatz.",
  "Previous forecast outside the allowed age": "Die frühere Prognose ist zu alt",
  "Previous forecast no longer covers the horizon":
    "Die frühere Prognose reicht nicht mehr für den Planungszeitraum",
  "Invalid observation time.": "Ein Messwert hat eine ungültige Zeit.",
  "Meter reset or sensor replacement in the last seven days.":
    "In den letzten sieben Tagen wurde ein Zähler zurückgesetzt oder ein Sensor getauscht.",
  "Only direct room heating can be evaluated.":
    "Prüfen lässt sich nur eine Heizung, die den Raum direkt erwärmt.",
  "Select one dedicated heat source for this zone.":
    "Dieser Raum braucht genau eine eigene Wärmequelle.",
  "Bind a delivered heat power meter in W or kW.":
    "Es fehlt ein Messwert für die abgegebene Wärme in W oder kW.",
  "Shared or electrical power cannot identify delivered space heat.":
    "Aus einer geteilten oder elektrischen Leistung lässt sich die Wärme für den Raum nicht ablesen.",
  "Bind a room temperature sensor.": "Es fehlt ein Sensor für die Raumtemperatur.",
  "Bind an outdoor temperature sensor.": "Es fehlt ein Sensor für die Außentemperatur.",
  "Use two distinct temperature channels in °C and delivered thermal power in W or kW.":
    "Nötig sind zwei verschiedene Temperaturen in °C und die abgegebene Wärme in W oder kW.",
  "Check the channel, its units and the measurement history.":
    "Prüfe den Messwert, seine Einheit und den Verlauf.",
  "Measurement grids do not align.": "Die Messwerte passen zeitlich nicht zusammen.",
  "No aligned room, outdoor and delivered heat measurements in seven days.":
    "In sieben Tagen gab es keine gleichzeitigen Messwerte für Raum, Außentemperatur und Wärme.",
  "Estimate reached a fitting limit. Collect more varied heating data.":
    "Die Schätzung stößt an eine Grenze. Dafür braucht es abwechslungsreichere Heizdaten.",
  "Known-input held-out room model does not meet the 0.75 K admission bound":
    "Das Modell trifft die Raumtemperatur noch nicht genau genug. Erlaubt sind 0,75 K Abweichung.",
};
const patterns: readonly (readonly [RegExp, string])[] = [
  [/^(\S+) request or response failed$/, "$1 hat nicht richtig geantwortet"],
  [
    /^(\S+) lacks continuous hourly coverage or required fields$/,
    "Bei $1 fehlen Stunden oder Angaben",
  ],
];

function sentenceDe(text: string, nameOf: (id: string) => string): string | null {
  const known = sentences[text] ?? sentences[text + "."];
  if (known) return known;
  for (const [pattern, german] of patterns) {
    const [, source] = pattern.exec(text) ?? [];
    if (source) return german.replace("$1", nameOf(source));
  }
  return null;
}
/**
 * The explanation in the language of the page, null when nobody translated it yet.
 *
 * @param nameOf The name of a source for its id.
 */
export function reasonText(
  text: string,
  locale: string,
  nameOf: (id: string) => string,
): string | null {
  if (locale !== "de") return text;
  const whole = sentenceDe(text, nameOf);
  if (whole) return whole;
  // The weather joins what went wrong with each source.
  const parts = text.split(". ").map((part) => sentenceDe(part, nameOf));
  return parts.every((part) => part !== null) ? parts.join(". ") + "." : null;
}
