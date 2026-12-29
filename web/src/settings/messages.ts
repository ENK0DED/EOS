// Copy of the settings pages, nested under `settings` by the root messages.

const sectionIds = [
  "setup",
  "appearance",
  "location",
  "solar",
  "consumption",
  "prices",
  "weather",
  "devices",
  "heating",
  "planning",
  "adapters",
  "advanced",
  "backups",
] as const;
type Pair = readonly [en: string, de: string];
type Copy = { [key: string]: Pair | Copy };

const section: Record<(typeof sectionIds)[number], Pair> = {
  setup: ["Set-up", "Einrichtung"],
  appearance: ["Appearance", "Darstellung"],
  location: ["Home & location", "Zuhause & Standort"],
  solar: ["Solar", "Solar"],
  consumption: ["Consumption", "Verbrauch"],
  prices: ["Prices & tariffs", "Preise & Tarife"],
  weather: ["Weather", "Wetter"],
  devices: ["Battery, car & appliances", "Speicher, Auto & Geräte"],
  heating: ["Heating", "Heizung"],
  planning: ["Planning", "Planung"],
  adapters: ["Connections", "Anbindungen"],
  advanced: ["All settings", "Alle Einstellungen"],
  backups: ["Save & backups", "Speichern & Sicherungen"],
};

const sectionHint: Record<(typeof sectionIds)[number], Pair> = {
  appearance: [
    "Choose how your home appears in the energy flow. These settings never change your energy plan.",
    "So erscheint dein Zuhause im Energiefluss. Diese Einstellungen ändern deine Energieplanung nicht.",
  ],
  setup: [
    "The few settings Wattwerk needs before it can plan for your home.",
    "Die wenigen Angaben, die Wattwerk für die erste Planung braucht.",
  ],
  location: [
    "Where your home is. Solar and weather forecasts use this location.",
    "Wo dein Zuhause liegt. Solar- und Wetterprognosen nutzen diesen Standort.",
  ],
  solar: [
    "Where the solar forecast comes from and which panels you have.",
    "Woher die Solarprognose kommt und welche Module du hast.",
  ],
  consumption: [
    "How Wattwerk estimates what your home consumes.",
    "Wie Wattwerk den Verbrauch deines Haushalts schätzt.",
  ],
  prices: [
    "Grid prices, the feed-in tariff and fees the plan pays or earns.",
    "Strompreise, Einspeisetarif und Gebühren, mit denen der Plan rechnet.",
  ],
  weather: ["The weather forecast for your location.", "Die Wetterprognose für deinen Standort."],
  devices: [
    "Devices Wattwerk schedules. Leave a list empty if you do not have the device.",
    "Geräte, die Wattwerk einplant. Lass eine Liste leer, wenn du das Gerät nicht hast.",
  ],
  heating: [
    "Heat sources and rooms for the thermal planning.",
    "Wärmequellen und Räume für die Wärmeplanung.",
  ],
  planning: [
    "When Wattwerk plans and how far ahead it looks.",
    "Wann Wattwerk plant und wie weit es vorausschaut.",
  ],
  adapters: [
    "Systems that send readings to Wattwerk and receive its plan.",
    "Systeme, die Messwerte an Wattwerk senden und den Plan erhalten.",
  ],
  advanced: [
    "Every setting of the configuration, generated from its schema.",
    "Jede Einstellung der Konfiguration, erzeugt aus ihrem Schema.",
  ],
  backups: [
    "Save changes before restarting. Database selection and storage paths take effect on restart.",
    "Speichere Änderungen vor dem Neustart. Datenbankauswahl und Speicherpfade gelten ab dem Neustart.",
  ],
};

const part: Record<string, Pair> = {
  general: ["General", "Allgemein"],
  cache: ["Cache", "Zwischenspeicher"],
  database: ["Database", "Datenbank"],
  ems: ["Energy management", "Energiemanagement"],
  logging: ["Logging", "Protokoll"],
  devices: ["Devices", "Geräte"],
  thermal: ["Thermal planning", "Wärmeplanung"],
  measurement: ["Measurements", "Messwerte"],
  optimization: ["Optimization", "Optimierung"],
  prediction: ["Forecasts", "Prognosen"],
  presence: ["Presence", "Anwesenheit"],
  elecfee: ["Grid fees", "Netzentgelte"],
  elecprice: ["Electricity price", "Strompreis"],
  feedintariff: ["Feed-in tariff", "Einspeisetarif"],
  load: ["Consumption forecast", "Verbrauchsprognose"],
  pvforecast: ["Solar forecast", "Solarprognose"],
  weather: ["Weather", "Wetter"],
  server: ["Server", "Server"],
  utils: ["Utilities", "Hilfsfunktionen"],
  adapter: ["Connections", "Anbindungen"],
  eosdash: ["EOSdash", "EOSdash"],
};

const field: Record<string, Pair> = {
  home: ["Your home", "Dein Zuhause"],
  garage: ["Garage", "Garage"],
  shape: ["House style", "Haustyp"],
  facing: ["Front door faces", "Ausrichtung der Haustür"],
  solar_layout: ["Panel placement", "Modulanordnung"],
  balcony_panels: ["Balcony panels", "Balkonmodule"],
  hidden_equipment: ["Hidden equipment", "Ausgeblendete Geräte"],
  cars: ["Cars", "Autos"],
  vehicle_id: ["Vehicle", "Fahrzeug"],
  body: ["Body style", "Karosserie"],
  paint: ["Paint", "Lackfarbe"],
  latitude: ["Latitude (°)", "Breitengrad (°)"],
  longitude: ["Longitude (°)", "Längengrad (°)"],
  timezone_override: ["Time zone (leave empty to derive it)", "Zeitzone (leer: aus dem Standort)"],
  config_save_mode: ["Save changes", "Änderungen speichern"],
  config_save_interval_sec: ["Automatic save every (s)", "Automatisch speichern alle (s)"],
  name: ["Name", "Name"],
  peakpower: ["Peak power (kWp)", "Spitzenleistung (kWp)"],
  surface_azimuth: ["Azimuth (°, 180 = south)", "Ausrichtung (°, 180 = Süden)"],
  surface_tilt: ["Tilt (°)", "Neigung (°)"],
  loss: ["System losses (%)", "Systemverluste (%)"],
  inverter_paco: ["Inverter AC power (W)", "Wechselrichter-AC-Leistung (W)"],
  measurement_key: ["Measurement key", "Messwert-Schlüssel"],
  battery_profile: ["Battery profile", "Speicherprofil"],
  nominal_capacity_wh: ["Capacity (Wh)", "Kapazität (Wh)"],
  max_charge_power_w: ["Maximum charge power (W)", "Maximale Ladeleistung (W)"],
  max_discharge_power_w: ["Maximum discharge power (W)", "Maximale Entladeleistung (W)"],
  min_soc_percentage: ["Minimum state of charge (%)", "Minimaler Ladestand (%)"],
  max_soc_percentage: ["Maximum state of charge (%)", "Maximaler Ladestand (%)"],
  levelized_cost_of_storage_amt_kwh: ["Storage cost per kWh", "Speicherkosten je kWh"],
  inverter_profile: ["Inverter profile", "Wechselrichterprofil"],
  battery_id: ["Connected battery", "Angeschlossener Speicher"],
  nominal_power_w: ["Nominal power (W)", "Nennleistung (W)"],
  max_power_w: ["Maximum power (W)", "Maximale Leistung (W)"],
  max_ac_charge_power_w: ["Maximum AC charge power (W)", "Maximale AC-Ladeleistung (W)"],
  consumption_wh: ["Energy per run (Wh)", "Energie je Lauf (Wh)"],
  duration_h: ["Duration (h)", "Dauer (h)"],
  num_cycles: ["Runs", "Läufe"],
  schedule_mode: ["Repeat", "Wiederholung"],
  time_windows: ["Allowed times", "Zeitfenster"],
  cycle_time_windows: ["Times for each run", "Zeitfenster je Lauf"],
  windows: ["Windows", "Zeitfenster"],
  start_time: ["Start time", "Startzeit"],
  duration: ["Duration", "Dauer"],
  value: ["Value", "Wert"],
  config_entity_ids: ["Configuration entities", "Entitäten für Einstellungen"],
  load_emr_entity_ids: ["Consumption meters", "Verbrauchszähler"],
  grid_export_emr_entity_ids: ["Export meters", "Einspeisezähler"],
  grid_import_emr_entity_ids: ["Import meters", "Bezugszähler"],
  pv_production_emr_entity_ids: ["Solar meters", "Solarzähler"],
  device_measurement_entity_ids: ["Device readings", "Gerätemesswerte"],
  device_instruction_entity_ids: ["Device instructions", "Geräteanweisungen"],
  solution_entity_ids: ["Plan results", "Planergebnisse"],
  earliest_start_datetime: ["Earliest start", "Frühester Start"],
  deadline_datetime: ["Finished by", "Fertig bis"],
  import_limit_w: ["Grid import limit (W)", "Bezugsgrenze (W)"],
  export_limit_w: ["Grid export limit (W)", "Einspeisegrenze (W)"],
  kind: ["Kind", "Art"],
  enabled: ["Enabled", "Aktiv"],
  max_electric_power_w: ["Maximum electric power (W)", "Maximale elektrische Leistung (W)"],
  min_electric_power_w: ["Minimum electric power (W)", "Minimale elektrische Leistung (W)"],
  zone_ids: ["Rooms", "Räume"],
  room_temperature_measurement_key: ["Room temperature key", "Schlüssel der Raumtemperatur"],
  presence_measurement_key: ["Presence key", "Schlüssel der Anwesenheit"],
  comfort: ["Comfort band", "Komfortbereich"],
  mode: ["Mode", "Modus"],
  interval: ["Interval (s)", "Intervall (s)"],
  startup_delay: ["Delay after start (s)", "Verzögerung nach dem Start (s)"],
  horizon_hours: ["Planning horizon (h)", "Planungshorizont (h)"],
  interval_sec: ["Plan interval (s)", "Planintervall (s)"],
  hours: ["Forecast hours", "Prognosestunden"],
  historic_hours: ["History kept (h)", "Aufbewahrte Historie (h)"],
  price_lookback_days: ["Price forecast lookback (days)", "Zeitraum für die Preisprognose (Tage)"],
  keep_price_history: ["Keep price history indefinitely", "Preisverlauf dauerhaft speichern"],
  weather_fallback_providers: ["Fallback providers", "Ersatzanbieter"],
  weather_max_age_hours: ["Maximum forecast age (hours)", "Maximales Prognosealter (Stunden)"],
  host: ["Host", "Host"],
  port: ["Port", "Port"],
  loadakkudoktor_year_energy_kwh: ["Yearly consumption (kWh)", "Jahresverbrauch (kWh)"],
  import_file_path: ["Import file", "Importdatei"],
  import_json: ["Import data (JSON)", "Importdaten (JSON)"],
  access_token: ["Access token", "Zugangstoken"],
  token: ["Token", "Token"],
  api_key: ["API key", "API-Schlüssel"],
  site_id: ["Site id", "Anlagen-ID"],
  home_id: ["Home id", "Haus-ID"],
  bidding_zone: ["Bidding zone", "Gebotszone"],
  entity_id: ["Entity id", "Entitäts-ID"],
  base_url: ["Server address", "Serveradresse"],
  direct_marketing_enabled: ["Direct marketing", "Direktvermarktung"],
  load_emr_keys: ["Consumption meter keys", "Schlüssel der Verbrauchszähler"],
  pv_production_emr_keys: ["Solar meter keys", "Schlüssel der Solarzähler"],
  provider: ["Provider", "Anbieter"],
  mqtt: ["MQTT", "MQTT"],
  username: ["User name", "Benutzername"],
  password: ["Password", "Passwort"],
  homeassistant_discovery: ["Announce to Home Assistant", "Bei Home Assistant anmelden"],
  discovery_prefix: ["Discovery prefix", "Discovery-Präfix"],
  base_topic: ["Base topic", "Basis-Topic"],
  solution_keys: ["Published plan results", "Veröffentlichte Planergebnisse"],
  device_ids: ["Published devices", "Veröffentlichte Geräte"],
  mdns_enabled: ["Announce in the network (mDNS)", "Im Netzwerk bekannt machen (mDNS)"],
  mdns_host: ["Announced address", "Bekannt gemachte Adresse"],
  adapter_supports_pv_charge_limit: [
    "Connection applies the solar charge limit",
    "Anbindung setzt das Solar-Ladelimit um",
  ],
  reserve_mode: ["Use of the reserve", "Umgang mit der Reserve"],
};

const option: Record<string, Pair> = {
  DISABLED: ["Off: plan only on request", "Aus: nur auf Anforderung planen"],
  PREDICTION: ["Forecasts only", "Nur Prognosen"],
  OPTIMIZATION: ["Plan automatically", "Automatisch planen"],
  AUTOMATIC: ["Automatically", "Automatisch"],
  MANUAL: ["Only when I save", "Nur beim Speichern"],
  ONCE: ["Once", "Einmal"],
  DAILY: ["Every day", "Täglich"],
  BEST_EFFORT: ["As close as possible", "So nah wie möglich"],
  STRICT: ["Strictly", "Verbindlich"],
  electric_room: ["Electric heater", "Elektroheizung"],
  heat_pump: ["Heat pump", "Wärmepumpe"],
  window: ["Keep it in the battery", "Im Speicher halten"],
  load_margin: ["Plan it as extra consumption", "Als Mehrverbrauch einplanen"],
  local: ["Computed by Wattwerk", "Von Wattwerk berechnet"],
  remote: ["Service api.akkudoktor.net", "Dienst api.akkudoktor.net"],
};

const group: Record<string, Pair> = {
  general: ["Location", "Standort"],
  devices_batteries: ["Batteries", "Batteriespeicher"],
  devices_electric_vehicles: ["Electric vehicles", "Elektroautos"],
  devices_inverters: ["Inverters", "Wechselrichter"],
  devices_home_appliances: ["Appliances", "Haushaltsgeräte"],
  devices_home_appliancesHint: [
    "Appliances whose start Wattwerk may shift, like a dishwasher or a washing machine.",
    "Geräte, deren Start Wattwerk verschieben darf, etwa Spül- oder Waschmaschine.",
  ],
  devices_grid_connection: ["Grid connection", "Netzanschluss"],
  devices_heat_sources: ["Heat sources", "Wärmequellen"],
  thermal_zones: ["Rooms", "Räume"],
  ems: ["Automatic planning", "Automatische Planung"],
  optimization: ["Plan", "Plan"],
  prediction: ["Forecasts", "Prognosen"],
  adapter_nodered: ["Node-RED", "Node-RED"],
  adapter_homeassistant: ["Home Assistant", "Home Assistant"],
  adapter_mqtt: ["MQTT", "MQTT"],
  adapter_mqttHint: [
    "Publishes the plan to an MQTT broker once MQTT is chosen above.",
    "Veröffentlicht den Plan über einen MQTT-Broker, sobald oben MQTT gewählt ist.",
  ],
  pvforecast: ["Solar forecast", "Solarprognose"],
  load: ["Consumption forecast", "Verbrauchsprognose"],
  elecprice: ["Electricity price", "Strompreis"],
  feedintariff: ["Feed-in tariff", "Einspeisetarif"],
  elecfee: ["Grid fees", "Netzentgelte"],
  elecfeeHint: [
    "Optional: fees added to the market price, if your provider does not include them.",
    "Optional: Entgelte zum Marktpreis, falls dein Anbieter sie nicht enthält.",
  ],
  weather: ["Weather forecast", "Wetterprognose"],
  adapter: ["Connected systems", "Angebundene Systeme"],
  planes: ["Solar panels", "Solarmodule"],
  planesHint: [
    "One entry per roof surface or string with its own orientation.",
    "Ein Eintrag je Dachfläche oder String mit eigener Ausrichtung.",
  ],
};

const settings: Copy = {
  title: ["Settings", "Einstellungen"],
  subtitle: [
    "Set up your home and how Wattwerk plans for it.",
    "Richte dein Zuhause ein und wie Wattwerk dafür plant.",
  ],
  sections: ["Settings sections", "Bereiche der Einstellungen"],
  section,
  sectionHint,
  appearance: {
    rendering: ["Display on this device", "Anzeige auf diesem Gerät"],
    modes: {
      animated: ["Animated 3D", "3D animiert"],
      static: ["Still 3D", "3D statisch"],
      svg: ["SVG", "SVG"],
    },
    local: [
      "Saved in this browser. Reduced motion uses a still image. Devices without WebGPU use SVG.",
      "Lokal gespeichert. Bei reduzierter Bewegung bleibt das Bild statisch. Ohne WebGPU wird SVG verwendet.",
    ],
    shared: ["Your home", "Dein Zuhause"],
    note: [
      "House and vehicle details are shared across your household.",
      "Haus und Fahrzeuge werden für den ganzen Haushalt gespeichert.",
    ],
    shapes: {
      row: ["Terraced house", "Reihenhaus"],
      bungalow: ["Bungalow", "Bungalow"],
      house: ["House", "Haus"],
      villa: ["Large house", "Großes Haus"],
      apartment: ["Apartment block", "Mehrfamilienhaus"],
      cabin: ["Cabin", "Hütte"],
      castle: ["Castle", "Schloss"],
    },
    equipment: ["Equipment", "Ausstattung"],
    hint: [
      "Only configured equipment is available here.",
      "Hier erscheint nur die eingerichtete Ausstattung.",
    ],
    gear: {
      solar: ["Solar panels", "Solarmodule"],
      battery: ["Home battery", "Batteriespeicher"],
      inverter: ["Inverter", "Wechselrichter"],
      heat: ["Heating", "Heizung"],
      vehicle: ["Cars and chargers", "Autos und Ladestationen"],
    },
    layouts: {
      roof: ["Rooftop", "Dachanlage"],
      balcony: ["Balcony solar", "Balkonkraftwerk"],
      both: ["Roof and balcony", "Dach und Balkon"],
    },
    compass: {
      N: ["North", "Norden"],
      NE: ["Northeast", "Nordosten"],
      E: ["East", "Osten"],
      SE: ["Southeast", "Südosten"],
      S: ["South", "Süden"],
      SW: ["Southwest", "Südwesten"],
      W: ["West", "Westen"],
      NW: ["Northwest", "Nordwesten"],
    },
    bodies: {
      hatchback: ["Hatchback", "Schrägheck"],
      sedan: ["Sedan", "Limousine"],
      estate: ["Estate", "Kombi"],
      suv: ["SUV", "SUV"],
    },
    driveway: ["Driveway", "Einfahrt"],
    stall: ["Parking space {n}", "Stellplatz {n}"],
    carHint: [
      "Show up to two configured EVs. Parking is illustrative. A cable appears during measured charging or discharging.",
      "Zeige bis zu zwei eingerichtete E-Autos. Der Stellplatz zeigt keine Anwesenheit an. Das Kabel erscheint, wenn das Auto laut Messung lädt oder Strom abgibt.",
    ],
    empty: ["Empty", "Leer"],
    swatches: ["Paint colors for {name}", "Lackfarben für {name}"],
    custom: ["Custom color for {name}", "Eigene Farbe für {name}"],
  },
  part,
  partLabel: ["Part of the configuration", "Teil der Konfiguration"],
  field,
  /** By key, or by path with underscores where a key means something else elsewhere. */
  hint: {
    adapter_homeassistant_base_url: [
      "For example http://homeassistant.local:8123. Leave it empty in the Home Assistant app.",
      "Zum Beispiel http://homeassistant.local:8123. In der Home-Assistant-App leer lassen.",
    ],
    adapter_homeassistant_token: [
      "A long-lived access token from your Home Assistant profile. Leave it empty in the Home Assistant app.",
      "Ein langlebiges Zugriffstoken aus deinem Home-Assistant-Profil. In der Home-Assistant-App leer lassen.",
    ],
    adapter_mqtt_host: [
      "Name or address of the broker, without mqtt://. Leave it empty in the Home Assistant app to use its broker and login.",
      "Name oder Adresse des Brokers, ohne mqtt://. In der Home-Assistant-App leer lassen, um deren Broker und Anmeldung zu nutzen.",
    ],
    adapter_mqtt_port: [
      "Usually 1883. Used only with a host.",
      "Meist 1883. Gilt nur mit einem Host.",
    ],
    adapter_mqtt_username: ["Used only with a host.", "Gilt nur mit einem Host."],
    adapter_mqtt_password: ["Used only with a host.", "Gilt nur mit einem Host."],
    homeassistant_discovery: [
      "Home Assistant then creates the entities by itself. Turn it off for a broker Home Assistant does not use.",
      "Home Assistant legt die Entitäten dann selbst an. Schalte es aus, wenn Home Assistant diesen Broker nicht nutzt.",
    ],
    discovery_prefix: [
      "The topic Home Assistant listens on for new devices.",
      "Das Topic, auf dem Home Assistant neue Geräte erwartet.",
    ],
    base_topic: [
      "Give every Wattwerk server on the same broker its own topic.",
      "Gib jedem Wattwerk-Server am selben Broker ein eigenes Topic.",
    ],
    solution_keys: [
      "For example costs_amt. Leave the list unset to publish all results.",
      "Zum Beispiel costs_amt. Ohne Liste werden alle Ergebnisse veröffentlicht.",
    ],
    device_ids: [
      "Leave the list unset to publish the instructions of all devices.",
      "Ohne Liste werden die Anweisungen aller Geräte veröffentlicht.",
    ],
    mdns_enabled: [
      "Home Assistant and other clients then find this server by themselves. Takes effect after a restart.",
      "Home Assistant und andere Programme finden diesen Server dann von selbst. Gilt nach einem Neustart.",
    ],
    mdns_host: [
      "Set it only if this server is reached at another address than its own, for example behind a proxy. Takes effect after a restart.",
      "Nur nötig, wenn dieser Server unter einer anderen als der eigenen Adresse erreichbar ist, etwa hinter einem Proxy. Gilt nach einem Neustart.",
    ],
    adapter_supports_pv_charge_limit: [
      "Turn it on only if your automation limits solar charging to pv_charge_limit_w. With an export limit, the plan can then feed in first and charge from the rest.",
      "Nur einschalten, wenn deine Automation das Laden mit Solarstrom auf pv_charge_limit_w begrenzt. Mit einer Einspeisegrenze kann der Plan dann zuerst einspeisen und mit dem Rest laden.",
    ],
    reserve_mode: [
      "Either planned discharge stops at the reserve, or its energy above the minimum charge level is planned as extra consumption, spread over the coming time windows. A window that has begun gets no extra.",
      "Entweder endet die geplante Entladung bei der Reserve, oder ihre Energie über dem Mindestladestand wird als Mehrverbrauch eingeplant, verteilt auf die kommenden Zeitfenster. Ein laufendes Zeitfenster bekommt keinen Aufschlag.",
    ],
    pvforecast_akkudoktor_backend: [
      "Wattwerk computes the forecast from Open-Meteo weather. The service api.akkudoktor.net is often overloaded and refuses some orientations.",
      "Wattwerk berechnet die Prognose aus dem Wetter von Open-Meteo. Der Dienst api.akkudoktor.net ist oft überlastet und lehnt manche Ausrichtungen ab.",
    ],
    pvforecast_pvforecastimport_import_json: [
      "Without solar panels, enter {'{'}\"pvforecast_ac_power\": [0, 0, 0]{'}'} with one zero for each hour of the forecast.",
      "Ohne Solaranlage trägst du {'{'}\"pvforecast_ac_power\": [0, 0, 0]{'}'} ein, mit einer Null für jede Stunde der Prognose.",
    ],
    inverter_profile: [
      "generic-hybrid counts 13 W for standby. If your consumption forecast already includes them, the plan counts them twice, about 0.3 kWh a day.",
      "generic-hybrid rechnet mit 13 W im Standby. Sind sie schon in deiner Verbrauchsprognose, zählt der Plan sie doppelt, etwa 0,3 kWh am Tag.",
    ],
    ems_interval: [
      "Time between two plans. With a heat pump, the validity of the heating plan must be longer.",
      "Zeit zwischen zwei Planungen. Mit Wärmepumpe muss der Heizplan länger gelten.",
    ],
    plan_ttl_seconds: [
      "Counts from the start of a run. Make it longer than the planning interval plus two runs, or there is no valid heating plan at times.",
      "Zählt ab dem Start einer Planung. Wähle mehr als das Planungsintervall plus zwei Durchläufe, sonst fehlt zeitweise ein gültiger Heizplan.",
    ],
    thermal_measurement_max_age_seconds: [
      "Choose more than the time between two readings. Adapters read once per planning interval.",
      "Wähle mehr als die Zeit zwischen zwei Messwerten. Adapter lesen einmal je Planungsintervall.",
    ],
    optimization_measurement_max_age_seconds: [
      "Choose more than twice the planning interval, so that one failed reading does no harm. Without a usable charge level, the plan starts at 0 %.",
      "Wähle mehr als das doppelte Planungsintervall, damit ein ausgefallener Messwert nicht schadet. Ohne brauchbaren Ladestand beginnt der Plan bei 0 %.",
    ],
    presence_sample_max_age_seconds: [
      "Adapters read once per planning interval. To lower the heating during an absence, choose more than that here and for the presence age under Heating.",
      "Adapter lesen einmal je Planungsintervall. Damit die Heizung bei Abwesenheit absenkt, wähle hier und beim Alter der Anwesenheit unter Heizung mehr als das.",
    ],
    min_soc_max_duration_h: [
      "Starts again with every plan, so automatic planning can keep putting off the charging. Use the fixed deadline there.",
      "Beginnt mit jeder Planung neu. Beim automatischen Planen kann sich das Laden so immer weiter verschieben. Nutze dort den festen Zeitpunkt.",
    ],
    weather_fallback_providers: [
      "If the primary provider fails, Wattwerk tries the providers below in order. We recommend OpenMeteo as the primary provider, then BrightSky and optionally ClearOutside.",
      "Fällt der Hauptanbieter aus, versucht Wattwerk die folgenden Anbieter der Reihe nach. Wir empfehlen OpenMeteo als Hauptanbieter, danach BrightSky und bei Bedarf ClearOutside.",
    ],
    weather_max_age_hours: [
      "If all online providers fail, Wattwerk can reuse the last valid forecast. Choose how old it may be (1–24 hours). Set 0 to disable reuse.",
      "Fallen alle Online-Anbieter aus, kann Wattwerk die letzte gültige Prognose weiterverwenden. Lege fest, wie alt sie sein darf (1–24 Stunden). Bei 0 ist die Wiederverwendung deaktiviert.",
    ],
    price_lookback_days: [
      "Choose 1 to 365 days of past prices for ETS extrapolation of electricity prices and feed-in tariffs. The default is 35 days. Longer windows fill as prices accumulate.",
      "Wähle für die ETS-Extrapolation von Strompreisen und Einspeisetarifen einen Rückblick von 1 bis 365 Tagen. Voreingestellt sind 35 Tage. Längere Zeiträume füllen sich mit den gespeicherten Preisen.",
    ],
    keep_price_history: [
      "Only with SQLite. This overrides automatic cleanup for electricity prices and feed-in tariffs without changing the forecast lookback.",
      "Nur mit SQLite. Strompreise und Einspeisetarife bleiben von der automatischen Bereinigung ausgenommen. Der Rückblick für die Prognose bleibt gleich.",
    ],
  },
  weather: {
    preset: ["Use recommended settings", "Empfehlung übernehmen"],
    presetHint: [
      "Try OpenMeteo, then BrightSky, then ClearOutside. If all three fail, reuse a complete forecast up to 3 hours old. These providers receive your location when used.",
      "Zuerst OpenMeteo, dann BrightSky, dann ClearOutside. Fallen alle drei aus, darf eine vollständige Prognose bis zu 3 Stunden alt sein. Die genutzten Anbieter erhalten deinen Standort.",
    ],
    inactive: [
      "With no provider or WeatherImport selected, Wattwerk skips fallbacks and forecast reuse.",
      "Ohne Anbieter oder mit WeatherImport nutzt Wattwerk weder Ersatzanbieter noch frühere Prognosen.",
    ],
    empty: ["No fallback providers selected.", "Keine Ersatzanbieter ausgewählt."],
    primary: ["Already selected as primary", "Bereits als Hauptanbieter gewählt"],
    add: ["Add {name}", "{name} hinzufügen"],
    up: ["Move {name} up", "{name} nach oben"],
    down: ["Move {name} down", "{name} nach unten"],
  },
  option,
  group,
  status: {
    pending: [
      "{n} change not applied | {n} changes not applied",
      "{n} Änderung nicht übernommen | {n} Änderungen nicht übernommen",
    ],
    automatic: ["In effect, saved automatically", "Aktiv, wird automatisch gespeichert"],
    unsaved: ["In effect, not saved", "Aktiv, nicht gespeichert"],
    saved: ["Saved", "Gespeichert"],
    unknown: ["Not known whether saved", "Unklar, ob gespeichert"],
  },
  changes: ["{n} change | {n} changes", "{n} Änderung | {n} Änderungen"],
  changesRegion: ["Changes", "Änderungen"],
  changed: ["Changed", "Geändert"],
  pending: [
    "{n} change not applied yet. | {n} changes not applied yet.",
    "{n} Änderung noch nicht übernommen. | {n} Änderungen noch nicht übernommen.",
  ],
  refused: ["Not applied: {path}: {message}", "Nicht übernommen: {path}: {message}"],
  fixFirst: [
    "Correct {n} value first. | Correct {n} values first.",
    "Korrigiere zuerst {n} Wert. | Korrigiere zuerst {n} Werte.",
  ],
  autosave: [
    "Changes are saved automatically every {n} s.",
    "Änderungen werden alle {n} s automatisch gespeichert.",
  ],
  autosaveOverdue: [
    "Wattwerk has not saved the changes automatically yet. Save writes the file now.",
    "Wattwerk hat die Änderungen noch nicht automatisch gespeichert. „Speichern“ schreibt die Datei jetzt.",
  ],
  notStorable: [
    "The file is saved, but it cannot keep one of the values in effect, for example an empty one. After a restart the default or the value from the environment applies again.",
    "Die Datei ist gespeichert, kann aber einen der geltenden Werte nicht festhalten, zum Beispiel einen leeren. Nach einem Neustart gilt wieder der Standardwert oder der Wert aus der Umgebung.",
  ],
  changedMeanwhile: [
    "The settings changed on the server meanwhile. The page shows the ones in effect now. Check them before you save.",
    "Die Einstellungen wurden inzwischen auf dem Server geändert. Die Seite zeigt die jetzt geltenden. Prüfe sie, bevor du speicherst.",
  ],
  unconfirmed: [
    "Wattwerk did not confirm every change, so nothing was saved. The page shows the settings in effect now. Check them and save again.",
    "Wattwerk hat nicht jede Änderung bestätigt, deshalb wurde nichts gespeichert. Die Seite zeigt die jetzt geltenden Einstellungen. Prüfe sie und speichere noch einmal.",
  ],
  notSaved: [
    "Changes are unsaved. A restart would discard them.",
    "Änderungen sind nicht gespeichert. Ein Neustart verwirft sie.",
  ],
  applyFirst: [
    "Apply or discard the {n} open change first. | Apply or discard the {n} open changes first.",
    "Übernimm oder verwirf zuerst die {n} offene Änderung. | Übernimm oder verwirf zuerst die {n} offenen Änderungen.",
  ],
  discard: ["Discard", "Verwerfen"],
  removalConflict: [
    "{path} changed on the server after you marked it for removal. Review this change before applying.",
    "{path} wurde auf dem Server geändert, nachdem du den Eintrag zum Entfernen vorgemerkt hast. Prüfe die Änderung vor dem Übernehmen.",
  ],
  editConflict: [
    "{path} changed on the server after you edited it. Choose which value to use.",
    "{path} wurde auf dem Server geändert, nachdem du den Wert bearbeitet hast. Wähle, welcher Wert gelten soll.",
  ],
  lock: {
    unread: [
      "The settings could not be read again. Nothing can be changed or saved until then.",
      "Die Einstellungen ließen sich nicht neu lesen. Bis dahin lässt sich nichts ändern oder speichern.",
    ],
    queued: [
      "Wattwerk is still working on a change of the settings. You can change and save them when it is done.",
      "Wattwerk arbeitet noch an einer Änderung der Einstellungen. Du kannst sie ändern und speichern, sobald das fertig ist.",
    ],
  },
  readAgain: [
    "The settings were read again and are the ones in effect now. Check them before you save.",
    "Die Einstellungen wurden neu gelesen und sind die jetzt geltenden. Prüfe sie, bevor du speicherst.",
  ],
  replaced: [
    "Wattwerk did not answer, so it is not known whether all settings were replaced. Check which ones are in effect before you save.",
    "Wattwerk hat nicht geantwortet, deshalb ist unklar, ob alle Einstellungen ersetzt wurden. Prüfe vor dem Speichern, welche jetzt gelten.",
  ],
  keepEdit: ["Keep my change", "Meine Änderung behalten"],
  useServer: ["Use the new value", "Neuen Wert verwenden"],
  refusal: {
    unchecked: [
      "Wattwerk could not check the current value. Your change was not written. Try again later.",
      "Wattwerk konnte den aktuellen Wert nicht prüfen. Deine Änderung wurde nicht geschrieben. Versuch es später noch einmal.",
    ],
    secret: [
      "Wattwerk refused the new value. The reason is not shown, because it can contain the secret.",
      "Wattwerk hat den neuen Wert abgelehnt. Der Grund wird nicht gezeigt, weil er das Geheimnis enthalten kann.",
    ],
    stale: [
      "The value changed on the server meanwhile. Your change was not written.",
      "Der Wert wurde inzwischen auf dem Server geändert. Deine Änderung wurde nicht geschrieben.",
    ],
    unsent: [
      "Wattwerk does not answer. Your change was not written.",
      "Wattwerk antwortet nicht. Deine Änderung wurde nicht geschrieben.",
    ],
    unanswered: [
      "Wattwerk did not confirm the change. It may be in effect. Check the value before you try again.",
      "Wattwerk hat die Änderung nicht bestätigt. Vielleicht gilt sie schon. Prüfe den Wert, bevor du es noch einmal versuchst.",
    ],
  },
  keepEntry: ["Keep {name}", "{name} behalten"],
  confirmRemoval: ["Confirm removal of {name}", "Entfernen von {name} bestätigen"],
  apply: ["Apply", "Übernehmen"],
  applySave: ["Apply and save", "Übernehmen und speichern"],
  save: ["Save", "Speichern"],
  discardTitle: ["Discard changes?", "Änderungen verwerfen?"],
  discardText: [
    "The {n} change you have not applied is lost. | The {n} changes you have not applied are lost.",
    "Die {n} nicht übernommene Änderung geht verloren. | Die {n} nicht übernommenen Änderungen gehen verloren.",
  ],
  leaveTitle: ["Leave the settings?", "Einstellungen verlassen?"],
  leaveText: [
    "You have {n} change that is not applied. Leaving discards it. | You have {n} changes that are not applied. Leaving discards them.",
    "Du hast {n} nicht übernommene Änderung. Beim Verlassen geht sie verloren. | Du hast {n} nicht übernommene Änderungen. Beim Verlassen gehen sie verloren.",
  ],
  leave: ["Discard and leave", "Verwerfen und verlassen"],
  provider: ["Provider", "Anbieter"],
  noProviderSettings: [
    "This provider needs no further settings.",
    "Dieser Anbieter braucht keine weiteren Angaben.",
  ],
  planesUnused: [
    "The selected provider does not use panel data.",
    "Der gewählte Anbieter nutzt keine Moduldaten.",
  ],
  unset: ["Not set", "Nicht gesetzt"],
  none: ["None", "Keine"],
  unused: ["Not used", "Nicht genutzt"],
  more: [
    "{n} more setting | {n} more settings",
    "{n} weitere Einstellung | {n} weitere Einstellungen",
  ],
  dateTime: ["e.g. 2026-12-24T18:00:00+01:00", "z. B. 2026-12-24T18:00:00+01:00"],
  json: ["Value as JSON.", "Wert als JSON."],
  secret: {
    stored: ["Stored, hidden", "Gespeichert, verborgen"],
    empty: ["Not set", "Nicht gesetzt"],
    show: ["Show value", "Wert anzeigen"],
    remove: ["Remove", "Entfernen"],
    kept: [
      "The stored value stays hidden and unchanged. Type a new value to replace it.",
      "Der gespeicherte Wert bleibt verborgen und unverändert. Gib einen neuen Wert ein, um ihn zu ersetzen.",
    ],
    pending: [
      "Your change is not applied yet. Until then the stored value counts.",
      "Deine Änderung ist noch nicht übernommen. Bis dahin gilt der gespeicherte Wert.",
    ],
  },
  entry: {
    list: ["Configured", "Eingerichtet"],
    none: ["None configured.", "Keine eingerichtet."],
    empty: ["No entries.", "Keine Einträge."],
    item: ["Entry {n}", "Eintrag {n}"],
    id: ["New id", "Neue ID"],
    add: ["Add", "Hinzufügen"],
    addItem: ["Add entry", "Eintrag hinzufügen"],
    remove: ["Remove {name}", "{name} entfernen"],
    removeShort: ["Remove", "Entfernen"],
    removeItem: ["Remove entry {n}", "Eintrag {n} entfernen"],
    invalid: [
      "Use letters, digits, dots, slashes, hyphens and underscores only.",
      "Nur Buchstaben, Ziffern, Punkte, Schräg-, Binde- und Unterstriche.",
    ],
    invalidId: [
      "Use letters, digits, hyphens and underscores only.",
      "Nur Buchstaben, Ziffern, Binde- und Unterstriche.",
    ],
    taken: ["This id exists already.", "Diese ID gibt es schon."],
  },
  place: {
    title: ["Find your location", "Standort finden"],
    label: ["Place or postal code", "Ort oder Postleitzahl"],
    example: ["e.g. 10115 or Berlin", "z. B. 10115 oder Berlin"],
    hint: [
      "When you search, your browser sends this text to Open-Meteo. Wattwerk does not store it.",
      "Beim Suchen schickt dein Browser diesen Text an Open-Meteo. Wattwerk speichert ihn nicht.",
    ],
    search: ["Search", "Suchen"],
    searching: ["Searching …", "Suche läuft …"],
    fromHome: ["Ask Home Assistant", "Home Assistant fragen"],
    asking: ["Asking …", "Frage läuft …"],
    results: ["Places found", "Gefundene Orte"],
    use: ["Use", "Verwenden"],
    useNamed: ["Use {name}", "{name} verwenden"],
    used: [
      "Coordinates filled in below. They count once you apply them.",
      "Koordinaten unten eingetragen. Sie gelten, sobald du sie übernimmst.",
    ],
    found: [
      "No places found. Try another name. | {n} place found. | {n} places found.",
      "Keine Orte gefunden. Versuch es mit einem anderen Namen. | {n} Ort gefunden. | {n} Orte gefunden.",
    ],
    unavailable: [
      "The search is not available. Try again or enter the coordinates yourself.",
      "Die Suche ist nicht verfügbar. Versuch es noch einmal oder gib die Koordinaten selbst ein.",
    ],
    homeAccess: [
      "Wattwerk has no access to Home Assistant. Set it up under Connections, or enter the coordinates yourself.",
      "Wattwerk hat keinen Zugriff auf Home Assistant. Richte ihn unter Anbindungen ein oder gib die Koordinaten selbst ein.",
    ],
    homeFailed: [
      "Home Assistant gave no usable location. Try again or enter the coordinates yourself.",
      "Home Assistant liefert keinen brauchbaren Standort. Versuch es noch einmal oder gib die Koordinaten selbst ein.",
    ],
    credit: ["Location data: {0} via {1} (CC BY 4.0)", "Standortdaten: {0} über {1} (CC BY 4.0)"],
  },
  modules: {
    open: ["Calculate from the modules", "Aus den Modulen berechnen"],
    count: ["Number of modules", "Anzahl der Module"],
    watts: ["Power of one module (Wp)", "Leistung eines Moduls (Wp)"],
    use: ["Use", "Übernehmen"],
    usePower: ["Use {power} kWp", "{power} kWp übernehmen"],
  },
  readiness: {
    addonAccess: [
      "Wattwerk runs as an add-on and reaches Home Assistant by itself. Remove the address and the token in {path}.",
      "Wattwerk läuft als Add-on und erreicht Home Assistant von selbst. Entferne Adresse und Token in {path}.",
    ],
    access: [
      "Enter the address of Home Assistant and a token in {path}.",
      "Gib die Adresse von Home Assistant und ein Token in {path} an.",
    ],
    noLocation: ["Enter the location of your home.", "Gib den Standort deines Zuhauses ein."],
    defaultLocation: [
      "The location is still the preset one ({latitude}, {longitude}). Enter that of your home.",
      "Es gilt noch der voreingestellte Standort ({latitude}, {longitude}). Gib den deines Zuhauses ein.",
    ],
    noTimezone: [
      "No time zone is known for this location. Check the coordinates or set the time zone yourself.",
      "Für diesen Standort ist keine Zeitzone bekannt. Prüfe die Koordinaten oder wähle die Zeitzone selbst.",
    ],
    horizon: [
      "The forecasts cover {hours} h, but the plan covers {horizon} h. Planning fails until the forecasts reach at least as far.",
      "Die Prognosen reichen {hours} h weit, der Plan aber {horizon} h. Die Planung schlägt fehl, bis die Prognosen mindestens so weit reichen.",
    ],
    disabled: [
      "Wattwerk plans only on request. Choose “Plan automatically” for regular plans.",
      "Wattwerk plant nur auf Anforderung. Wähle „Automatisch planen“ für regelmäßige Pläne.",
    ],
    noSolar: [
      "Choose a solar forecast. Without solar panels, choose PVForecastImport and import a forecast of zeros.",
      "Wähle eine Solarprognose. Ohne Solaranlage wählst du PVForecastImport und importierst eine Prognose mit Nullen.",
    ],
    planes: [
      "{provider} needs at least one solar panel surface.",
      "{provider} braucht mindestens eine Modulfläche.",
    ],
    planePower: [
      "{provider} needs at least one solar panel surface with a peak power.",
      "{provider} braucht mindestens eine Modulfläche mit Spitzenleistung.",
    ],
    planeFields: [
      "Missing in panel surface {number}: {labels}.",
      "Bei Modulfläche {number} fehlt: {labels}.",
    ],
    adaptiveKey: [
      "The learning solar forecast needs a measurement: one for the whole system, or one for each panel surface.",
      "Die lernende Solarprognose braucht eine Messung: eine für die ganze Anlage oder eine je Modulfläche.",
    ],
    adaptiveDistinct: [
      "Each panel surface and the whole system need a measurement of their own. At least two use the same one.",
      "Jede Modulfläche und die ganze Anlage brauchen eine eigene Messung. Mindestens zwei nutzen dieselbe.",
    ],
    pvnode: [
      "PVForecastPVNode needs a site ID, or a panel surface with peak power, tilt and orientation.",
      "PVForecastPVNode braucht eine Anlagen-ID oder eine Modulfläche mit Spitzenleistung, Neigung und Ausrichtung.",
    ],
    noWeather: ["Choose a weather forecast.", "Wähle eine Wetterprognose."],
    noPrice: ["Choose a source for the grid price.", "Wähle eine Quelle für den Strompreis."],
    noFee: [
      "ElecFeeFixed is chosen, but no fee is entered.",
      "ElecFeeFixed ist gewählt, aber es ist kein Entgelt eingetragen.",
    ],
    noTariff: [
      "Without a feed-in tariff, Wattwerk plans as if exported energy earns nothing. Choose one if you are paid for it.",
      "Ohne Einspeisetarif plant Wattwerk so, als brächte eingespeister Strom nichts ein. Wähle einen, wenn du dafür Geld bekommst.",
    ],
    noLoad: [
      "Choose a forecast for your consumption.",
      "Wähle eine Prognose für deinen Verbrauch.",
    ],
    noDevices: [
      "Add a battery, an electric car or an appliance. Without one there is nothing to plan.",
      "Füge einen Speicher, ein Elektroauto oder ein Haushaltsgerät hinzu. Sonst gibt es nichts zu planen.",
    ],
    deviceSize: [
      "{label} is missing for {device}. Enter it, or choose a profile that includes it.",
      "Bei {device} fehlt: {label}. Trag den Wert ein oder wähle ein Profil, das ihn enthält.",
    ],
    noInverter: [
      "Add an inverter. The plan needs one for solar, battery and grid.",
      "Füge einen Wechselrichter hinzu. Der Plan braucht ihn für Solar, Speicher und Netz.",
    ],
    unknownBattery: [
      "{inverter} refers to the battery {battery}, which does not exist.",
      "{inverter} verweist auf den Speicher {battery}, den es nicht gibt.",
    ],
    noBatteryInverter: [
      "Choose the inverter that {battery} is connected to.",
      "Wähle den Wechselrichter, an dem {battery} angeschlossen ist.",
    ],
    manyInverters: [
      "{battery} is connected to several inverters ({inverters}). Keep only one.",
      "{battery} ist an mehreren Wechselrichtern angeschlossen ({inverters}). Lass nur einen übrig.",
    ],
    noAdapterFor: [
      "No source is known for the charge level of {devices}. Connect a system, unless your own one sends the readings to Wattwerk.",
      "Für den Ladestand von {devices} ist keine Quelle bekannt. Binde ein System an, außer dein eigenes schickt die Messwerte an Wattwerk.",
    ],
    noAdapter: [
      "No source is known for charge levels. Connect a system, unless your own one sends the readings to Wattwerk.",
      "Für Ladestände ist keine Quelle bekannt. Binde ein System an, außer dein eigenes schickt die Messwerte an Wattwerk.",
    ],
    noEntity: [
      "Choose the Home Assistant entity for the charge level of {device} ({key}).",
      "Gib die Home-Assistant-Entität für den Ladestand von {device} an ({key}).",
    ],
    noInstructions: [
      "No entities are set for the instructions. Your automations in Home Assistant get nothing to act on.",
      "Für die Anweisungen sind keine Entitäten angegeben. Deine Automationen in Home Assistant bekommen nichts, worauf sie reagieren können.",
    ],
    notSet: ["{label} is missing ({path}).", "{label} fehlt ({path})."],
    example: [
      "{label} still has the example value ({path}).",
      "{label} hat noch den Beispielwert ({path}).",
    ],
  },
  problem: {
    required: ["Enter a value.", "Gib einen Wert ein."],
    integer: ["Enter a whole number.", "Gib eine ganze Zahl ein."],
    min: ["At least {limit}.", "Mindestens {limit}."],
    max: ["At most {limit}.", "Höchstens {limit}."],
    above: ["More than {limit}.", "Mehr als {limit}."],
    below: ["Less than {limit}.", "Weniger als {limit}."],
    minItems: ["Minimum number of entries is {limit}.", "Mindestanzahl der Einträge ist {limit}."],
    maxItems: ["Maximum number of entries is {limit}.", "Höchstanzahl der Einträge ist {limit}."],
    step: ["Use a multiple of {limit}.", "Ein Vielfaches von {limit} eingeben."],
    minLength: ["At least {limit} characters.", "Mindestens {limit} Zeichen."],
    maxLength: ["At most {limit} characters.", "Höchstens {limit} Zeichen."],
    pattern: ["The format is not valid.", "Das Format ist ungültig."],
    choice: ["Choose one of the options.", "Wähle eine der Möglichkeiten."],
    json: ["This is not valid JSON.", "Das ist kein gültiges JSON."],
  },
  setup: {
    progress: ["Set-up steps", "Schritte der Einrichtung"],
    location: ["Location", "Standort"],
    locationHint: [
      "Enter the position of your home. Solar and weather forecasts are computed for it.",
      "Gib die Lage deines Zuhauses ein. Solar- und Wetterprognosen werden dafür berechnet.",
    ],
    weather: ["Weather", "Wetter"],
    weatherHint: [
      "Choose where the weather forecast comes from. Solar and heating forecasts can use it.",
      "Wähle die Quelle der Wetterprognose. Solar- und Heizprognosen können sie nutzen.",
    ],
    solar: ["Solar", "Solar"],
    solarHint: [
      "Choose where the solar forecast comes from. Most providers need your panels.",
      "Wähle die Quelle der Solarprognose. Die meisten Anbieter brauchen deine Module.",
    ],
    load: ["Consumption", "Verbrauch"],
    loadHint: [
      "Choose how Wattwerk estimates the consumption of your home.",
      "Wähle, wie Wattwerk den Verbrauch deines Haushalts schätzt.",
    ],
    prices: ["Prices", "Preise"],
    pricesHint: [
      "Choose the source of the grid price and of the feed-in tariff.",
      "Wähle die Quelle für Strompreis und Einspeisetarif.",
    ],
    planning: ["Planning", "Planung"],
    planningHint: [
      "Let Wattwerk plan by itself at a fixed interval, or only when you ask.",
      "Lass Wattwerk in festen Abständen selbst planen oder nur auf Anforderung.",
    ],
    missing: ["Needed for planning", "Für die Planung nötig"],
    elsewhere: ["Also still open", "Außerdem noch offen"],
    gap: {
      provider: ["Choose a provider for the {section}.", "Wähle einen Anbieter für {section}."],
      planes: ["Add at least one solar panel surface.", "Füge mindestens eine Modulfläche hinzu."],
    },
    manual: [
      "Without automatic planning, Wattwerk plans only when you start a run.",
      "Ohne automatische Planung plant Wattwerk nur, wenn du eine Planung startest.",
    ],
    back: ["Back", "Zurück"],
    next: ["Apply and continue", "Übernehmen und weiter"],
    finishHint: [
      "The final save includes all pending edits, even those made outside setup.",
      "Beim letzten Schritt werden auch ausstehende Änderungen außerhalb der Einrichtung gespeichert.",
    ],
    finish: ["Apply and save all changes", "Alles übernehmen und speichern"],
    doneTitle: ["Settings saved", "Einstellungen gespeichert"],
    doneOnly: ["Set-up completed", "Einrichtung abgeschlossen"],
    doneText: [
      "Wattwerk has what it needs to plan. The first plan appears on the overview.",
      "Wattwerk hat alles für die Planung. Der erste Plan erscheint in der Übersicht.",
    ],
    doneManual: [
      "Wattwerk has what it needs. It plans only when you start a run.",
      "Wattwerk hat alles Nötige. Es plant nur, wenn du eine Planung startest.",
    ],
    doneUnknown: [
      "Wattwerk could not check whether settings needed for planning are missing.",
      "Wattwerk konnte nicht prüfen, ob für die Planung nötige Angaben fehlen.",
    ],
    openElsewhere: [
      "Not part of this step and not applied yet:",
      "Nicht Teil dieses Schritts und noch nicht übernommen:",
    ],
    unknownMissing: [
      "Wattwerk could not check everything, but some settings needed for planning are still missing.",
      "Wattwerk konnte nicht alles prüfen, aber einige für die Planung nötige Angaben fehlen noch.",
    ],
    unknown: [
      "Wattwerk could not check what is still missing.",
      "Wattwerk konnte nicht prüfen, was noch fehlt.",
    ],
    stillMissing: [
      "Saved. Some settings needed for planning are still missing.",
      "Gespeichert. Einige für die Planung nötige Angaben fehlen noch.",
    ],
    toOverview: ["Go to the overview", "Zur Übersicht"],
  },
  file: {
    title: ["Configuration file", "Konfigurationsdatei"],
    hint: [
      "Save to keep changes. Restart to apply database and storage location changes. History stays in the original folder.",
      "Speichere die Änderungen. Datenbank und Speicherort ändern sich erst nach einem Neustart. Der Verlauf bleibt im bisherigen Ordner.",
    ],
    path: ["File", "Datei"],
  },
  reset: {
    action: ["Reset to file", "Auf Datei zurücksetzen"],
    title: ["Reset to the saved file?", "Auf die gespeicherte Datei zurücksetzen?"],
    text: [
      "All changes that are not saved to the file are discarded.",
      "Alle nicht in der Datei gespeicherten Änderungen werden verworfen.",
    ],
  },
  backups: {
    title: ["Backups", "Sicherungen"],
    hint: [
      "Earlier versions of the configuration file kept next to it.",
      "Frühere Fassungen der Konfigurationsdatei, die daneben liegen.",
    ],
    none: ["No backups found.", "Keine Sicherungen gefunden."],
    meta: ["Backup {id} · version {version}", "Sicherung {id} · Version {version}"],
    revert: ["Restore", "Wiederherstellen"],
    confirmTitle: ["Restore this backup?", "Diese Sicherung wiederherstellen?"],
    confirmText: [
      "The settings of backup {id} replace the current ones. Save afterwards to keep them.",
      "Die Einstellungen der Sicherung {id} ersetzen die aktuellen. Speichere danach, um sie zu behalten.",
    ],
  },
};

type Messages = { [key: string]: string | Messages };

function pick(copy: Copy, index: 0 | 1): Messages {
  return Object.fromEntries(
    Object.entries(copy).map(([key, value]) => [
      key,
      Array.isArray(value) ? (value as Pair)[index] : pick(value as Copy, index),
    ]),
  );
}

export const settingsMessages = { en: pick(settings, 0), de: pick(settings, 1) };
