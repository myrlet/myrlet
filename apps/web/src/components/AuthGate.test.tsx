/** Sign-in surface: a failed native form post must return to the form, not raw JSON. */

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { AuthGate } from "./AuthGate";

function renderGate(search = ""): void {
  window.history.replaceState(null, "", `/${search}`);
  render(
    <AuthGate
      error={null}
      theme="system"
      onChangeTheme={() => {}}
    />,
  );
}

afterEach(() => {
  cleanup();
  window.sessionStorage.clear();
  window.history.replaceState(null, "", "/");
});

describe("AuthGate", () => {
  it("carries only workspace parameters through a failed sign-in and retry", () => {
    renderGate("?panel=settings&section=prompts&other=ignored");
    expect(window.sessionStorage.length).toBe(0);
    fireEvent.submit(screen.getByRole("button", { name: "Sign in" }).closest("form")!);
    cleanup();
    renderGate("?sign-in=failed");
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(window.location.search).toBe("?panel=settings&section=prompts");
    expect(window.sessionStorage.length).toBe(0);
  });

  it("shows a fixed generic error after a failed form submission", async () => {
    renderGate("?sign-in=failed");

    expect(screen.getByRole("heading", { name: "Sign in to the Hub" })).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain(
      "Sign-in failed. Check the credential and try again.",
    );
    // The fixed marker is removed without retaining the submitted credential.
    await waitFor(() => expect(window.location.search).toBe(""));
  });

  it("does not show a failure alert on an ordinary visit", () => {
    renderGate();
    expect(screen.queryByRole("alert")).toBeNull();
  });
});
