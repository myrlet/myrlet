import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import { loadEnv } from "vite";

// `vite.config.ts` runs in Node. Declaring the tiny surface we use keeps the
// config strict without pulling Node typings into the browser application.
declare const process: { env: Record<string, string | undefined> };

// The Hub serves the built UI same-origin in production; during development the
// Vite server proxies the Admin API (including the SSE stream) to a Hub.
//
// Homelab development can point straight at a deployed Hub with zero CORS:
//   VITE_HUB_PROXY=https://myrlet.fabianbao.xyz npm run dev
export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, ".", "");
  const hubTarget =
    env.VITE_HUB_PROXY || process.env.VITE_HUB_PROXY || "http://127.0.0.1:4140";

  return {
    plugins: [react()],
    server: {
      port: 5173,
      proxy: {
        "/v1": { target: hubTarget, changeOrigin: true, secure: true },
        "/health": { target: hubTarget, changeOrigin: true, secure: true },
      },
    },
    build: {
      outDir: "dist",
      emptyOutDir: true,
    },
    test: {
      environment: "jsdom",
      globals: true,
      /* UI tests are parked while the interface is being reworked. They live
         under `tests-pending/` and return with `npm run test:pending`. */
      include: ["src/**/*.{test,spec}.{ts,tsx}"],
      exclude: ["node_modules/**", "dist/**", "tests-pending/**"],
    },
  };
});
