/**
 * Design-system rules for the dashboard, see "UI rules" in AGENTS.md.
 *
 * Oxlint applies them to .ts files. It cannot parse Vue templates yet
 * (https://github.com/oxc-project/oxc/issues/15761), so ESLint applies them to .vue files.
 */
export const settings = {
  shadcn: { note: "UI rules: web/AGENTS.md. Exceptions: web/uirules.ts." },
};

type Rules = Record<string, "off" | "error" | ["error", object]>;

export const rules: Rules = {
  // Pages place components. Their look comes from variants and sizes.
  "shadcn/no-restyle": [
    "error",
    {
      allow: ["layout"],
      contracts: [
        // Control height is part of the size, only the width belongs to the page.
        { pattern: "^(Button|Badge)$", deny: ["h-*", "min-h-*", "max-h-*", "size-*"] },
      ],
    },
  ],
  "shadcn/no-raw-colors": "error",
  "shadcn/no-arbitrary-values": "error",
  "shadcn/no-inline-styles": "error",
  "shadcn/no-unknown-classes": "error",
  "shadcn/require-static-classes": "error",
};

/** Accept classes whose CSS is in another file. Name that file next to each use. */
const styledElsewhere = (...allow: string[]): Rules => ({
  "shadcn/no-unknown-classes": ["error", { allow }],
});
// devices/form.css, for everything inside .devices or [data-form].
const formClasses = ["devices", "fields", "form", "legend"];

export const overrides: { files: string[]; rules: Rules }[] = [
  {
    // The components define the looks the rules above protect.
    files: ["src/components/ui/**"],
    rules: {
      "shadcn/no-restyle": "off",
      "shadcn/no-arbitrary-values": "off",
      "shadcn/require-static-classes": "off",
    },
  },
  {
    // Artwork keeps its own colors in both themes.
    files: ["src/components/SolarHome.vue", "src/components/house/*Drawing.vue"],
    rules: { "shadcn/no-raw-colors": "off" },
  },
  {
    // Positions and sizes that come from measured or planned values.
    files: [
      "src/components/Flow.vue",
      "src/components/ForecastPlot.vue",
      "src/components/ForecastTracks.vue",
      "src/components/PriceOutlook.vue",
      "src/devices/DeviceDetail.vue",
    ],
    rules: {
      "shadcn/no-inline-styles": [
        "error",
        { allow: ["left", "top", "bottom", "width", "flexGrow"] },
      ],
    },
  },
  // Forecast.vue and Flow.vue style the root element of these children.
  { files: ["src/components/ForecastTable.vue"], rules: styledElsewhere("table-wrap") },
  { files: ["src/components/SolarHome.vue"], rules: styledElsewhere("villa") },
  { files: ["src/devices/**"], rules: styledElsewhere(...formClasses) },
  {
    // DeviceDetail.vue styles its panels through .detail-panel :deep().
    files: ["src/devices/DeviceFacts.vue", "src/devices/DeviceRooms.vue"],
    rules: styledElsewhere(...formClasses, "edit"),
  },
  {
    // RunDialog.vue styles the root element of these children.
    files: ["src/devices/RunCharge.vue", "src/devices/RunPeriod.vue"],
    rules: styledElsewhere(...formClasses, "override"),
  },
  {
    // SettingsField.vue styles its children through .setting :deep().
    files: [
      "src/settings/PeakPower.vue",
      "src/settings/SettingsEntryForm.vue",
      "src/settings/SettingsObject.vue",
      "src/settings/SettingsScalar.vue",
    ],
    rules: styledElsewhere("code", "dot", "field", "label"),
  },
  // The gallery shows form controls with the styles of devices/form.css.
  {
    files: ["src/gallery/ControlSamples.vue", "src/gallery/DeviceSamples.vue"],
    rules: styledElsewhere(...formClasses),
  },
  {
    // The gallery repeats markup of RunDialog and SetupWizard.
    files: ["src/gallery/OneOffs.vue"],
    rules: styledElsewhere(...formClasses, "checks", "done", "link", "preview", "spin", "summary"),
  },
];
