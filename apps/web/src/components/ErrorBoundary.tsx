/**
 * Top-level render boundary.
 *
 * An unexpected render exception — a future wire enum, a malformed payload, a
 * component bug — must not blank the whole console. This boundary keeps the
 * page origin and a reload action visible and states that the failure is
 * local to this page. It owns no session state itself; a reload re-enters the
 * normal Auth gate and cached-session restore.
 */

import { Component } from "react";
import type { ErrorInfo, ReactNode } from "react";

interface ErrorBoundaryProps {
  readonly children: ReactNode;
  /** Optional label naming the surface this boundary protects. */
  readonly surface?: string;
}

interface ErrorBoundaryState {
  readonly error: Error | null;
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    // Keep the failure in the browser console; the UI stays calm and factual.
    console.error("Myrlet UI render failure", error, info.componentStack);
  }

  private reload = (): void => {
    window.location.reload();
  };

  render(): ReactNode {
    const { error } = this.state;
    if (error === null) {
      return this.props.children;
    }
    const surface = this.props.surface ?? "workspace";
    const origin = typeof window === "undefined" ? "" : window.location.origin;
    return (
      <div className="app-frame" role="alert">
        <section className="dialog-panel error-boundary" aria-labelledby="error-boundary-title">
          <div className="dialog-header">
            <div className="dialog-heading">
              <h2 className="dialog-title" id="error-boundary-title">
                Something went wrong in the interface
              </h2>
              <p className="dialog-description">
                The {surface} stopped rendering. The Hub is not affected; reloading the page
                restores the console and the cached session.
              </p>
            </div>
          </div>
          <div className="dialog-body">
            <p className="error-boundary-detail mono">{error.message}</p>
            {origin === "" ? null : <p className="error-boundary-origin mono">Hub origin: {origin}</p>}
          </div>
          <div className="dialog-footer">
            <button type="button" className="button button-primary" onClick={this.reload}>
              Reload
            </button>
          </div>
        </section>
      </div>
    );
  }
}
