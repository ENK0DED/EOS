import { plugin as shadcn } from "@shadcn/lint";
import * as tsParser from "@typescript-eslint/parser";
import { defineConfig } from "eslint/config";
import * as vueParser from "vue-eslint-parser";
import { overrides, rules, settings } from "./uirules";

// Only the UI rules for Vue files. Oxlint lints everything else.
export default defineConfig([
  {
    files: ["**/*.vue"],
    languageOptions: { parser: vueParser, parserOptions: { parser: tsParser } },
    plugins: { shadcn },
    settings,
    rules,
  },
  ...overrides,
]);
