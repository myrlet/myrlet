/**
 * Myrlet Web UI root — the shell around the Work Atlas.
 *
 * The shell mounts `useHub`, `useAppearance`, and the notification queue once,
 * then composes either the Auth gate or the authenticated workspace. The
 * workspace is mounted only for a live Hub session, so its listeners, overlays,
 * and view state disappear on disconnect or auth loss and a new login starts
 * clean. The Task surface is strictly read-only: creation, import, cancel,
 * finish, subtask, and retry belong to the CLI, never here.
 */

import { AuthGate } from "./components/AuthGate";
import { BrandMark } from "./components/BrandMark";
import { ToastStack } from "./components/ToastStack";
import { AuthenticatedWorkspace } from "./components/AuthenticatedWorkspace";
import { useAppearance } from "./state/useAppearance";
import { useHub } from "./state/useHub";
import { useToasts } from "./state/useToasts";

export default function App() {
  const hub = useHub();
  const appearance = useAppearance();
  const { toasts, dismissToast, pauseToast, resumeToast, notify } = useToasts();

  if (!hub.session) {
    if (hub.restoring) {
      return (
        <main className="session-restoring" role="status" aria-live="polite">
          <div className="session-restoring-card">
            <BrandMark size={28} />
            <p className="session-restoring-title">Restoring session…</p>
            <p className="session-restoring-sub">Checking Hub connection and existing credentials.</p>
          </div>
        </main>
      );
    }

    if (hub.restoreFailed) {
      return (
        <main className="session-restoring" role="alert">
          <div className="session-restoring-card">
            <BrandMark size={28} />
            <p className="session-restoring-title">Could not reach the Hub</p>
            <p className="session-restoring-sub">
              {hub.error ?? "The Hub could not be reached. Check that it is running and retry."}
            </p>
            <div className="session-restoring-actions">
              <button
                type="button"
                className="button button-sm button-primary"
                onClick={() => void hub.restore()}
              >
                Retry
              </button>
              <button
                type="button"
                className="button button-sm"
                onClick={hub.showSignIn}
              >
                Sign in instead
              </button>
            </div>
          </div>
        </main>
      );
    }

    return (
      <AuthGate
        error={hub.error}
        theme={appearance.theme}
        onChangeTheme={appearance.setTheme}
        onSignedIn={hub.completeLogin}
      />
    );
  }

  return (
    <div className="app-frame">
      <AuthenticatedWorkspace
        baseUrl={hub.session.baseUrl}
        hub={hub}
        theme={appearance.theme}
        onChangeTheme={appearance.setTheme}
        notify={notify}
      />
      <ToastStack
        toasts={toasts}
        onDismiss={dismissToast}
        onPause={pauseToast}
        onResume={resumeToast}
      />
    </div>
  );
}
