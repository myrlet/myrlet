import { Button, IconButton } from "../shared/ui/Button";
import "../styles/auth-gate.css";
/**
 * Sign-in surface for the Hub's embedded Web UI.
 *
 * The one shared Web login credential — a randomly generated Web Admin Token or the
 * operator-chosen passphrase — is submitted through a native, same-origin HTML form post
 * to `/v1/auth/web/login`. The browser sends the form itself; application JavaScript never
 * reads the credential. The Hub verifies it and answers with a separate opaque browser
 * session in a persistent HttpOnly `myrlet_admin` cookie. A successful login redirects
 * back to `/?signed-in=1`, where `useHub` restores the session from the cookie. There is
 * no Hub-origin picker: the cookie is same-origin only.
 */

import { useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";
import { AlertCircle, Eye, EyeOff } from "lucide-react";

import { THEMES } from "../state/useAppearance";
import type { Theme } from "../state/useAppearance";
import { BrandMark } from "./BrandMark";

export interface AuthGateProps {
  /** Set when the Hub rejected the last login attempt. */
  error: string | null;
  theme: Theme;
  onChangeTheme: (theme: Theme) => void;
  /** Re-read the cookie session after a successful login redirect. */
  onSignedIn: () => Promise<boolean> | void;
}

/** Where the native login form posts, and where the Hub redirects on success. */
const LOGIN_ACTION = "/v1/auth/web/login";
const SIGNED_IN_QUERY = "signed-in=1";
/** Fixed marker the Hub adds when it returns the browser to the login page. */
const FAILED_QUERY = "sign-in=failed";
const SIGN_IN_FAILED_MESSAGE = "Sign-in failed. Check the credential and try again.";

const POST_LOGIN_SEARCH_KEY = "myrlet:post-login-search";

export function AuthGate(props: AuthGateProps) {
  const { error, theme, onChangeTheme, onSignedIn } = props;
  const signedInHandled = useRef(false);
  // The native form posts and navigates back here on failure. Read the fixed marker once,
  // then strip it from the address bar without re-submitting or retaining the credential.
  const [signInError] = useState<string | null>(() =>
    window.location.search.includes(FAILED_QUERY) ? SIGN_IN_FAILED_MESSAGE : null,
  );

  useEffect(() => {
    const search = window.location.search;
    if (search.includes(FAILED_QUERY)) {
      window.history.replaceState(null, "", window.location.pathname);
      return;
    }
    if (search && !search.includes(SIGNED_IN_QUERY)) {
      try {
        window.sessionStorage?.setItem(POST_LOGIN_SEARCH_KEY, search);
      } catch {
        // Ignore storage errors in private browsing.
      }
    }
  }, []);

  // The Hub redirects a successful login to `/?signed-in=1`; finish by restoring
  // the cookie session. Guarded so a re-render cannot repeat the restore.
  useEffect(() => {
    if (signedInHandled.current) {
      return;
    }
    if (window.location.search.includes(SIGNED_IN_QUERY)) {
      signedInHandled.current = true;
      let restored = "";
      try {
        restored = window.sessionStorage?.getItem(POST_LOGIN_SEARCH_KEY) ?? "";
        window.sessionStorage?.removeItem(POST_LOGIN_SEARCH_KEY);
      } catch {
        // Ignore storage errors.
      }
      window.history.replaceState(null, "", `${window.location.pathname}${restored}`);
      void onSignedIn();
    }
  }, [onSignedIn]);

  const visibleError = signInError ?? error;
  const [revealed, setRevealed] = useState(false);
  const toggleToken = (event: FormEvent<HTMLButtonElement>): void => {
    event.preventDefault();
    setRevealed((current) => !current);
  };

  return (
    <div className="auth-shell">
      <header className="auth-topbar">
        <span className="auth-brand">
          <BrandMark size={22} />
          <span className="brand-name">Myrlet</span>
        </span>
        <span className="header-spacer" />
        <span className="connection-pill" data-state="disconnected">
          <span className="connection-dot" aria-hidden="true" />
          <span>Signed out</span>
        </span>
        <div className="theme-segment" role="group" aria-label="Appearance">
          {THEMES.map((option) => (
            <button
              key={option.id}
              type="button"
              className="theme-segment-btn"
              data-active={theme === option.id}
              aria-pressed={theme === option.id}
              onClick={() => onChangeTheme(option.id)}
            >
              {option.label}
            </button>
          ))}
        </div>
      </header>

      <main className="auth-canvas">
        <div className="auth-card">
          <h1 className="auth-title">Sign in to the Hub</h1>

          <form
            className="auth-form"
            method="post"
            action={LOGIN_ACTION}
            encType="application/x-www-form-urlencoded"
          >
            <div className="field">
              <label className="field-label" htmlFor="auth-web-credential">
                Web Admin Token or passphrase
              </label>
              <div className="input-affix">
                <input
                  id="auth-web-credential"
                  className="input input-mono"
                  type={revealed ? "text" : "password"}
                  name="password"
                  autoComplete="current-password"
                  autoCapitalize="none"
                  autoCorrect="off"
                  spellCheck={false}
                  required
                  autoFocus
                />
                <IconButton
                  onClick={toggleToken}
                  label={revealed ? "Hide Web login credential" : "Show Web login credential"}
                  aria-pressed={revealed}
                >
                  {revealed ? (
                    <EyeOff size={14} aria-hidden="true" />
                  ) : (
                    <Eye size={14} aria-hidden="true" />
                  )}
                </IconButton>
              </div>
            </div>

            {visibleError ? (
              <div className="alert alert-error" role="alert">
                <AlertCircle size={14} aria-hidden="true" />
                <span>{visibleError}</span>
              </div>
            ) : null}

            <Button type="submit" variant="primary" className="button-block">
              Sign in
            </Button>
          </form>

          <details className="auth-help">
            <summary>Manage credentials on the Hub host</summary>
            <code>myrlet create password --local</code>
            <code>myrlet create webtoken --local</code>
            <code>myrlet rotate password --local</code>
            <code>myrlet rotate webtoken --local</code>
          </details>
        </div>
      </main>
    </div>
  );
}
