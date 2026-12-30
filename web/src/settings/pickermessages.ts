/** Texts of the pickers: sensors, devices, rooms and types of device. */
import type { Copy } from "./copy";

export const picker: Copy = {
  search: ["Search name, room or device", "Name, Raum oder Gerät suchen"],
  searchIn: ["Search: {name}", "Suchen: {name}"],
  noMatch: ["Nothing found. Try another word.", "Nichts gefunden. Versuch ein anderes Wort."],
  noFit: [
    "Home Assistant has no sensor that fits here.",
    "In Home Assistant gibt es keinen Sensor, der hier passt.",
  ],
  more: ["Show {n} more", "{n} weitere zeigen"],
  others: [
    "{n} other entry does not seem to fit. | {n} other entries do not seem to fit.",
    "{n} anderer Eintrag scheint nicht zu passen. | {n} andere Einträge scheinen nicht zu passen.",
  ],
  showAll: ["Show all anyway", "Trotzdem alle zeigen"],
  onlyFitting: ["Show only fitting ones", "Nur passende zeigen"],
  remove: ["Remove the choice", "Auswahl entfernen"],
  reload: ["Read again from Home Assistant", "Neu aus Home Assistant lesen"],
  now: ["just now", "gerade eben"],
  dashboard: ["In your energy dashboard", "In deinem Energie-Dashboard"],
  gone: [
    "Home Assistant no longer has this entry.",
    "Home Assistant kennt diesen Eintrag nicht mehr.",
  ],
  old: ["Unchanged for a long time", "Lange unverändert"],
  state: {
    unavailable: ["No value now", "Gerade kein Wert"],
    on: ["on", "an"],
    off: ["off", "aus"],
    home: ["at home", "zu Hause"],
    not_home: ["away", "unterwegs"],
  },
  source: {
    loading: [
      "Reading the sensors from Home Assistant. This can take a few seconds.",
      "Die Sensoren werden aus Home Assistant gelesen. Das kann ein paar Sekunden dauern.",
    ],
    none: [
      "Wattwerk is not connected to Home Assistant yet, so there is no list. Set up the connection first, or enter the entity ID. Home Assistant shows it in the settings of the sensor.",
      "Wattwerk ist noch nicht mit Home Assistant verbunden, deshalb gibt es keine Liste. Richte zuerst die Verbindung ein oder gib die Entitäts-ID ein. Home Assistant zeigt sie in den Einstellungen des Sensors.",
    ],
    older: [
      "This version of the server cannot list the sensors. Enter the entity ID. Home Assistant shows it in the settings of the sensor.",
      "Diese Version des Servers kann die Sensoren nicht auflisten. Gib die Entitäts-ID ein. Home Assistant zeigt sie in den Einstellungen des Sensors.",
    ],
    failed: [
      "Home Assistant does not answer right now. Try again, or enter the entity ID. Home Assistant shows it in the settings of the sensor.",
      "Home Assistant antwortet gerade nicht. Versuch es noch einmal oder gib die Entitäts-ID ein. Home Assistant zeigt sie in den Einstellungen des Sensors.",
    ],
    connect: ["Set up the connection", "Verbindung einrichten"],
    retry: ["Try again", "Noch einmal versuchen"],
  },
  entityId: ["Entity ID: {name}", "Entitäts-ID: {name}"],
  addId: ["Add another", "Noch einen hinzufügen"],
  removeId: ["Remove {name}", "{name} entfernen"],
  idForm: [
    "An entity ID looks like this: sensor.electricity_meter.",
    "Eine Entitäts-ID sieht so aus: sensor.stromzaehler.",
  ],

  doubt: {
    words: [
      "“{name}” shows a word at the moment, but a number is needed here. Wattwerk cannot use it like this.",
      "„{name}“ zeigt gerade ein Wort, hier ist aber eine Zahl nötig. So kann Wattwerk nichts damit anfangen.",
    ],
    unit: [
      "“{name}” measures in {unit}. That does not fit here: {wanted} is needed.",
      "„{name}“ misst in {unit}. Das passt hier nicht, nötig ist {wanted}.",
    ],
    unconverted: [
      "“{name}” measures in {unit}, but the readings kept so far are in {wanted} and are not converted. Every value would be wrong.",
      "„{name}“ misst in {unit}, die bisherigen Messwerte sind aber in {wanted} gespeichert und werden nicht umgerechnet. Jeder Wert wäre falsch.",
    ],
    silent: [
      "“{name}” has no value right now. Check in Home Assistant whether the sensor works.",
      "„{name}“ hat gerade keinen Wert. Sieh in Home Assistant nach, ob der Sensor funktioniert.",
    ],
    bare: [
      "“{name}” does not say its unit. Wattwerk then assumes {wanted}.",
      "„{name}“ nennt keine Einheit. Wattwerk geht dann von {wanted} aus.",
    ],
    again: ["Start new readings", "Neue Messreihe beginnen"],
    againHint: [
      "They are converted. Earlier readings stay stored but no longer count here.",
      "Sie wird umgerechnet. Frühere Messwerte bleiben gespeichert, zählen hier aber nicht mehr.",
    ],
  },
  wanted: {
    W: ["power in W or kW", "eine Leistung in W oder kW"],
    kW: ["power in kW", "eine Leistung in kW"],
    kWh: ["a meter total in kWh", "ein Zählerstand in kWh"],
    Wh: ["a meter total in Wh", "ein Zählerstand in Wh"],
    degC: ["a temperature in °C", "eine Temperatur in °C"],
    factor: [
      "a charge level in % (without a unit: a value from 0 to 1)",
      "ein Ladestand in % (ohne Einheit: ein Wert von 0 bis 1)",
    ],
  },
  helper: {
    title: [
      "One step in Home Assistant is needed for “{name}”",
      "Für „{name}“ ist ein Schritt in Home Assistant nötig",
    ],
    text: [
      "It shows a word such as “home” or “on”. Wattwerk needs 1 for yes and 0 for no. In Home Assistant, create a helper of the type “Template” for a sensor and paste this text as its state:",
      "Dort steht ein Wort wie „zu Hause“ oder „an“. Wattwerk braucht 1 für ja und 0 für nein. Lege in Home Assistant einen Helfer vom Typ „Template“ für einen Sensor an und füge diesen Text als Zustand ein:",
    ],
    after: [
      "Then read again from Home Assistant here and choose the new sensor.",
      "Lies danach hier neu aus Home Assistant und wähle den neuen Sensor.",
    ],
  },

  way: {
    label: ["Where does this value come from?", "Woher kommt dieser Wert?"],
    entity: ["A sensor in Home Assistant", "Ein Sensor in Home Assistant"],
    program: ["Another program sends it", "Ein anderes Programm sendet ihn"],
    programHint: [
      "For example Node-RED or a script of your own",
      "Zum Beispiel Node-RED oder ein eigenes Skript",
    ],
  },
  program: {
    name: ["Name the program uses", "Name, den das Programm benutzt"],
    short: ["Name in the program", "Name im Programm"],
    hint: [
      "The program has to send the value under exactly this name.",
      "Das Programm muss den Wert unter genau diesem Namen senden.",
    ],
    fixed: [
      "The program has to send the value under this name:",
      "Das Programm muss den Wert unter diesem Namen senden:",
    ],
    unit: ["As {wanted}.", "Als {wanted}."],
    invalid: [
      "Use letters, digits, dots and hyphens, without spaces, and do not begin with an underscore.",
      "Verwende Buchstaben, Ziffern, Punkte und Bindestriche, keine Leerzeichen, und beginne nicht mit einem Unterstrich.",
    ],
    linked: [
      "At the moment Home Assistant supplies this value: {name}.",
      "Gerade liefert Home Assistant diesen Wert: {name}.",
    ],
    unlink: ["Stop using Home Assistant for it", "Home Assistant dafür nicht mehr nutzen"],
    sends: {
      W: ["power in W", "Leistung in W"],
      kW: ["power in kW", "Leistung in kW"],
      Wh: ["running total in Wh", "fortlaufende Summe in Wh"],
      kWh: ["running total in kWh", "fortlaufende Summe in kWh"],
      degC: ["temperature in °C", "Temperatur in °C"],
      factor: [
        "charge level from 0 to 1, not in percent",
        "Ladestand von 0 bis 1, nicht in Prozent",
      ],
      flag: ["1 for yes and 0 for no", "1 für ja und 0 für nein"],
    },
  },
  shared: [
    "This value is also used here. If you choose another sensor, it changes there too:",
    "Dieser Wert wird auch hier verwendet. Wählst du einen anderen Sensor, ändert er sich dort mit:",
  ],
  guard: [
    "The forecast then learns only while the battery is below {value}. You can change this at “{name}”.",
    "Die Prognose lernt dann nur, solange der Speicher unter {value} ist. Das änderst du bei „{name}“.",
  ],
  words: {
    program: ["Sent by another program", "Ein anderes Programm sendet ihn"],
    none: ["No sensor chosen", "Kein Sensor gewählt"],
    sensors: ["{n} sensor | {n} sensors", "{n} Sensor | {n} Sensoren"],
    missing: ["{name} (no longer set up)", "{name} (nicht mehr eingerichtet)"],
    with: ["{name} ({value})", "{name} ({value})"],
  },

  value: {
    "-soc-factor": ["Charge level", "Ladestand"],
    "-charge-power-w": ["Power while charging", "Leistung beim Laden"],
    "-discharge-power-w": ["Power while discharging", "Leistung beim Entladen"],
    "-temperature-degc": ["Temperature", "Temperatur"],
    "-power-3-phase-sym-w": ["Power of all three phases", "Leistung aller drei Phasen"],
    "-power-l1-w": ["Power of phase 1", "Leistung auf Phase 1"],
    "-power-l2-w": ["Power of phase 2", "Leistung auf Phase 2"],
    "-power-l3-w": ["Power of phase 3", "Leistung auf Phase 3"],
  },
  valueHint: {
    "-soc-factor": [
      "Every plan starts from this value. Without it the plan assumes an empty battery.",
      "Mit diesem Wert beginnt jeder Plan. Ohne ihn geht der Plan von einem leeren Speicher aus.",
    ],
    "-charge-power-w": [
      "Shows in the overview how fast it charges and makes the losses in the plan more exact. If your sensor shows charging and discharging in one value with plus and minus, create two sensors in Home Assistant first, each with positive values only.",
      "Zeigt in der Übersicht, wie schnell geladen wird, und macht die Verluste im Plan genauer. Zeigt dein Sensor Laden und Entladen in einem Wert mit Plus und Minus, lege in Home Assistant zuerst zwei Sensoren an, jeder nur mit positiven Werten.",
    ],
    "-discharge-power-w": [
      "The counterpart to the power while charging, also with positive values only.",
      "Das Gegenstück zur Leistung beim Laden, ebenfalls nur mit positiven Werten.",
    ],
    "-temperature-degc": [
      "Makes the plan more exact when it is very cold or hot. Without it the plan assumes a usual temperature.",
      "Macht den Plan genauer, wenn es sehr kalt oder heiß ist. Ohne Messung rechnet der Plan mit einer üblichen Temperatur.",
    ],
    "-power-3-phase-sym-w": [
      "Is stored but does not change the plan at the moment.",
      "Wird gespeichert, ändert den Plan derzeit aber nicht.",
    ],
    "-power-l1-w": [
      "Is stored but does not change the plan at the moment.",
      "Wird gespeichert, ändert den Plan derzeit aber nicht.",
    ],
    "-power-l2-w": [
      "Is stored but does not change the plan at the moment.",
      "Wird gespeichert, ändert den Plan derzeit aber nicht.",
    ],
    "-power-l3-w": [
      "Is stored but does not change the plan at the moment.",
      "Wird gespeichert, ändert den Plan derzeit aber nicht.",
    ],
  },
  ofDevice: ["Sensors of this device", "Sensoren dieses Geräts"],
  ofDeviceMore: ["More sensors", "Weitere Sensoren"],

  measures: {
    charge: ["Charge levels", "Ladestände"],
    power: ["Power", "Leistungen"],
    temperature: ["Temperatures", "Temperaturen"],
    presence: ["Presence", "Anwesenheit"],
    flag: ["Signals", "Signale"],
    counter: ["Counters and times", "Zähler und Zeiten"],
    energy: ["Meters", "Zähler"],
    flow: ["Power", "Leistungen"],
    any: ["Other readings", "Andere Messwerte"],
  },
  addReading: ["Link another reading", "Weiteren Messwert verknüpfen"],
  addReadingHint: [
    "Only needed for a reading that no setting asks for. You find its name in the instructions that ask you for it.",
    "Nur nötig für einen Messwert, nach dem keine Einstellung fragt. Den Namen nennt dir die Anleitung, die ihn verlangt.",
  ],
  noReadings: [
    "There is nothing to measure yet. The sensors appear here as soon as you add a battery, a car or a room.",
    "Noch gibt es nichts zu messen. Die Sensoren erscheinen hier, sobald du einen Speicher, ein Auto oder einen Raum anlegst.",
  ],
  meters: {
    entities: ["From Home Assistant", "Aus Home Assistant"],
    keys: ["From other programs", "Aus anderen Programmen"],
    keysHint: [
      "Only needed for meters that Node-RED or a script sends. The meters from Home Assistant appear here by themselves.",
      "Nur nötig für Zähler, die Node-RED oder ein Skript sendet. Die Zähler aus Home Assistant erscheinen hier von selbst.",
    ],
    fromHomeAssistant: ["comes from Home Assistant", "kommt aus Home Assistant"],
    leftover: [
      "Is no longer among the meters of Home Assistant. If no program sends it, remove it.",
      "Steht nicht mehr bei den Zählern aus Home Assistant. Wenn ihn kein Programm sendet, entferne ihn.",
    ],
    none: ["None", "Keine"],
  },
  channels: {
    none: [
      "None yet. Wattwerk adds the description by itself when you choose a sensor that needs one.",
      "Noch keine. Wattwerk ergänzt die Beschreibung von selbst, wenn du einen Sensor wählst, der eine braucht.",
    ],
    usedBy: ["Used by: {names}", "Verwendet von: {names}"],
    unused: ["No setting uses it at the moment.", "Zurzeit nutzt ihn keine Einstellung."],
    add: ["Describe another sensor", "Weiteren Sensor beschreiben"],
    words: ["{what} in {unit}", "{what} in {unit}"],
  },
  linkedSettings: {
    none: [
      "No setting is linked. All values are as you entered them.",
      "Keine Einstellung ist verknüpft. Es gilt überall, was du eingetragen hast.",
    ],
    add: [
      "Which setting should Home Assistant decide?",
      "Welche Einstellung soll Home Assistant bestimmen?",
    ],
    unit: [
      "Home Assistant has to supply the number in {unit}. It is not converted.",
      "Home Assistant muss die Zahl in {unit} liefern. Sie wird nicht umgerechnet.",
    ],
    mismatch: [
      "“{name}” shows {unit}, but this setting needs {wanted}. The value would be wrong.",
      "„{name}“ zeigt {unit}, diese Einstellung braucht aber {wanted}. Der Wert wäre falsch.",
    ],
    factor: ["a value from 0 to 1", "einem Wert von 0 bis 1"],
    unknown: [
      "Wattwerk does not know this setting. The link has no effect.",
      "Diese Einstellung kennt Wattwerk nicht. Die Verknüpfung bewirkt nichts.",
    ],
  },
  own: {
    instructions: [
      "Wattwerk creates one sensor in Home Assistant for each device you tick. It shows what the device should do now, for example charge or wait.",
      "Für jedes angekreuzte Gerät legt Wattwerk in Home Assistant einen Sensor an. Er zeigt, was das Gerät jetzt tun soll, zum Beispiel laden oder warten.",
    ],
    results: [
      "Wattwerk creates these sensors in Home Assistant and updates them with every plan.",
      "Wattwerk legt diese Sensoren in Home Assistant an und aktualisiert sie mit jedem Plan.",
    ],
    everyPlan: [
      "Further results appear after the next plan.",
      "Weitere Ergebnisse erscheinen nach dem nächsten Plan.",
    ],
    notPlanned: [
      "Is not set up as a device. The sensor only gets a value if a plan has instructions for it.",
      "Ist nicht als Gerät eingerichtet. Der Sensor bekommt nur dann einen Wert, wenn ein Plan Anweisungen dafür hat.",
    ],
  },

  kind: {
    batteries: ["Battery", "Speicher"],
    electric_vehicles: ["Car", "Auto"],
    home_appliances: ["Appliance", "Haushaltsgerät"],
    inverters: ["Inverter", "Wechselrichter"],
    heat_sources: ["Heating", "Heizung"],
    zones: ["Room", "Raum"],
    areas: ["Presence area", "Anwesenheitsbereich"],
  },
  nothing: {
    batteries: ["You have not added a battery yet.", "Du hast noch keinen Speicher angelegt."],
    electric_vehicles: ["You have not added a car yet.", "Du hast noch kein Auto angelegt."],
    devices: ["You have not added a device yet.", "Du hast noch kein Gerät angelegt."],
    zones: [
      "You have not added a room for heating yet.",
      "Du hast noch keinen Raum für die Heizung angelegt.",
    ],
    areas: [
      "You have not added a presence area yet.",
      "Du hast noch keinen Anwesenheitsbereich angelegt.",
    ],
  },
  goThere: ["Go to “{name}”", "Zu „{name}“"],
  sent: {
    all: ["Everything", "Alles"],
    allHelp: ["Also what you add later.", "Auch, was du später hinzufügst."],
    some: ["Only what I choose", "Nur meine Auswahl"],
    someHelp: ["Fewer sensors in the other program.", "Weniger Sensoren im anderen Programm."],
    nothing: [
      "Nothing is sent for now. Wattwerk cannot remember an empty choice: after its next restart it sends everything again. If you want to send nothing for good, turn MQTT off.",
      "Im Moment wird nichts gesendet. Eine leere Auswahl kann sich Wattwerk aber nicht merken: Nach dem nächsten Neustart sendet es wieder alles. Willst du dauerhaft nichts senden, schalte MQTT aus.",
    ],
    none: ["Nothing", "Nichts"],
    count: ["{n} chosen", "{n} ausgewählt"],
  },
  noneOfThem: ["None", "Keine Auswahl"],
  noLonger: ["No longer set up", "Nicht mehr eingerichtet"],

  profile: {
    own: ["Your own data file on the server", "Deine eigene Datei auf dem Server"],
    unknown: [
      "Wattwerk has no description of this type.",
      "Zu dieser Art gibt es in Wattwerk keine Beschreibung.",
    ],
    fills: ["What applies to this device", "Was für dieses Gerät gilt"],
    fillsHint: [
      "The type supplies every value you have not entered yourself. What you enter wins.",
      "Die Art liefert jeden Wert, den du nicht selbst eingetragen hast. Dein Eintrag hat Vorrang.",
    ],
    yours: ["entered by you", "von dir eingetragen"],
    fromType: ["from the type", "von der Art"],
    afterSaving: ["known after saving", "nach dem Speichern bekannt"],
  },
};
