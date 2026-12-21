import { defineConfig } from "vitest/config";
import tailwindcss from "@tailwindcss/vite";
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
      proxy.on("proxyRes", (proxyResArg, _request, response) => {
        const proxyRes = proxyResArg as { headers: Record<string, string | string[] | undefined> };
        const type = proxyRes.headers["content-type"];
        if (typeof type === "string" && /^text\/event-stream(?:;|$)/i.test(type)) {
          // The proxy copies status and headers after this listener returns. Send
          // them before the first event so a quiet Hub can restore immediately.
          const outgoing = response as { headersSent: boolean; destroyed: boolean; flushHeaders(): void };
          queueMicrotask(() => {
            if (!outgoing.destroyed && !outgoing.headersSent) outgoing.flushHeaders();
          });
        }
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
    plugins: [react(), tailwindcss()],
    server: {
      port: 5173,
      proxy: {
        "/v1": proxyConfig,
        "^/mcp$": proxyConfig,
        "/health": proxyConfig,
      },
    },
    build: {
      cssCodeSplit: true,
      assetsInlineLimit: 0,
      outDir: "dist",
      emptyOutDir: true,
      rollupOptions: {
        output: {
          manualChunks(id) {
            if (id.includes("/node_modules/@base-ui/") || id.includes("/node_modules/@floating-ui/")) return "primitives";
            if (/\/node_modules\/(react|react-dom|scheduler)\//.test(id)) return "react";
          },
        },
      },
    },
    test: {
      environment: "jsdom",
      globals: true,
      /* One active suite. The former parked UI tests were recovered into
         `src/` or removed with the interfaces they targeted; see docs/contributing/web-tests.md. */
      include: ["src/**/*.{test,spec}.{ts,tsx}"],
      exclude: ["node_modules/**", "dist/**"],
    },
  };
});
