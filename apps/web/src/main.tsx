/**
 * Browser entry point: mounts the Myrlet workspace into `#root`.
 *
 * The Admin bearer token is only ever persisted as the two-hour, origin-bound
 * `sessionStorage` session owned by `state/authTokenCache`; no other storage
 * key or URL carries it.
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
