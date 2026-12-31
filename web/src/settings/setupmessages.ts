/** The texts of the set-up. */
import type { Copy } from "./copy";

export const setupCopy: Copy = {
  progress: ["Set-up steps", "Schritte der Einrichtung"],
  step: {
    found: ["Suggestions", "Vorschläge"],
    location: ["Location and weather", "Standort und Wetter"],
    solar: ["Solar panels", "Solaranlage"],
    devices: ["Devices", "Geräte"],
    prices: ["Electricity price", "Strompreis"],
    load: ["Consumption", "Verbrauch"],
    finish: ["Check and save", "Prüfen und speichern"],
  },
  /** The steps in a row, as short as possible. */
  short: {
    found: ["Suggestions", "Vorschläge"],
    location: ["Location", "Standort"],
    solar: ["Solar", "Solar"],
    devices: ["Devices", "Geräte"],
    prices: ["Price", "Preis"],
    load: ["Consumption", "Verbrauch"],
    finish: ["Save", "Speichern"],
  },
  hint: {
    location: [
      "Sun and weather depend on where you live. Everything else builds on this.",
      "Sonne und Wetter hängen davon ab, wo du wohnst. Alles Weitere baut darauf auf.",
    ],
    solar: [
      "Each side of the roof gets sun at different times. Enter every side on its own, even if all of them share one inverter.",
      "Jede Dachseite bekommt zu anderen Zeiten Sonne. Trag jede Seite einzeln ein, auch wenn alle am selben Wechselrichter hängen.",
    ],
    devices: [
      "What can Wattwerk plan? Begin with the home battery. You can add the rest now or later.",
      "Was kann Wattwerk planen? Fang mit dem Speicher an. Alles andere kannst du jetzt oder später ergänzen.",
    ],
    prices: [
      "With the price of each hour, Wattwerk knows when charging and running devices is cheap.",
      "Mit dem Preis jeder Stunde weiß Wattwerk, wann Laden und Einschalten günstig ist.",
    ],
    load: [
      "Wattwerk has to know roughly how much electricity your home needs and when.",
      "Wattwerk muss ungefähr wissen, wie viel Strom dein Haushalt wann braucht.",
    ],
    finish: [
      "Decide whether Wattwerk plans by itself, look over your answers and save them.",
      "Leg fest, ob Wattwerk von selbst plant, sieh deine Angaben durch und speichere sie.",
    ],
  },
  missing: ["Something is missing here", "Hier fehlt noch etwas"],
  back: ["Back", "Zurück"],
  next: ["Continue", "Weiter"],
  more: ["Add in its own page:", "Auf eigener Seite ergänzen:"],
  plansOnly: [
    "Wattwerk only plans. It does not switch any device by itself: that is up to the automations that you connect to the plan.",
    "Wattwerk plant nur. Es schaltet kein Gerät von selbst: Das machen erst die Automatisierungen, die du mit dem Plan verbindest.",
  ],
  gap: {
    pvforecast: ["The source of the solar forecast", "Die Quelle der Solarprognose"],
    load: ["The source of the consumption forecast", "Die Quelle der Verbrauchsprognose"],
    elecprice: ["Your electricity contract", "Dein Stromvertrag"],
    weather: ["The weather service", "Der Wetterdienst"],
    location: ["The location of your home", "Der Standort deines Zuhauses"],
    planes: ["At least one side of the roof with panels", "Mindestens eine Dachseite mit Modulen"],
    inverter: [
      "An inverter, and for each battery exactly one that is connected to it",
      "Ein Wechselrichter, und für jeden Speicher genau einer, der mit ihm verbunden ist",
    ],
    devices: [
      "A battery, an electric car or a household appliance that Wattwerk can plan",
      "Ein Speicher, ein E-Auto oder ein Haushaltsgerät, das Wattwerk planen kann",
    ],
    meters: ["The meters of your consumption", "Die Zähler für deinen Verbrauch"],
    fees: ["At least one of the fixed fees", "Mindestens eine der festen Gebühren"],
    horizon: [
      "The forecasts end before the plan does. Look further ahead or plan a shorter time.",
      "Die Prognosen enden vor dem Plan. Schau weiter voraus oder plane einen kürzeren Zeitraum.",
    ],
  },
  gaps: ["Still missing", "Es fehlt noch"],
  unknown: [
    "Wattwerk could not check what is still missing.",
    "Wattwerk konnte nicht prüfen, was noch fehlt.",
  ],
  elsewhere: ["Also still open", "Außerdem noch offen"],
  changes: ["Your answers, not saved yet", "Deine Angaben, noch nicht gespeichert"],
  moreChanges: ["Show {n} more", "{n} weitere zeigen"],
  removed: ["Removed", "Entfernt"],
  saveBelow: [
    "Save them with the button at the bottom of the page. Nothing changes until then.",
    "Speichere sie mit dem Knopf unten auf der Seite. Bis dahin ändert sich nichts.",
  ],
  nothingOpen: ["All answers are saved.", "Alle Angaben sind gespeichert."],
  doneText: [
    "Wattwerk has everything it needs to plan. The first plan appears on the overview in a few minutes.",
    "Wattwerk hat alles, was es zum Planen braucht. Der erste Plan erscheint in ein paar Minuten in der Übersicht.",
  ],
  doneManual: [
    "Wattwerk has everything it needs, but makes no plan by itself. Choose “Plan automatically” above to change that.",
    "Wattwerk hat alles Nötige, plant aber nicht von selbst. Wähle oben „Automatisch planen“, um das zu ändern.",
  ],
  doneUnknown: [
    "Wattwerk could not check whether something needed for the plan is missing.",
    "Wattwerk konnte nicht prüfen, ob für den Plan noch etwas fehlt.",
  ],
  stillMissing: [
    "There can be no plan yet, because some answers are missing.",
    "Einen Plan gibt es noch nicht, weil ein paar Angaben fehlen.",
  ],
  toOverview: ["Open overview", "Zur Übersicht"],
  found: {
    title: [
      "What Home Assistant already knows about your home",
      "Das weiß Home Assistant schon über dein Zuhause",
    ],
    titleAlone: ["A good start for most homes", "Ein guter Anfang für die meisten Haushalte"],
    lead: [
      "These are only suggestions. Change them or untick what is wrong. Nothing is saved before you save it at the end.",
      "Das sind nur Vorschläge. Ändere sie oder wähle ab, was nicht stimmt. Gespeichert wird erst, wenn du am Ende speicherst.",
    ],
    loading: ["Looking at your Home Assistant …", "Ich sehe in deinem Home Assistant nach …"],
    failed: [
      "Home Assistant did not answer. You can enter everything yourself or try again.",
      "Home Assistant hat nicht geantwortet. Du kannst alles selbst eintragen oder es noch einmal versuchen.",
    ],
    none: [
      "Home Assistant knows nothing new. Continue with your own answers.",
      "Home Assistant weiß nichts Neues. Mach mit deinen eigenen Angaben weiter.",
    ],
    change: ["Change", "Ändern"],
    changeOf: ["Change: {name}", "Ändern: {name}"],
    close: ["Done", "Fertig"],
    sensor: ["Sensor", "Sensor"],
    sensorOf: ["Sensor for “{name}”", "Sensor für „{name}“"],
    add: ["Add another sensor", "Weiteren Sensor hinzufügen"],
    remove: ["Remove {name}", "{name} entfernen"],
    size: ["Usable size", "Nutzbare Größe"],
    price: ["Price", "Preis"],
    needed: ["You enter this in a later step.", "Das trägst du in einem späteren Schritt ein."],
    certainty: {
      sure: ["Certain", "Sicher"],
      likely: ["Please check", "Bitte prüfen"],
      ask: ["Only a guess", "Nur eine Vermutung"],
      advice: ["Recommended", "Empfohlen"],
    },
    kind: {
      connection: ["Read values from Home Assistant", "Messwerte aus Home Assistant lesen"],
      gridImport: ["Meter for electricity you buy", "Zähler für gekauften Strom"],
      gridExport: ["Meter for electricity you feed in", "Zähler für eingespeisten Strom"],
      solarMeter: ["Meter of the solar panels", "Zähler der Solaranlage"],
      loadMeter: [
        "Meter for the consumption of the whole home",
        "Zähler für den Verbrauch im ganzen Haus",
      ],
      battery: ["Home battery", "Speicher"],
      feedIn: ["Payment for electricity you feed in", "Einspeisevergütung"],
      fixedPrice: ["Fixed electricity price", "Fester Strompreis"],
      tibber: ["Electricity contract with Tibber", "Stromvertrag bei Tibber"],
      weather: ["Weather from Open-Meteo", "Wetter von Open-Meteo"],
      loadProfile: [
        "Estimate the consumption from a typical home",
        "Verbrauch nach einem typischen Haushalt schätzen",
      ],
    },
    why: {
      connection: [
        "Wattwerk may then read the sensors that you choose. It is the basis for the meters below.",
        "Wattwerk darf dann die Sensoren lesen, die du auswählst. Darauf bauen die Zähler unten auf.",
      ],
      gridImport: ["From your energy dashboard.", "Aus deinem Energie-Dashboard."],
      gridExport: ["From your energy dashboard.", "Aus deinem Energie-Dashboard."],
      solarMeter: [
        "From your energy dashboard. Wattwerk compares its solar forecast with it.",
        "Aus deinem Energie-Dashboard. Wattwerk vergleicht damit seine Solarprognose.",
      ],
      loadMeter: [
        "It has to count what the whole home uses, without the battery. We only went by the name.",
        "Er muss zählen, was das ganze Haus verbraucht, ohne den Speicher. Wir sind nur nach dem Namen gegangen.",
      ],
      battery: [
        "Your energy dashboard has a battery. Compare the size with the data sheet. At least 10 % of the charge stays in it. Without an inverter in the settings, one is added for it. You can change both on their pages.",
        "In deinem Energie-Dashboard gibt es einen Speicher. Vergleiche die Größe mit dem Datenblatt. Mindestens 10 % der Ladung bleiben darin. Fehlt in den Einstellungen noch ein Wechselrichter, kommt einer dazu. Beides kannst du auf den Seiten der Geräte ändern.",
      ],
      batteryGuess: [
        "One of your devices looks like a home battery. At least 10 % of the charge stays in it. Without an inverter in the settings, one is added for it. You can change both on their pages.",
        "Eines deiner Geräte sieht nach einem Speicher aus. Mindestens 10 % der Ladung bleiben darin. Fehlt in den Einstellungen noch ein Wechselrichter, kommt einer dazu. Beides kannst du auf den Seiten der Geräte ändern.",
      ],
      feedIn: [
        "This is what your energy dashboard says. Compare it with your last statement.",
        "So steht es in deinem Energie-Dashboard. Vergleiche es mit deiner letzten Abrechnung.",
      ],
      fixedPrice: [
        "This is what your energy dashboard says. Compare it with your contract.",
        "So steht es in deinem Energie-Dashboard. Vergleiche es mit deinem Vertrag.",
      ],
      tibber: [
        "Tibber is set up in Home Assistant. We do not know whether it is your contract, so it is not ticked. You need an access key from Tibber for it.",
        "In Home Assistant ist Tibber eingerichtet. Ob das dein Stromvertrag ist, wissen wir nicht, deshalb ist es nicht angekreuzt. Du brauchst dafür einen Zugangsschlüssel von Tibber.",
      ],
      weather: [
        "Free, without an account and right for most homes. It gets the location of your home.",
        "Kostenlos, ohne Konto und für die meisten Haushalte richtig. Der Dienst bekommt deinen Standort.",
      ],
      loadProfile: [
        "Works at once with your yearly consumption. With a meter for the whole home, Wattwerk also learns your habits.",
        "Klappt sofort mit deinem Jahresverbrauch. Mit einem Zähler für das ganze Haus lernt Wattwerk auch deine Gewohnheiten.",
      ],
    },
    now: ["now {value}", "jetzt {value}"],
    level: ["Charge level: {name}", "Ladestand: {name}"],
    noLevel: [
      "No charge level found. Choose the sensor here or later.",
      "Kein Ladestand gefunden. Wähl den Sensor hier oder später aus.",
    ],
    noSize: ["Size unknown", "Größe unbekannt"],
    noPrice: ["No amount entered", "Kein Betrag eingetragen"],
    sides: {
      title: [
        "How many sides of your roof have panels?",
        "Auf wie vielen Dachseiten liegen deine Module?",
      ],
      why: [
        "Each side gets sun at different times. Wattwerk therefore plans them separately, even behind the same inverter. Walls and a garage count as a side too.",
        "Jede Seite bekommt zu anderen Zeiten Sonne. Darum plant Wattwerk sie getrennt, auch wenn alle am selben Wechselrichter hängen. Auch Fassade und Garage zählen als Seite.",
      ],
      dashboard: [
        "Your energy dashboard shows {n} solar system. It can still be on several sides. | Your energy dashboard shows {n} solar systems.",
        "Dein Energie-Dashboard zeigt {n} Solaranlage. Sie kann trotzdem auf mehreren Seiten liegen. | Dein Energie-Dashboard zeigt {n} Solaranlagen.",
      ],
      inputs: [
        "Your inverter measures {n} input with panels: {names}. | Your inverter measures {n} inputs with panels: {names}. They may be different sides of the roof.",
        "Dein Wechselrichter misst {n} Anschluss mit Modulen: {names}. | Dein Wechselrichter misst {n} Anschlüsse mit Modulen: {names}. Das können verschiedene Dachseiten sein.",
      ],
      battery: [
        "{names} most likely count what goes into and out of the battery, not panels.",
        "{names} zählen vermutlich, was in den Speicher und wieder heraus fließt, keine Module.",
      ],
      count: {
        0: ["No solar panels", "Keine Solaranlage"],
        1: ["One", "Eine"],
        2: ["Two", "Zwei"],
        3: ["Three", "Drei"],
        4: ["Four", "Vier"],
      },
      after: [
        "Home Assistant cannot know direction, tilt and power of the panels. You enter them in a later step.",
        "Richtung, Neigung und Leistung der Module kann Home Assistant nicht wissen. Das trägst du in einem späteren Schritt ein.",
      ],
      afterNone: [
        "Wattwerk then plans without solar power.",
        "Wattwerk plant dann ganz ohne Solarstrom.",
      ],
      later: [
        "Not answered yet. You can also do this in the step “Solar panels”.",
        "Noch nicht beantwortet. Das geht auch im Schritt „Solaranlage“.",
      ],
    },
    take: [
      "Continue without suggestions | Use {n} suggestion and continue | Use {n} suggestions and continue",
      "Ohne Vorschläge weiter | Mit {n} Vorschlag weiter | Mit {n} Vorschlägen weiter",
    ],
    skip: ["Enter everything myself", "Alles selbst eintragen"],
  },
};
