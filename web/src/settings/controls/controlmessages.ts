/** Texts of the controls for times, directions, tables and own data. */
import type { Copy } from "../copy";

/** What is wrong with own data as text. */
export const importProblems: Copy = {
  syntax: [
    "The text cannot be read. Check the quotes, commas and brackets, or start from the example. Decimals need a point.",
    "Der Text ist nicht lesbar. Prüf Anführungszeichen, Kommas und Klammern oder beginne mit dem Beispiel. Dezimalzahlen brauchen einen Punkt.",
  ],
  form: [
    "The text has to start with a name in front of the list, as in the example.",
    "Vor der Liste muss ein Name stehen, wie im Beispiel.",
  ],
  unknown: [
    "None of these names is known here: {names}.",
    "Keiner dieser Namen ist hier bekannt: {names}.",
  ],
  list: [
    "“{name}” needs a list in square brackets.",
    "„{name}“ braucht eine Liste in eckigen Klammern.",
  ],
  values: ["“{name}” may contain only numbers.", "„{name}“ darf nur Zahlen enthalten."],
  lengths: [
    "All lists need the same number of values.",
    "Alle Listen brauchen gleich viele Werte.",
  ],
  empty: ["There are no values in it.", "Darin stehen keine Werte."],
  interval: [
    "The distance has to divide one hour evenly, for example 15 minutes.",
    "Der Abstand muss glatt in eine Stunde passen, zum Beispiel 15 minutes.",
  ],
  start: ["The start is not a date with a time.", "Der Beginn ist kein Datum mit Uhrzeit."],
};
export const control: Copy = {
  clear: ["Clear", "Leeren"],
  remove: ["Remove: {name}", "Entfernen: {name}"],
  zone: ["Local time at your home ({zone}).", "Ortszeit bei dir zu Hause ({zone})."],

  windows: {
    // Sentences
    everyDay: ["Every day", "Täglich"],
    span: ["{from} to {until}", "{from} bis {until}"],
    nextDay: ["{from} to {until} the next day", "{from} bis {until} am nächsten Tag"],
    long: ["from {from} for {length}", "ab {from} für {length}"],
    allDay: ["all day", "ganztags"],
    broken: ["Time not readable: {text}", "Zeit nicht lesbar: {text}"],
    empty: ["from {from}, no end", "ab {from}, ohne Ende"],
    inMonth: ["in {months}", "im {months}"],
    onDate: ["only on {date}", "nur am {date}"],
    otherwise: ["otherwise {value}", "sonst {value}"],
    run: ["Run {n}", "Lauf {n}"],
    count: ["{n} period | {n} periods", "{n} Zeitraum | {n} Zeiträume"],
    noValue: ["no value", "ohne Wert"],
    general: ["general reserve", "allgemeine Reserve"],
    // Editor
    allTimes: ["{name}, at all times", "{name}, zu jeder Zeit"],
    otherTimes: ["{name}, at all other times", "{name}, zu allen anderen Zeiten"],
    split: ["Different at certain times", "Zu bestimmten Zeiten anders"],
    add: ["Add period", "Zeitraum hinzufügen"],
    remove: ["Remove period", "Zeitraum entfernen"],
    edit: ["Change", "Ändern"],
    done: ["Done", "Fertig"],
    earlier: ["Move up", "Nach oben"],
    days: ["On which days", "An welchen Tagen"],
    workdays: ["Monday to Friday", "Montag bis Freitag"],
    weekend: ["Weekend", "Wochenende"],
    wholeDay: ["The whole day", "Den ganzen Tag"],
    from: ["From", "Von"],
    until: ["Until", "Bis"],
    runLabel: ["For which run", "Für welchen Lauf"],
    limits: ["Only in some months or on one date", "Nur in manchen Monaten oder an einem Datum"],
    months: ["In which months", "In welchen Monaten"],
    allYear: ["The whole year", "Das ganze Jahr"],
    date: ["Only on this date", "Nur an diesem Datum"],
    dateHint: [
      "The period then applies once, on this day. Usually empty.",
      "Der Zeitraum gilt dann einmal, an diesem Tag. Meistens leer.",
    ],
    // Notes
    none: ["No period entered.", "Kein Zeitraum eingetragen."],
    first: [
      "Where periods overlap, the upper one counts.",
      "Wo sich Zeiträume überschneiden, gilt der obere.",
    ],
    overruled: [
      "A period above covers part of this one, and its value counts there.",
      "Ein Zeitraum weiter oben deckt einen Teil davon ab. Dort gilt sein Wert.",
    ],
    gap: [
      "No value is entered for {when}. It counts as 0 there.",
      "Für {when} ist kein Wert eingetragen. Dort zählt er als 0.",
    ],
    gapAt: ["{day}, {from} to {until}", "{day}, {from} bis {until}"],
    gapIn: ["{when} in {month}", "{when} im {month}"],
    gapAlways: ["the whole week", "die ganze Woche"],
    fits: [
      "A run has to fit into one period as a whole.",
      "Ein Lauf muss als Ganzes in einen Zeitraum passen.",
    ],
    noEnd: ["Enter until when the period lasts.", "Gib an, bis wann der Zeitraum geht."],
    noRun: [
      "Choose a run. A period without one is ignored.",
      "Wähle einen Lauf. Ohne Lauf zählt der Zeitraum nicht.",
    ],
    night: [
      "It ends on the next day. The day on which it starts counts.",
      "Er endet am nächsten Tag. Es zählt der Tag, an dem er beginnt.",
    ],
    lasts: [
      "Lasts {length}. If you enter an end, that counts instead.",
      "Dauert {length}. Gibst du ein Ende an, gilt stattdessen das.",
    ],
  },

  compass: {
    degrees: ["Degrees", "Grad"],
    hint: [
      "Tap a direction or enter the degrees.",
      "Tippe auf eine Richtung oder gib die Grad ein.",
    ],
    short: {
      N: ["N", "N"],
      NE: ["NE", "NO"],
      E: ["E", "O"],
      SE: ["SE", "SO"],
      S: ["S", "S"],
      SW: ["SW", "SW"],
      W: ["W", "W"],
      NW: ["NW", "NW"],
    },
    N: ["North", "Norden"],
    NNE: ["North-northeast", "Nord-Nordost"],
    NE: ["Northeast", "Nordosten"],
    ENE: ["East-northeast", "Ost-Nordost"],
    E: ["East", "Osten"],
    ESE: ["East-southeast", "Ost-Südost"],
    SE: ["Southeast", "Südosten"],
    SSE: ["South-southeast", "Süd-Südost"],
    S: ["South", "Süden"],
    SSW: ["South-southwest", "Süd-Südwest"],
    SW: ["Southwest", "Südwesten"],
    WSW: ["West-southwest", "West-Südwest"],
    W: ["West", "Westen"],
    WNW: ["West-northwest", "West-Nordwest"],
    NW: ["Northwest", "Nordwesten"],
    NNW: ["North-northwest", "Nord-Nordwest"],
  },
  tilt: {
    presets: ["Usual tilts", "Übliche Neigungen"],
    flat: ["Lying flat", "Flach liegend"],
    slight: ["Slightly tilted", "Leicht geneigt"],
    roof: ["Usual pitched roof", "Übliches Schrägdach"],
    steep: ["Steep roof", "Steiles Dach"],
    wall: ["Upright, as on a wall or railing", "Senkrecht, wie an Wand oder Geländer"],
    pickFlat: ["Flat", "Flach"],
    pickWall: ["Wall", "Wand"],
  },

  horizon: {
    none: ["Free view all around", "Freie Sicht rundum"],
    words: ["up to {height}° in the {direction}", "bis {height}° Richtung {direction}"],
    enter: ["Enter shade", "Schatten eintragen"],
    clear: ["Free view all around", "Freie Sicht rundum"],
    count: ["Number of directions", "Anzahl der Richtungen"],
    countOf: ["{n} directions", "{n} Richtungen"],
    countHint: [
      "More directions are more exact. The heights in between are worked out.",
      "Mehr Richtungen sind genauer. Die Höhen dazwischen werden berechnet.",
    ],
    how: [
      "Stand at the panels and look around. Enter how high a tree, house or hill rises above the horizon: a fist at arm's length is about 10 degrees.",
      "Stell dich zu den Modulen und schau dich um. Gib an, wie hoch ein Baum, ein Haus oder ein Berg über den Horizont ragt: Eine Faust am ausgestreckten Arm sind etwa 10 Grad.",
    ],
    chart: ["Shade by direction", "Schatten nach Richtung"],
    range: ["Enter 0 to 90 degrees.", "Gib 0 bis 90 Grad ein."],
  },

  points: {
    add: ["Add line", "Zeile hinzufügen"],
    line: ["Line {n}", "Zeile {n}"],
    details: ["Name and notes of line {n}", "Name und Notizen zu Zeile {n}"],
    none: ["No values entered.", "Keine Werte eingetragen."],
    count: ["{n} line | {n} lines", "{n} Zeile | {n} Zeilen"],
    range: ["{count}, {low} to {high}", "{count}, {low} bis {high}"],
    chart: ["{y} by {x}", "{y} nach {x}"],
    source: ["Entered by hand", "Von Hand eingetragen"],
    twoPoints: ["Enter at least two lines.", "Trag mindestens zwei Zeilen ein."],
    incomplete: ["Fill in every field.", "Füll alle Felder aus."],
    share: ["The load has to be 0 to 100 %.", "Die Auslastung muss zwischen 0 und 100 % liegen."],
    efficiency: [
      "The efficiency has to be above 0 and at most 100 %.",
      "Der Wirkungsgrad muss über 0 und höchstens bei 100 % liegen.",
    ],
    charge: [
      "The charge has to be above 0 and at most 100 %.",
      "Der Ladestand muss über 0 und höchstens bei 100 % liegen.",
    ],
    price: ["The value cannot be negative.", "Der Wert darf nicht negativ sein."],
    rising: [
      "The value may not rise with the charge: every further step is worth the same or less.",
      "Der Wert darf mit dem Ladestand nicht steigen: Jede weitere Stufe ist gleich viel oder weniger wert.",
    ],
    double: ["Two lines are for the same case.", "Zwei Zeilen gelten für denselben Fall."],
    positive: ["The values have to be above 0.", "Die Werte müssen über 0 liegen."],
  },

  sections: {
    section: ["Section {n}", "Abschnitt {n}"],
    none: ["No sections entered.", "Keine Abschnitte eingetragen."],
    add: ["Add section", "Abschnitt hinzufügen"],
    count: ["{n} sections, {low} to {high}", "{n} Abschnitte, {low} bis {high}"],
    total: ["{length}, {energy}", "{length}, {energy}"],
    chart: ["Power during the run", "Leistung während des Laufs"],
  },
  levels: {
    add: ["Add level", "Stufe hinzufügen"],
    new: ["New level", "Neue Stufe"],
    none: ["No level", "Keine Stufe"],
    fine: ["Every 10 %", "Alle 10 %"],
    coarse: ["Every 25 %", "Alle 25 %"],
    full: ["Only full power", "Nur volle Leistung"],
    preset: ["These levels apply without an entry.", "Ohne Eintrag gelten diese Stufen."],
    quick: ["Quick choice", "Schnellauswahl"],
    summary: ["{n} levels from {low} to {high}", "{n} Stufen von {low} bis {high}"],
    range: ["Enter 0 to 100 %.", "Gib 0 bis 100 % ein."],
    rangeAbove: ["Enter more than 0 and at most 100 %.", "Gib mehr als 0 und höchstens 100 % ein."],
  },
  weights: {
    same: ["As preset", "Wie voreingestellt"],
    changed: ["{n} changed", "{n} geändert"],
    unknown: [
      "Wattwerk does not know this goal. The entry has no effect.",
      "Wattwerk kennt dieses Ziel nicht. Der Eintrag hat keine Wirkung.",
    ],
    invalid: ["Enter a number of at least 0.", "Gib eine Zahl ab 0 ein."],
  },
  lines: {
    none: ["No entry. The presets apply.", "Kein Eintrag. Es gelten die Voreinstellungen."],
    mode: ["Operation mode: {name}", "Betriebsart: {name}"],
  },
  color: {
    pick: ["Choose the color: {name}", "Farbe wählen: {name}"],
    code: ["Color code: {name}", "Farbcode: {name}"],
  },

  other: ["Or enter something else:", "Oder gib etwas anderes ein:"],
  union: {
    unset: ["Not set", "Nicht festgelegt"],
    heat: ["Warming from heat", "Erwärmung durch Wärme"],
    heatHint: [
      "For heat pumps. The heating check gives you these values.",
      "Für Wärmepumpen. Diese Werte liefert die Heizungsprüfung.",
    ],
    electric: ["Warming from electricity", "Erwärmung durch Strom"],
    electricHint: [
      "An older form that the plan cannot use for heat pumps.",
      "Eine ältere Form, die der Plan für Wärmepumpen nicht nutzen kann.",
    ],
    // Shown before a change of the kind drops what was entered.
    drops: [
      "Another choice removes the values below.",
      "Eine andere Auswahl entfernt die Werte darunter.",
    ],
  },
  fan: {
    none: ["Add a fan speed first.", "Leg zuerst eine Lüfterstufe an."],
    unknown: ["{name} (no longer there)", "{name} (nicht mehr vorhanden)"],
  },

  import: {
    what: ["What the text has to contain", "Was im Text stehen muss"],
    whatFile: ["What the file has to contain", "Was in der Datei stehen muss"],
    list: [
      "A list with one value per hour, starting now, for one or more of these names:",
      "Eine Liste mit einem Wert pro Stunde ab jetzt, für einen oder mehrere dieser Namen:",
    ],
    options: [
      "Two more names are possible: “interval” for another distance, such as 15 minutes, and “start_datetime” for another start.",
      "Zwei weitere Namen sind möglich: „interval“ für einen anderen Abstand, etwa 15 minutes, und „start_datetime“ für einen anderen Beginn.",
    ],
    example: ["Insert example", "Beispiel einfügen"],
    exampleFile: ["An example:", "Ein Beispiel:"],
    file: ["Path of the file", "Pfad der Datei"],
    fileHint: [
      "Wattwerk reads the file on its own computer, so its content cannot be checked here.",
      "Wattwerk liest die Datei auf seinem eigenen Rechner. Ihr Inhalt lässt sich hier nicht prüfen.",
    ],
    table: [
      "A table with a time for each line. Wattwerk checks it when it reads it.",
      "Eine Tabelle mit einer Zeit für jede Zeile. Wattwerk prüft sie beim Einlesen.",
    ],
    hourly: ["{n} hourly value | {n} hourly values", "{n} Stundenwert | {n} Stundenwerte"],
    every: [
      "{n} value every {length} | {n} values, one every {length}",
      "{n} Wert je {length} | {n} Werte im Abstand von {length}",
    ],
    now: ["from now on", "ab jetzt"],
    fromStart: ["from {start}", "ab {start}"],
    preview: ["{count} {start}: {range}", "{count} {start}: {range}"],
    range: ["{name} {low} to {high}", "{name} {low} bis {high}"],
    constant: ["{name} always {low}", "{name} immer {low}"],
    missing: ["{n} without a value", "{n} ohne Wert"],
    names: {
      pvforecast_ac_power: ["solar power", "Solarleistung"],
      pvforecast_dc_power: [
        "solar power before the inverter",
        "Solarleistung vor dem Wechselrichter",
      ],
      loadforecast_power_w: ["consumption", "Verbrauch"],
      elecprice_marketprice_wh: ["electricity price", "Strompreis"],
      feed_in_tariff_wh: ["feed-in payment", "Einspeisevergütung"],
      elecfee_consumption_amt_wh: ["fee for buying", "Entgelt beim Bezug"],
      elecfee_consumption_percent_amt: ["surcharge for buying", "Aufschlag beim Bezug"],
      elecfee_feedin_amt_wh: ["deduction from feed-in", "Abzug bei der Einspeisung"],
      elecfee_feedin_percent_amt: [
        "share deducted from feed-in",
        "Anteil, der bei der Einspeisung abgeht",
      ],
      weather_temp_air: ["outside temperature", "Außentemperatur"],
    },
    perWh: ["your currency per watt-hour", "deine Währung pro Wattstunde"],
    problem: importProblems,
  },
};
