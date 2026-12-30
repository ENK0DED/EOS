/** Texts of the sources, the electricity contract, the roof and the devices. */
import type { Copy } from "./copy";

export const source: Copy = {
  none: ["Nothing chosen yet", "Noch nichts gewählt"],
  noneNeeded: [
    "Wattwerk cannot plan without this.",
    "Ohne diese Angabe kann Wattwerk nicht planen.",
  ],
  off: ["Not used", "Wird nicht genutzt"],
  offHint: ["The plan works without it.", "Der Plan funktioniert auch ohne."],
  all: ["Show all sources", "Alle Quellen zeigen"],
  change: ["Choose another source", "Andere Quelle wählen"],
  choose: ["Choose a source", "Quelle wählen"],
  close: ["Keep it as it is", "So lassen"],
  more: ["More sources ({n})", "Weitere Quellen ({n})"],
  use: ["Use this source", "Diese Quelle nehmen"],
  useNamed: ["Use “{name}”", "„{name}“ nehmen"],
  useNone: ["Use no source", "Keine Quelle nehmen"],
  better: ["We recommend “{name}” for your home.", "Für dein Zuhause empfehlen wir „{name}“."],
  details: ["What it needs and passes on", "Was sie braucht und weitergibt"],
  stays: [
    "What you entered for another source stays stored.",
    "Was du bei einer anderen Quelle eingetragen hast, bleibt gespeichert.",
  ],
  unknown: [
    "This source is new. This page has no explanation for it yet.",
    "Diese Quelle ist neu. Hier gibt es noch keine Erklärung dazu.",
  ],
  facts: {
    for: ["Suits", "Passt für"],
    needs: ["Needs", "Braucht"],
    account: ["Account", "Konto"],
    location: ["Your location", "Dein Standort"],
    countries: ["Where it works", "Wo es geht"],
    technical: ["Technical name", "Technischer Name"],
  },
  account: {
    none: ["None needed", "Nicht nötig"],
    optional: ["Possible, not needed", "Möglich, nicht nötig"],
    required: ["Needed", "Nötig"],
  },
  offline: ["Works without the internet", "Geht ohne Internet"],
  shared: [
    "Reads the details you enter for “{name}” above.",
    "Nutzt die Angaben, die du oben bei „{name}“ machst.",
  ],
  alsoReads: [
    "It also reads: {names}. You set this under “{page}”.",
    "Liest außerdem: {names}. Das stellst du unter „{page}“ ein.",
  ],
  forAll: ["For every source", "Für jede Quelle"],

  contract: {
    title: ["How do you pay for electricity?", "Was für einen Stromvertrag hast du?"],
    fixed: ["Fixed price", "Fester Preis"],
    fixedHelp: [
      "Every kilowatt-hour costs the same, or there is one price for day and one for night. Most homes have this.",
      "Jede Kilowattstunde kostet immer gleich viel, oder es gibt einen Preis für den Tag und einen für die Nacht. Das haben die meisten Haushalte.",
    ],
    tibber: ["Tibber", "Tibber"],
    tibberHelp: [
      "The price changes over the day. Wattwerk reads it with your Tibber access. Fees and taxes are already in it.",
      "Der Preis wechselt über den Tag. Wattwerk liest ihn mit deinem Tibber-Zugang. Gebühren und Steuern sind schon enthalten.",
    ],
    dynamic: ["Another tariff with changing prices", "Anderer Tarif mit wechselnden Preisen"],
    dynamicHelp: [
      "You pay the exchange price plus fixed fees. The exchange price comes from the internet for free.",
      "Du zahlst den Börsenpreis plus feste Gebühren. Der Börsenpreis kommt kostenlos aus dem Netz.",
    ],
    unknown: ["I do not know", "Weiß ich nicht"],
    unknownHelp: [
      "We show you how to find out. Nothing changes.",
      "Wir zeigen dir, woran du es erkennst. Es ändert sich nichts.",
    ],
    howToTell: [
      "Look at your last bill. If it shows only one price per kilowatt-hour, or one for day and one for night, you have a fixed price. If it shows a different price every month or hour and mentions the exchange (EPEX Spot), your prices change.",
      "Schau auf deine letzte Rechnung. Steht dort nur ein Preis je Kilowattstunde, oder einer für den Tag und einer für die Nacht, hast du einen festen Preis. Steht dort jeden Monat oder jede Stunde ein anderer Preis und ist von der Börse (EPEX Spot) die Rede, wechseln deine Preise.",
    ],
    where: ["Where do you live?", "Wo wohnst du?"],
    germany: ["Germany or Luxembourg", "Deutschland oder Luxemburg"],
    germanyHelp: [
      "Exchange price of the common price region. For the days without a price yet, Wattwerk estimates it from the weather.",
      "Börsenpreis der gemeinsamen Preisregion. Für Tage ohne Preis schätzt Wattwerk ihn aus dem Wetter.",
    ],
    other: ["Another country in Europe", "Anderes Land in Europa"],
    otherHelp: [
      "For example Austria, Switzerland, the Netherlands or Denmark. You choose your price region below.",
      "Zum Beispiel Österreich, die Schweiz, die Niederlande oder Dänemark. Deine Preisregion wählst du danach.",
    ],
    checkRegion: [
      "The price region is still Germany and Luxembourg. If you live elsewhere, choose yours below.",
      "Als Preisregion gilt noch Deutschland und Luxemburg. Wohnst du woanders, wähle unten deine.",
    ],
    own: [
      "Wattwerk takes the price from data of your own. If you choose a contract here, it takes it from there instead.",
      "Wattwerk nimmt den Preis aus eigenen Daten. Wählst du hier einen Vertrag, nimmt es ihn von dort.",
    ],
    gross: [
      "Enter the price with all taxes and fees, but without the monthly base fee. That is the gross price per kilowatt-hour on your bill.",
      "Trage den Preis mit allen Steuern und Gebühren ein, aber ohne den monatlichen Grundpreis. Auf der Rechnung heißt er Bruttopreis oder Arbeitspreis brutto.",
    ],
  },
  fees: {
    included: [
      "Your price already contains fees and taxes. There is nothing to enter here.",
      "In deinem Preis sind Gebühren und Steuern schon enthalten. Hier musst du nichts eintragen.",
    ],
    twice: [
      "Fees count twice. Your price already contains them, but Wattwerk adds the ones entered under “{name}” on top. The plan then sees prices that are too high.",
      "Die Gebühren zählen doppelt. Sie stecken schon in deinem Preis, Wattwerk rechnet die Angaben unter „{name}“ aber noch dazu. Der Plan sieht dann zu hohe Preise.",
    ],
    remove: ["Stop adding fees", "Gebühren nicht mehr dazurechnen"],
    net: [
      "Enter the fees without VAT (net): grid fee, electricity tax, levies and the margin of your supplier together. The VAT follows as a percentage and counts on the exchange price and on the fees.",
      "Trage die Gebühren ohne Mehrwertsteuer ein (netto): Netzentgelt, Stromsteuer, Umlagen und den Aufschlag deines Anbieters zusammen. Die Mehrwertsteuer kommt als Prozentwert dazu und zählt auf Börsenpreis und Gebühren.",
    ],
  },
  bill: {
    title: ["What you pay", "So viel zahlst du"],
    exchange: ["Exchange price (example)", "Börsenpreis (Beispiel)"],
    fees: ["Fees without tax", "Gebühren ohne Steuer"],
    percent: ["Percentage on top, such as VAT", "Prozente obendrauf, etwa Mehrwertsteuer"],
    total: ["You pay per kilowatt-hour", "Du zahlst je Kilowattstunde"],
    compare: [
      "Compare the result with your bill. If it does not fit, the fees are wrong.",
      "Vergleiche das Ergebnis mit deiner Rechnung. Passt es nicht, stimmen die Gebühren nicht.",
    ],
    varies: [
      "Your fees depend on the day, so there is no single example.",
      "Deine Gebühren hängen vom Tag ab, deshalb gibt es hier kein einzelnes Beispiel.",
    ],
  },
  range: ["{from} to {to}", "{from} bis {to}"],
  feedIn: {
    title: [
      "What do you get for electricity you feed into the grid?",
      "Was bekommst du für Strom, den du ins Netz einspeist?",
    ],
    fixed: ["A fixed payment", "Eine feste Vergütung"],
    fixedHelp: [
      "The same amount for every kilowatt-hour. In Germany the grid operator pays it for 20 years under the EEG law. The amount is on its statement.",
      "Für jede Kilowattstunde gleich viel. In Deutschland zahlt sie der Netzbetreiber nach dem EEG 20 Jahre lang. Der Betrag steht auf seiner Abrechnung.",
    ],
    exchange: ["The exchange price", "Den Börsenpreis"],
    exchangeHelp: [
      "Only with a contract for direct marketing. The plan may then also sell electricity from the battery when prices are high.",
      "Nur mit einem Vertrag zur Direktvermarktung. Der Plan darf dann bei hohen Preisen auch Strom aus dem Speicher verkaufen.",
    ],
    none: ["Nothing", "Nichts"],
    noneHelp: [
      "You have no solar panels, or you get no money for it. The plan then counts what you feed in as worth nothing.",
      "Du hast keine Solaranlage oder bekommst kein Geld dafür. Der Plan rechnet dann mit null für alles, was du einspeist.",
    ],
    own: [
      "Wattwerk takes the payment from data of your own. If you choose an answer here, it takes it from there instead.",
      "Wattwerk nimmt die Vergütung aus eigenen Daten. Wählst du hier eine Antwort, nimmt es sie von dort.",
    ],
  },
  tariff: {
    title: ["Does the same value count all day?", "Gilt den ganzen Tag derselbe Wert?"],
    allDay: ["Yes, always the same", "Ja, immer gleich"],
    byTime: ["No, it depends on the time", "Nein, je nach Uhrzeit"],
    byTimeHelp: [
      "For example a day and a night price. The first period that fits counts.",
      "Zum Beispiel ein Tag- und ein Nachtpreis (HT und NT). Es zählt der erste Zeitraum, der passt.",
    ],
    replaces: [
      "If you enter one value, it replaces the {n} periods.",
      "Trägst du einen Wert ein, ersetzt er die {n} Zeiträume.",
    ],
    always: ["{value}, all day", "{value}, den ganzen Tag"],
    periods: ["{value}, by time of day", "{value}, je nach Uhrzeit"],
  },

  panels: {
    none: ["No solar panels", "Keine Solaranlage"],
    zeros: ["No solar power for {n} hours", "Kein Solarstrom für {n} Stunden"],
    title: ["Do you have solar panels?", "Hast du eine Solaranlage?"],
    yes: ["Yes", "Ja"],
    yesHelp: [
      "On the roof, the garage or the balcony. Wattwerk forecasts how much electricity they deliver.",
      "Auf dem Dach, der Garage oder am Balkon. Wattwerk sagt voraus, wie viel Strom sie liefert.",
    ],
    no: ["No, I have no solar panels", "Nein, ich habe keine Solaranlage"],
    noHelp: ["Wattwerk then plans without solar power.", "Wattwerk plant dann ohne Solarstrom."],
    done: [
      "Wattwerk plans without solar power and counts with zero for each of the next {n} hours. If you later forecast further ahead, this follows by itself.",
      "Wattwerk plant ohne Solarstrom und rechnet für jede der nächsten {n} Stunden mit null. Wenn du später weiter vorausschaust, passt sich das von selbst an.",
    ],
    feedIn: [
      "You can leave the payment for feeding in under “{page}” at “{answer}”.",
      "Die Vergütung fürs Einspeisen kann unter „{page}“ auf „{answer}“ stehen.",
    ],
    short: [
      "The zeros only cover {n} hours, but the forecast has to cover {hours}. Planning would fail.",
      "Die Nullen reichen nur für {n} Stunden, die Vorhersage muss aber {hours} Stunden abdecken. Die Planung würde scheitern.",
    ],
    extend: ["Extend to {hours} hours", "Auf {hours} Stunden verlängern"],
    sidesStay: [
      "The roof side you entered stays stored, but does not count. | The {n} roof sides you entered stay stored, but do not count.",
      "Die eingetragene Dachseite bleibt gespeichert, zählt aber nicht. | Die {n} eingetragenen Dachseiten bleiben gespeichert, zählen aber nicht.",
    ],
    replaces: [
      "“No” replaces the forecast data you imported yourself.",
      "„Nein“ ersetzt die Prognosedaten, die du selbst eingetragen hast.",
    ],
    hours: [
      "You have no solar panels. The forecast without solar power is adjusted to this number of hours by itself.",
      "Du hast keine Solaranlage. Die Vorhersage ohne Solarstrom passt sich von selbst an diese Stundenzahl an.",
    ],
  },
  roof: {
    hint: [
      "One entry for each side of the roof. Ten degrees off hardly matter, the right direction does.",
      "Eine Angabe je Dachseite. Zehn Grad daneben machen fast nichts aus, die richtige Himmelsrichtung schon.",
    ],
    strings: [
      "Panels on two sides are two entries, even if they share one inverter and Home Assistant shows one value for both.",
      "Module auf zwei Seiten sind zwei Einträge, auch wenn sie an einem Wechselrichter hängen und Home Assistant nur einen gemeinsamen Wert zeigt.",
    ],
    unused: [
      "“{name}” does not read these entries. They stay stored for the case that you choose another source.",
      "„{name}“ liest diese Angaben nicht. Sie bleiben gespeichert, falls du eine andere Quelle wählst.",
    ],
    empty: ["No roof side entered yet.", "Noch keine Dachseite eingetragen."],
    add: ["Add roof side", "Dachseite hinzufügen"],
    copy: ["Copy", "Kopieren"],
    copyNamed: ["Copy {name}", "{name} kopieren"],
    copyOf: ["{name} (copy)", "{name} (Kopie)"],
    edit: ["Edit {name}", "{name} bearbeiten"],
    facing: ["Roof side facing {direction}", "Dachseite nach {direction}"],
    side: ["Roof side {n}", "Dachseite {n}"],
    total: ["{sides}, together {power}", "{sides}, zusammen {power}"],
    sides: ["{n} roof side | {n} roof sides", "{n} Dachseite | {n} Dachseiten"],
    limit: ["inverter {power}", "Wechselrichter {power}"],
    incomplete: ["Please complete", "Bitte ergänzen"],
    needsAngles: [
      "Direction and tilt are needed before you can save.",
      "Himmelsrichtung und Neigung brauchst du, bevor du speichern kannst.",
    ],
    direction: {
      0: ["north", "Norden"],
      1: ["north-east", "Nordosten"],
      2: ["east", "Osten"],
      3: ["south-east", "Südosten"],
      4: ["south", "Süden"],
      5: ["south-west", "Südwesten"],
      6: ["west", "Westen"],
      7: ["north-west", "Nordwesten"],
    },
  },
  power: {
    how: ["How do you want to enter the power?", "Wie willst du die Leistung angeben?"],
    total: ["In kilowatts", "In Kilowatt"],
    modules: ["Number of panels", "Anzahl der Module"],
    count: ["How many panels?", "Wie viele Module?"],
    watts: ["Power of one panel", "Leistung eines Moduls"],
    where: [
      "The power of one panel is on the invoice or in the data sheet.",
      "Die Leistung eines Moduls steht auf der Rechnung oder im Datenblatt.",
    ],
    result: ["Together {power}", "Zusammen {power}"],
  },

  kinds: {
    battery: {
      none: ["No battery yet.", "Noch kein Speicher."],
      one: ["Battery", "Speicher"],
      add: ["Add battery", "Speicher hinzufügen"],
      example: ["For example basement battery", "Zum Beispiel Kellerspeicher"],
    },
    car: {
      none: ["No car yet.", "Noch kein Auto."],
      one: ["Car", "Auto"],
      add: ["Add car", "Auto hinzufügen"],
      example: ["For example family car", "Zum Beispiel Familienauto"],
    },
    appliance: {
      none: ["No appliance yet.", "Noch kein Haushaltsgerät."],
      one: ["Appliance", "Haushaltsgerät"],
      add: ["Add appliance", "Haushaltsgerät hinzufügen"],
      example: ["For example dishwasher", "Zum Beispiel Spülmaschine"],
    },
    inverter: {
      none: ["No inverter yet.", "Noch kein Wechselrichter."],
      one: ["Inverter", "Wechselrichter"],
      add: ["Add inverter", "Wechselrichter hinzufügen"],
      example: ["For example inverter in the garage", "Zum Beispiel Wechselrichter Garage"],
    },
    heater: {
      none: ["No heat pump yet.", "Noch keine Wärmepumpe."],
      one: ["Heating", "Heizung"],
      add: ["Add heat pump", "Wärmepumpe hinzufügen"],
      example: ["For example heat pump living room", "Zum Beispiel Wärmepumpe Wohnzimmer"],
    },
    heatPump: { one: ["Heat pump", "Wärmepumpe"] },
    room: {
      none: ["No room yet.", "Noch kein Raum."],
      one: ["Room", "Raum"],
      add: ["Add room", "Raum hinzufügen"],
      example: ["For example living room", "Zum Beispiel Wohnzimmer"],
    },
    area: {
      none: ["No area yet.", "Noch kein Bereich."],
      one: ["Area", "Bereich"],
      add: ["Add area", "Bereich hinzufügen"],
      example: ["For example ground floor", "Zum Beispiel Erdgeschoss"],
    },
  },
  entry: {
    name: ["Name", "Name"],
    nameNew: ["What do you call it?", "Wie nennst du es?"],
    nameHint: [
      "Any name you like, up to {n} characters.",
      "Ein Name deiner Wahl, bis zu {n} Zeichen.",
    ],
    idWill: ["The short ID will be", "Die Kurz-ID wird"],
    id: ["Short ID", "Kurz-ID"],
    idWhy: [
      "The short ID stays the same for good. Measurements, Home Assistant and MQTT find the device by it. You can change the name at any time.",
      "Die Kurz-ID bleibt für immer gleich. Messwerte, Home Assistant und MQTT finden das Gerät darüber. Den Namen kannst du jederzeit ändern.",
    ],
    create: ["Add", "Hinzufügen"],
    cancel: ["Cancel", "Abbrechen"],
    rename: ["Rename", "Umbenennen"],
    renameNamed: ["Rename {name}", "{name} umbenennen"],
    done: ["Done", "Fertig"],
    fresh: ["New, not saved yet", "Neu, noch nicht gespeichert"],
    first: ["First the most important", "Zuerst das Wichtigste"],
    noInverter: [
      "No inverter is connected to this battery. Wattwerk can only plan with it once there is one.",
      "Mit diesem Speicher ist kein Wechselrichter verbunden. Erst dann kann Wattwerk mit ihm planen.",
    ],
    connect: ["Connect to {name}", "Mit {name} verbinden"],
    newInverter: ["Create an inverter for it", "Wechselrichter dafür anlegen"],
    newInverterHint: [
      "Its power is entered under “{page}”.",
      "Seine Leistung trägst du unter „{page}“ ein.",
    ],
    removeTitle: ["Remove {name}?", "{name} entfernen?"],
    removeText: [
      "All its settings go too. Nothing is final until you save.",
      "Alle Einstellungen dazu gehen mit. Endgültig ist das erst, wenn du speicherst.",
    ],
    usedBy: ["It is still in use:", "Es wird noch gebraucht:"],
    letsGo: ["These connections are removed as well.", "Diese Verbindungen werden mit entfernt."],
    remove: ["Remove", "Entfernen"],
  },
  uses: {
    inverter: ["{name} loses its battery", "{name} verliert seinen Speicher"],
    heater: ["{name} no longer heats this room", "{name} heizt diesen Raum nicht mehr"],
    room: [
      "{name} no longer follows this presence",
      "{name} richtet sich nicht mehr nach dieser Anwesenheit",
    ],
    absence: [
      "planned absences no longer include this area",
      "geplante Abwesenheiten gelten nicht mehr für diesen Bereich",
    ],
    absenceGone: [
      "planned absences for this area only are deleted",
      "geplante Abwesenheiten nur für diesen Bereich werden gelöscht",
    ],
    tracking: [
      "the heating trial has no room any more",
      "der Probebetrieb der Heizung hat keinen Raum mehr",
    ],
    sensors: [
      "its sensors in Home Assistant are disconnected",
      "seine Sensoren aus Home Assistant werden getrennt",
    ],
    instructions: [
      "Home Assistant gets no instructions for it any more",
      "Home Assistant bekommt keine Anweisungen mehr dafür",
    ],
    mqtt: ["it is no longer sent over MQTT", "es wird nicht mehr über MQTT gesendet"],
    drawing: ["it leaves the picture of your home", "es verschwindet aus dem Bild deines Zuhauses"],
  },
};
