/**
 * Every element of the pages that is no shared component yet.
 *
 * `from` names a sample or a hidden page in the gallery, `select` the element in it.
 */
export interface OneOff {
  name: string;
  /** Path below `src` of the file that owns the look. */
  file: string;
  from: string;
  select: string;
  /** Show on the green device card, where the colors belong. */
  onFeature?: boolean;
  note?: string;
}

export interface Group {
  title: string;
  /** What these elements have in common. */
  look: string;
  items: readonly OneOff[];
}

const devices = "devices/Devices.vue";
const detail = "devices/DeviceDetail.vue";
const overview = "components/Overview.vue";
const evidence = "models/ModelEvidence.vue";
const system = "components/System.vue";
const wizard = "settings/SetupWizard.vue";
const backups = "settings/BackupsPanel.vue";

export const groups: readonly Group[] = [
  {
    title: "Page titles",
    look: "Each page lays out its title, intro and action on its own.",
    items: [
      { name: "Title with date", file: overview, from: "overview", select: ".page-title" },
      { name: "Title with intro", file: devices, from: "devices", select: ".top" },
      {
        name: "Title with intro and badge",
        file: "settings/Settings.vue",
        from: "settings",
        select: ".page-title",
      },
      { name: "Title with button", file: system, from: "system", select: ".page-title" },
      {
        name: "Title with large button",
        file: "components/ForecastPage.vue",
        from: "forecast page",
        select: ".page-title",
      },
      {
        name: "Title with button",
        file: "models/Models.vue",
        from: "models page",
        select: ".page-title",
      },
    ],
  },
  {
    title: "Headings",
    look: "Headings below the page title with a local size or weight.",
    items: [
      { name: "Panel heading", file: "style.css", from: "overview", select: ".agenda h2" },
      { name: "Heading with icon", file: system, from: "system", select: ".sections h2" },
      {
        name: "Device name",
        file: "devices/DeviceNow.vue",
        from: "battery",
        select: ".head h2",
        onFeature: true,
      },
      {
        name: "Device mode",
        file: "devices/DeviceNow.vue",
        from: "battery",
        select: ".window strong",
        onFeature: true,
      },
      {
        name: "Settings section",
        file: "settings/Settings.vue",
        from: "settings",
        select: ".section-title",
      },
      { name: "List group", file: devices, from: "devices", select: ".list h2" },
      { name: "Tracks", file: "components/ForecastTracks.vue", from: "forecast", select: "h3" },
      { name: "Room", file: "devices/DeviceRooms.vue", from: "heat", select: ".room h3" },
      { name: "Evidence column", file: evidence, from: "model learning", select: ".details h3" },
      {
        name: "Accuracy history",
        file: "models/PvAccuracy.vue",
        from: "model ready",
        select: "#pv-accuracy",
      },
      {
        name: "Field group",
        file: "settings/SettingRows.vue",
        from: "part battery, fine tuning open",
        select: ".folded h4",
      },
    ],
  },
  {
    title: "Links that act as buttons",
    look: "Text links with an icon. None of them uses the link variant of Button.",
    items: [
      { name: "Edit settings", file: detail, from: "battery", select: ".edit" },
      { name: "Edit room", file: "devices/DeviceRooms.vue", from: "heat", select: ".room .edit" },
      { name: "Open settings", file: devices, from: "devices empty", select: ".edit" },
      {
        name: "Edit one fact",
        file: "devices/DeviceFacts.vue",
        from: "battery",
        select: ".field-link",
      },
      {
        name: "Back to all devices",
        file: detail,
        from: "battery",
        select: ".back",
        note: "Only visible below 790 px.",
      },
      { name: "Price now", file: overview, from: "overview", select: ".tariff" },
      {
        name: "Settings section",
        file: "settings/SettingsNavigation.vue",
        from: "navigation",
        select: ".section-link",
      },
      {
        name: "Device track",
        file: "components/ForecastTracks.vue",
        from: "forecast",
        select: ".schedule a",
      },
    ],
  },
  {
    title: "List rows",
    look: "Rows with an icon, two lines of text and an action.",
    items: [
      { name: "Device on the overview", file: overview, from: "overview", select: ".device-row" },
      { name: "Device in the list", file: devices, from: "devices", select: ".device-row" },
      {
        name: "Absence",
        file: "devices/AbsencesPanel.vue",
        from: "heat",
        select: ".absences li",
      },
      { name: "Backup", file: backups, from: "backups", select: ".list li" },
      {
        name: "Backup that cannot be used",
        file: backups,
        from: "backups",
        select: ".list li:last-child",
      },
      { name: "Data source", file: system, from: "system", select: "ul li" },
      {
        name: "Weather source",
        file: "settings/WeatherFallbacks.vue",
        from: "control ranking",
        select: "ol li",
      },
      { name: "Log entries", file: system, from: "system", select: ".logs ol" },
      {
        name: "Failed source",
        file: "components/RuntimePanel.vue",
        from: "runtime",
        select: "strong",
        note: "Plain text in a div, the failure is a paragraph below.",
      },
    ],
  },
  {
    title: "Empty states",
    look: "Places without data yet.",
    items: [
      { name: "Empty page", file: devices, from: "devices empty", select: ".state" },
      { name: "Nothing chosen", file: devices, from: "devices without heat", select: ".pick" },
    ],
  },
  {
    title: "Text with its own size",
    look: "Text that uses none of the shared sizes.",
    items: [
      { name: "Room now", file: "devices/DeviceRooms.vue", from: "heat", select: ".room-now" },
    ],
  },
  {
    title: "Tables with their own layout",
    look: "They use the shared table and change it on phones.",
    items: [
      {
        name: "Accuracy history",
        file: "models/PvAccuracy.vue",
        from: "model ready",
        select: '[aria-labelledby="pv-accuracy"]',
      },
      { name: "Model accuracy", file: evidence, from: "model ready", select: ".details table" },
    ],
  },
  {
    title: "Bars",
    look: "Levels, progress and time bands.",
    items: [
      {
        name: "Charge level",
        file: "components/Flow.vue",
        from: "overview",
        select: ".charge-level",
      },
      {
        name: "Training progress",
        file: evidence,
        from: "model learning",
        select: "progress",
        note: "Native progress element.",
      },
      {
        name: "Device track",
        file: "components/ForecastTracks.vue",
        from: "forecast",
        select: ".track",
      },
      { name: "Day plan", file: detail, from: "battery", select: ".bands", onFeature: true },
    ],
  },
  {
    title: "Dots and icon tiles",
    look: "Dots are 7 or 9 px. Icon tiles get their color in five files.",
    items: [
      {
        name: "Mode in the schedule",
        file: "devices/DeviceSchedule.vue",
        from: "battery",
        select: "td:has(> .dot)",
      },
      {
        name: "Chart legend",
        file: "components/Forecast.vue",
        from: "forecast",
        select: ".legend",
      },
      {
        name: "Changed setting",
        file: "settings/SettingRow.vue",
        from: "control number",
        select: '[data-changed="true"] .name',
      },
      {
        name: "Adaptive PV",
        file: "models/ModelPanel.vue",
        from: "model ready",
        select: ".device-icon",
      },
      {
        name: "Residual load",
        file: "models/ModelPanel.vue",
        from: "model learning",
        select: ".device-icon",
      },
      { name: "Prices", file: "models/PriceForecast.vue", from: "prices", select: ".device-icon" },
      {
        name: "Weather",
        file: "models/WeatherForecast.vue",
        from: "weather ready",
        select: ".device-icon",
        note: "Keeps the default color.",
      },
      {
        name: "Device on its card",
        file: "devices/DeviceNow.vue",
        from: "battery",
        select: ".device-icon",
        onFeature: true,
      },
    ],
  },
  {
    title: "Cards and boxes",
    look: "Surfaces besides the shared .panel class.",
    items: [
      {
        name: "Device card",
        file: detail,
        from: "battery",
        select: ".feature",
        note: "Recolors the Badge and Button inside by replacing --primary and --secondary.",
      },
      {
        name: "Flow scene with readings",
        file: "components/Flow.vue",
        from: "flow every device, surplus",
        select: ".scene",
      },
      {
        name: "Device card",
        file: "settings/EntryCard.vue",
        from: "block devices",
        select: ".card",
      },
      {
        name: "Answer",
        file: "settings/AnswerCards.vue",
        from: "part no solar panels",
        select: ".answer",
      },
      {
        name: "Example bill",
        file: "settings/BillExample.vue",
        from: "part fees of a dynamic tariff",
        select: ".bill",
      },
      {
        name: "Setting",
        file: "settings/SettingRow.vue",
        from: "rows",
        select: ".head",
      },
      {
        name: "Save bar",
        file: "settings/SettingsSaveBar.vue",
        from: "bar open changes",
        select: ".bar-inner",
      },
      { name: "Setup steps", file: wizard, from: "wizard", select: ".steps" },
      { name: "JSON output", file: system, from: "system", select: "details" },
      {
        name: "More settings",
        file: "settings/SettingRows.vue",
        from: "block settings",
        select: ".fold",
      },
    ],
  },
  {
    title: "Controls without a component",
    look: "Native controls and controls with a local layout.",
    items: [
      {
        name: "Compass dial",
        file: "settings/controls/CompassControl.vue",
        from: "compass",
        select: ".dial",
      },
      {
        name: "Steps in percent",
        file: "settings/controls/LevelsControl.vue",
        from: "levels",
        select: ".chips",
      },
      {
        name: "Found entry of a picker",
        file: "settings/pickers/PickList.vue",
        from: "picker meters",
        select: ".pick",
      },
      {
        name: "Roof side",
        file: "settings/RoofSide.vue",
        from: "part roof with two sides",
        select: ".side",
      },
      {
        name: "Front door and garage",
        file: "settings/AppearancePanel.vue",
        from: "house preferences",
        select: ".appearance .pair",
      },
      {
        name: "Visible equipment",
        file: "settings/AppearancePanel.vue",
        from: "house preferences",
        select: ".switches",
      },
      {
        name: "Household heading",
        file: "settings/AppearancePanel.vue",
        from: "house preferences",
        select: ".appearance h3",
      },
      {
        name: "House preview",
        file: "settings/AppearancePanel.vue",
        from: "house preferences",
        select: ".preview",
      },
      {
        name: "House styles",
        file: "settings/AppearancePanel.vue",
        from: "house preferences",
        select: ".styles",
      },
      {
        name: "Vehicle paint",
        file: "settings/AppearancePanel.vue",
        from: "house preferences",
        select: ".paints",
      },
      {
        name: "Custom paint",
        file: "settings/AppearancePanel.vue",
        from: "house preferences",
        select: "details",
      },
      {
        name: "Rendering modes",
        file: "settings/AppearancePanel.vue",
        from: "house preferences",
        select: ".modes",
      },
      {
        name: "File input",
        file: "components/ExchangePanel.vue",
        from: "exchange",
        select: "details",
      },
      { name: "Disclosure", file: "controls.css", from: "runtime", select: "details" },
      { name: "Value with unit", file: "devices/RunCharge.vue", from: "charge", select: ".unit" },
      {
        name: "Date and time",
        file: "devices/RunPeriod.vue",
        from: "period",
        select: ".fields",
        note: "Native datetime-local input, so the browser decides its format.",
      },
      {
        name: "Room choice",
        file: "devices/AbsencesPanel.vue",
        from: "heat",
        select: ".zones",
      },
      { name: "Log filter", file: system, from: "system", select: ".logs form" },
      {
        name: "New entry",
        file: "settings/SettingsEntryForm.vue",
        from: "picker described readings",
        select: ".add",
      },
      {
        name: "Secret",
        file: "settings/controls/SecretControl.vue",
        from: "control secret",
        select: ".secret",
      },
    ],
  },
];
