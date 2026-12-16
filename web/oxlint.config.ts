import { defineConfig } from "oxlint";
import { overrides, rules, settings } from "./uirules";

export default defineConfig({
  jsPlugins: ["@shadcn/lint"],
  settings,
  rules: {
    ...rules,
    "no-restricted-imports": [
      "error",
      {
        patterns: [
          {
            group: ["reka-ui", "reka-ui/*"],
            message:
              "Use the components in @/components/ui or @ui-sdk/vue. Only components/ui wraps reka-ui.",
          },
          {
            group: ["@/components/ui/*/*"],
            message: "Import from the component's index, for example @/components/ui/button.",
          },
        ],
      },
    ],
  },
  overrides: [
    ...overrides,
    { files: ["src/components/ui/**"], rules: { "no-restricted-imports": "off" } },
    {
      // ESLint checks these files together with their templates.
      files: ["**/*.vue"],
      rules: Object.fromEntries(Object.keys(rules).map((name) => [name, "off" as const])),
    },
  ],
});
