// Copy of the settings pages, nested under `settings` by the root messages.

import { pick, type Copy, type Pair } from "./copy";
import { control, importProblems } from "./controls/controlmessages";
import { page } from "./pagemessages";
import { picker } from "./pickermessages";
import type { SectionId } from "./sections";
import { setupCopy } from "./setupmessages";
import { source } from "./sourcemessages";

const section: Record<SectionId, Pair> = {
  setup: ["Set-up", "Einrichtung"],
  location: ["Location", "Standort"],
  solar: ["Solar panels", "Solaranlage"],
  battery: ["Battery", "Speicher"],
  car: ["Car", "Auto"],
  appliances: ["Appliances", "Haushaltsgeräte"],
  inverter: ["Inverter and grid", "Wechselrichter und Netz"],
  heating: ["Heating", "Heizung"],
  presence: ["Presence", "Anwesenheit"],
  prices: ["Prices", "Preise"],
  consumption: ["Consumption", "Verbrauch"],
  planning: ["Planning", "Planung"],
  weather: ["Weather", "Wetter"],
  adapters: ["Connections", "Verbindungen"],
  sensors: ["Meters and sensors", "Zähler und Sensoren"],
  appearance: ["Appearance", "Darstellung"],
  system: ["System", "System"],
  advanced: ["All settings", "Alle Einstellungen"],
  backups: ["Backups", "Sicherungen"],
};

const sectionHint: Record<SectionId, Pair> = {
  setup: [
    "The few answers Wattwerk needs before it can plan for your home.",
    "Die wenigen Angaben, die Wattwerk für die erste Planung braucht.",
  ],
  location: [
    "Where your home is. Solar and weather forecasts use this location.",
    "Wo dein Zuhause liegt. Solar- und Wetterprognosen nutzen diesen Standort.",
  ],
  solar: [
    "Which sides of the roof have panels and where the solar forecast comes from.",
    "Welche Dachseiten Module haben und woher die Solarprognose kommt.",
  ],
  battery: [
    "How large your battery is and how far Wattwerk may use it.",
    "Wie groß dein Speicher ist und wie weit Wattwerk ihn nutzen darf.",
  ],
  car: [
    "How much your car takes and when it has to be charged.",
    "Wie viel dein Auto lädt und wann es voll sein soll.",
  ],
  appliances: [
    "Appliances whose start Wattwerk may shift, like a dishwasher or a washing machine.",
    "Geräte, deren Start Wattwerk verschieben darf, etwa Spül- oder Waschmaschine.",
  ],
  inverter: [
    "The device between panels, battery and house, and the limits of your grid connection.",
    "Das Gerät zwischen Modulen, Speicher und Haus und die Grenzen deines Netzanschlusses.",
  ],
  heating: [
    "Electric heating and the rooms it warms.",
    "Heizungen, die mit Strom laufen, und die Räume, die sie wärmen.",
  ],
  presence: [
    "When somebody is at home, so that the heating can go down in time.",
    "Wann jemand zu Hause ist, damit die Heizung rechtzeitig weniger heizt.",
  ],
  prices: [
    "What electricity costs you and what you get for feeding it in.",
    "Was dich Strom kostet und was du für eingespeisten Strom bekommst.",
  ],
  consumption: [
    "How Wattwerk estimates what your home consumes.",
    "Wie Wattwerk den Verbrauch deines Haushalts schätzt.",
  ],
  planning: [
    "When Wattwerk plans and how far ahead it looks.",
    "Wann Wattwerk plant und wie weit es vorausschaut.",
  ],
  weather: [
    "Where the weather forecast comes from. Only some forecasts and the heating need it.",
    "Woher die Wettervorhersage kommt. Nur manche Prognosen und die Heizung brauchen sie.",
  ],
  adapters: [
    "Systems that send readings to Wattwerk and receive its plan.",
    "Systeme, die Messwerte an Wattwerk senden und den Plan erhalten.",
  ],
  sensors: [
    "Which sensors tell Wattwerk what happens in your home.",
    "Welche Sensoren Wattwerk sagen, was in deinem Zuhause passiert.",
  ],
  appearance: [
    "How your home looks in the energy flow. This never changes your plan.",
    "Wie dein Zuhause im Energiefluss aussieht. Am Plan ändert das nichts.",
  ],
  system: [
    "How the program itself runs: history, log and network. Leave it alone unless you know why.",
    "Wie das Programm selbst läuft: Verlauf, Protokoll und Netzwerk. Ändere hier nur etwas, wenn du weißt, warum.",
  ],
  advanced: [
    "Search for what you want to change. Everything here is also on one of the other pages, the settings of a source as soon as you choose it.",
    "Such nach dem, was du ändern willst. Alles hier steht auch auf einer der anderen Seiten, die Einstellungen einer Quelle, sobald du sie auswählst.",
  ],
  backups: [
    "Earlier versions of your settings to go back to.",
    "Frühere Stände deiner Einstellungen, zu denen du zurückkehren kannst.",
  ],
};

const field: Record<string, Pair> = {
  garage: ["Garage", "Garage"],
  shape: ["House style", "Haustyp"],
  facing: ["Front door faces", "Ausrichtung der Haustür"],
  solar_layout: ["Panel placement", "Modulanordnung"],
  balcony_panels: ["Balcony panels", "Balkonmodule"],
  body: ["Body style", "Karosserie"],
  paint: ["Paint", "Lackfarbe"],
};

const settings: Copy = {
  title: ["Settings", "Einstellungen"],
  subtitle: [
    "Set up your home and how Wattwerk plans for it.",
    "Richte dein Zuhause ein und wie Wattwerk dafür plant.",
  ],
  page,
  source,
  control,
  picker,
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
  partLabel: ["Part of the configuration", "Teil der Konfiguration"],
  field,
  /** By key, or by path with underscores where a key means something else elsewhere. */
  weather: {
    preset: ["Use recommended settings", "Empfehlung übernehmen"],
    presetHint: [
      "Try Open-Meteo, then Bright Sky, then Clear Outside. If all three fail, reuse a complete forecast up to 3 hours old. These providers receive your location when used.",
      "Zuerst Open-Meteo, dann Bright Sky, dann Clear Outside. Fallen alle drei aus, darf eine vollständige Prognose bis zu 3 Stunden alt sein. Die genutzten Anbieter erhalten deinen Standort.",
    ],
    inactive: [
      "Without a source, or with your own weather data, Wattwerk skips fallbacks and forecast reuse.",
      "Ohne Quelle oder mit eigenen Wetterdaten nutzt Wattwerk weder Ersatzanbieter noch frühere Prognosen.",
    ],
    empty: ["No fallback providers selected.", "Keine Ersatzanbieter ausgewählt."],
    primary: ["Already selected as primary", "Bereits als Hauptanbieter gewählt"],
    add: ["Add {name}", "{name} hinzufügen"],
    up: ["Move {name} up", "{name} nach oben"],
    down: ["Move {name} down", "{name} nach unten"],
  },
  status: {
    pending: [
      "{n} change not saved | {n} changes not saved",
      "{n} Änderung nicht gespeichert | {n} Änderungen nicht gespeichert",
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
    "{n} change not saved yet. | {n} changes not saved yet.",
    "{n} Änderung noch nicht gespeichert. | {n} Änderungen noch nicht gespeichert.",
  ],
  refused: ["Not saved: {path}: {message}", "Nicht gespeichert: {path}: {message}"],
  fixFirst: [
    "{n} value is missing or does not fit. | {n} values are missing or do not fit.",
    "{n} Angabe fehlt oder passt nicht. | {n} Angaben fehlen oder passen nicht.",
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
    "Save or discard the {n} open change first. | Save or discard the {n} open changes first.",
    "Speichere oder verwirf zuerst die {n} offene Änderung. | Speichere oder verwirf zuerst die {n} offenen Änderungen.",
  ],
  discard: ["Discard", "Verwerfen"],
  removalConflict: [
    "{path} changed on the server after you marked it for removal. Check it before you save.",
    "{path} wurde auf dem Server geändert, nachdem du den Eintrag zum Entfernen vorgemerkt hast. Prüfe das vor dem Speichern.",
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
  save: ["Save", "Speichern"],
  discardTitle: ["Discard changes?", "Änderungen verwerfen?"],
  discardText: [
    "The {n} change you have not saved is lost. | The {n} changes you have not saved are lost.",
    "Die {n} nicht gespeicherte Änderung geht verloren. | Die {n} nicht gespeicherten Änderungen gehen verloren.",
  ],
  leaveTitle: ["Leave the settings?", "Einstellungen verlassen?"],
  leaveText: [
    "You have {n} change that is not saved. Leaving discards it. | You have {n} changes that are not saved. Leaving discards them.",
    "Du hast {n} nicht gespeicherte Änderung. Beim Verlassen geht sie verloren. | Du hast {n} nicht gespeicherte Änderungen. Beim Verlassen gehen sie verloren.",
  ],
  leave: ["Discard and leave", "Verwerfen und verlassen"],
  unset: ["Not set", "Nicht gesetzt"],
  none: ["None", "Keine"],
  unused: ["Not used", "Nicht genutzt"],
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
      "Your change is not saved yet. Until then the stored value counts.",
      "Deine Änderung ist noch nicht gespeichert. Bis dahin gilt der gespeicherte Wert.",
    ],
  },
  entry: {
    empty: ["No entries.", "Keine Einträge."],
    item: ["Entry {n}", "Eintrag {n}"],
    id: ["New id", "Neue ID"],
    add: ["Add", "Hinzufügen"],
    addItem: ["Add entry", "Eintrag hinzufügen"],
    remove: ["Remove {name}", "{name} entfernen"],
    removeShort: ["Remove", "Entfernen"],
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
      "Coordinates filled in below. They count once you save.",
      "Koordinaten unten eingetragen. Sie gelten, sobald du speicherst.",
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
  readiness: {
    addonAccess: [
      "Wattwerk runs as an add-on and reaches Home Assistant by itself. Remove the address and the access token of Home Assistant.",
      "Wattwerk läuft als Add-on und erreicht Home Assistant von selbst. Entferne Adresse und Zugangsschlüssel von Home Assistant.",
    ],
    access: [
      "Enter the address of Home Assistant and an access token.",
      "Gib die Adresse von Home Assistant und einen Zugangsschlüssel ein.",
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
      "Choose a solar forecast, or say that you have no solar panels.",
      "Wähle eine Solarprognose oder gib an, dass du keine Solaranlage hast.",
    ],
    planes: [
      "Add a side of the roof with panels. “{provider}” needs at least one.",
      "Füge eine Dachseite mit Modulen hinzu. „{provider}“ braucht mindestens eine.",
    ],
    planePower: [
      "Enter the power of your panels for at least one side of the roof.",
      "Trag für mindestens eine Dachseite die Leistung deiner Module ein.",
    ],
    planeFields: [
      "Still missing for roof side {number}: {labels}.",
      "Bei Dachseite {number} fehlt noch: {labels}.",
    ],
    adaptiveKey: [
      "The learning solar forecast needs a measurement: one for the whole system, or one for each side of the roof.",
      "Die lernende Solarprognose braucht eine Messung: eine für die ganze Anlage oder eine je Dachseite.",
    ],
    adaptiveDistinct: [
      "Each side of the roof and the whole system need a sensor of their own. At least two use the same one.",
      "Jede Dachseite und die ganze Anlage brauchen einen eigenen Sensor. Mindestens zwei nutzen denselben.",
    ],
    pvnode: [
      "PVNode needs the ID of your system there, or a side of the roof with power, tilt and direction.",
      "PVNode braucht die ID deiner Anlage dort oder eine Dachseite mit Leistung, Neigung und Richtung.",
    ],
    noWeather: ["Choose a weather forecast.", "Wähle eine Wetterprognose."],
    noPrice: ["Say how you pay for electricity.", "Gib an, wie du deinen Strom bezahlst."],
    noFee: [
      "Enter your fees and taxes for electricity, or choose no fees.",
      "Trag deine Netzentgelte und Steuern ein oder wähle keine Entgelte.",
    ],
    noTariff: [
      "Without a feed-in payment, Wattwerk plans as if exported energy earns nothing. Choose one if you are paid for it.",
      "Ohne Einspeisevergütung plant Wattwerk so, als brächte eingespeister Strom nichts ein. Trag sie ein, wenn du dafür Geld bekommst.",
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
      "Choose the sensor for the charge level of {device}.",
      "Wähle den Sensor für den Ladestand von {device}.",
    ],
    noInstructions: [
      "The plan does not reach Home Assistant yet. Choose where it is written, so that your automations can use it.",
      "Der Plan kommt noch nicht in Home Assistant an. Wähle, wohin er geschrieben wird, damit deine Automatisierungen ihn nutzen können.",
    ],
    notSet: ["Still missing: {label}.", "Es fehlt noch: {label}."],
    example: ["“{label}” still has the example value.", "„{label}“ hat noch den Beispielwert."],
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
    negative: ["Every number has to be at least 0.", "Jede Zahl muss mindestens 0 sein."],
    choice: ["Choose one of the options.", "Wähle eine der Möglichkeiten."],
    order: {
      most: ["Not more than “{other}”.", "Nicht mehr als „{other}“."],
      least: ["Not less than “{other}”.", "Nicht weniger als „{other}“."],
      under: ["Has to be less than “{other}”.", "Muss kleiner sein als „{other}“."],
      over: ["Has to be more than “{other}”.", "Muss größer sein als „{other}“."],
      before: ["Has to be before “{other}”.", "Muss vor „{other}“ liegen."],
      after: ["Has to be after “{other}”.", "Muss nach „{other}“ liegen."],
    },
    together: {
      needed: ["Needed as long as “{other}” is set.", "Nötig, solange „{other}“ gesetzt ist."],
      either: ["Fill in either this or “{other}”.", "Füll entweder das hier oder „{other}“ aus."],
      both: [
        "Leave either this or “{other}” empty.",
        "Lass entweder das hier oder „{other}“ leer.",
      ],
      unused: [
        "Has to stay empty as long as “{other}” is set.",
        "Muss leer bleiben, solange „{other}“ gesetzt ist.",
      ],
      unfit: [
        "Has to stay empty with what is chosen for “{other}”.",
        "Muss leer bleiben, so wie „{other}“ eingestellt ist.",
      ],
      blank: ["Enter a name.", "Gib einen Namen ein."],
      taken: [
        "Another fan speed already has this name.",
        "So heißt schon eine andere Lüfterstufe.",
      ],
      gone: ["Choose one of the fan speeds above.", "Wähle eine der Lüfterstufen von oben."],
    },
    import: importProblems,
    points: control.points,
    json: [
      "The text cannot be read. Check the quotes, commas and brackets. Decimals need a point.",
      "Der Text ist nicht lesbar. Prüf Anführungszeichen, Kommas und Klammern. Dezimalzahlen brauchen einen Punkt.",
    ],
  },
  setup: setupCopy,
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
    confirmDrops: [
      "Your change that is not saved yet is lost. | Your {n} changes that are not saved yet are lost.",
      "Deine noch nicht gespeicherte Änderung geht verloren. | Deine {n} noch nicht gespeicherten Änderungen gehen verloren.",
    ],
  },
};

export const settingsMessages = { en: pick(settings, 0), de: pick(settings, 1) };
