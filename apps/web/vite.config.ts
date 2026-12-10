import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import { loadEnv } from "vite";

// `vite.config.ts` runs in Node. Declaring the tiny surface we use keeps the
// config strict without pulling Node typings into the browser application.
declare const process: { env: Record<string, string | undefined> };

// The Hub serves the built UI same-origin in production; during development the
// Vite server proxies the Admin API (including the SSE stream) to a Hub.
//
// Development can point straight at a deployed Hub with zero CORS:
//   VITE_HUB_PROXY=https://hub.example npm run dev
export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, ".", "");
  const hubTarget =
    env.VITE_HUB_PROXY || process.env.VITE_HUB_PROXY || "http://127.0.0.1:4140";

  const hubOrigin = new URL(hubTarget).origin;
  const proxyConfig = {
    target: hubTarget,
    changeOrigin: true,
    secure: true,
    bypass: (req: { headers: Record<string, string | string[] | undefined> }) => {
      if (req.headers.origin) {
        req.headers.origin = hubOrigin;
      }
      if (typeof req.headers.referer === "string") {
        try {
          const parsed = new URL(req.headers.referer);
          req.headers.referer = `${hubOrigin}${parsed.pathname}${parsed.search}`;
        } catch {
          req.headers.referer = `${hubOrigin}/`;
        }
      }
    },
    configure: (proxy: {
      on: (
        event: string,
        handler: (...args: unknown[]) => void,
      ) => void;
    }) => {
      proxy.on("proxyRes", (proxyResArg: unknown) => {
        const proxyRes = proxyResArg as { headers: Record<string, string | string[] | undefined> };
        const cookies = proxyRes.headers["set-cookie"];
        if (Array.isArray(cookies)) {
          proxyRes.headers["set-cookie"] = cookies.map((cookie) =>
            cookie.replace(/;\s*Secure\b/gi, ""),
          );
        }
      });
    },
  };

  return {
    plugins: [react()],
    server: {
      port: 5173,
      proxy: {
        "/v1": proxyConfig,
        "/health": proxyConfig,
      },
    },
    build: {
      outDir: "dist",
      emptyOutDir: true,
    },
    test: {
      environment: "jsdom",
      globals: true,
      /* One active suite. The former parked UI tests were recovered into
         `src/` or removed with the interfaces they targeted; see TESTS.md. */
      include: ["src/**/*.{test,spec}.{ts,tsx}"],
      exclude: ["node_modules/**", "dist/**"],
    },
  };
});
