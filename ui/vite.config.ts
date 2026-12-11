import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// One version for the whole app: read it from the Rust crate manifest.
const cargoToml = readFileSync(
  fileURLToPath(new URL("../rust-app/Cargo.toml", import.meta.url)),
  "utf8",
);
const appVersion = /^version\s*=\s*"([^"]+)"/m.exec(cargoToml)?.[1] ?? "0.0.0";

// The Rust server serves this app under /app/ and the API under /api/.
// `pnpm dev` proxies the API to the dev server on 8788.
export default defineConfig({
  base: "/app/",
  define: { __APP_VERSION__: JSON.stringify(appVersion) },
  plugins: [react()],
  server: {
    proxy: {
      "/api": {
        target: "http://127.0.0.1:8788",
        changeOrigin: true,
      },
    },
  },
  test: {
    environment: "jsdom",
    setupFiles: "./src/test/setup.ts",
    css: false,
    restoreMocks: true,
  },
});
