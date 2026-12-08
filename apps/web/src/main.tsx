/**
 * Browser entry point: mounts the Myrlet workspace into `#root`.
 *
 * The Web login credential is never available to this code: after sign-in the Hub
 * keeps a separate opaque session in the persistent HttpOnly `myrlet_admin` cookie,
 * and every Hub request is same-origin credentialed. No storage key, cookie value,
 * or URL here carries the credential.
 */

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import "./styles/app.css";

const container = document.getElementById("root");

if (!container) {
  throw new Error('Myrlet could not start: the "#root" element is missing.');
}

createRoot(container).render(
  <StrictMode>
    <ErrorBoundary>
      <App />
    </ErrorBoundary>
  </StrictMode>,
);
