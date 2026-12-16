import { fileURLToPath, URL } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import vue from "@vitejs/plugin-vue";
import { defineConfig } from "vite";
import { componentUses } from "./uses.ts";

export default defineConfig({
  plugins: [vue(), tailwindcss(), componentUses()],
  base: "./",
  server: { proxy: process.env.EOS_API_ORIGIN ? { "/v1": process.env.EOS_API_ORIGIN } : undefined },
  build: {
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            { name: "effect", test: /node_modules\/effect\// },
            {
              name: "vue",
              test: /node_modules\/(?:vue|@vue|vue-router|vue-i18n|@intlify|reka-ui)\//,
            },
          ],
        },
      },
    },
  },
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
});
