import { fileURLToPath, URL } from "node:url";
import { promisify } from "node:util";
import { brotliCompress, constants, gzipSync } from "node:zlib";
import tailwindcss from "@tailwindcss/vite";
import vue from "@vitejs/plugin-vue";
import { defineConfig, type Plugin } from "vite";
import { componentUses } from "./uses.ts";

/** Encode the final bytes after Vite has resolved HTML, imports and content hashes. */
function compressedAssets(): Plugin {
  const brotli = promisify(brotliCompress);
  return {
    name: "wattwerk-compression",
    apply: "build",
    generateBundle: {
      order: "post",
      async handler(_, bundle) {
        // Start the biggest chunks first. Three workers share one iterator so
        // the build never needs a Brotli workspace for every file at once.
        const files = Object.values(bundle)
          .filter((asset) => /\.(js|css|html|svg)$/.test(asset.fileName))
          .map((asset) => ({
            fileName: asset.fileName,
            bytes: asset.type === "chunk" ? asset.code : asset.source,
          }))
          .sort((a, b) => b.bytes.length - a.bytes.length)
          .values();
        const encode = async () => {
          for (const { fileName, bytes } of files) {
            const compressed = await brotli(bytes, {
              params: { [constants.BROTLI_PARAM_QUALITY]: 11 },
            });
            this.emitFile({ type: "asset", fileName: fileName + ".br", source: compressed });
            this.emitFile({
              type: "asset",
              fileName: fileName + ".gz",
              source: gzipSync(bytes, { level: 9 }),
            });
          }
        };
        await Promise.all(Array.from({ length: 3 }, encode));
      },
    },
  };
}

export default defineConfig({
  plugins: [vue(), tailwindcss(), componentUses(), compressedAssets()],
  base: "./",
  server: { proxy: process.env.EOS_API_ORIGIN ? { "/v1": process.env.EOS_API_ORIGIN } : undefined },
  build: {
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            // Both libraries stay behind the dynamic import in SolarHome. Editing the
            // scene can then leave both cached files intact.
            {
              name: "three-base",
              test: /node_modules\/three\/build\/three\.(core|tsl|nodes)\.js$/,
              priority: 2,
              includeDependenciesRecursively: false,
            },
            {
              name: "three-engine",
              test: /node_modules\/three\//,
              includeDependenciesRecursively: false,
            },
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
