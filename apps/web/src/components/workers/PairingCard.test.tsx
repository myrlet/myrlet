/**
 * UI-25: the pairing countdown is live only while the code is alive. Once it
 * expires the interval stops, so an open dialog does not keep ticking, and the
 * component unmounts without leaving a timer behind.
 */

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { CreateEnrollmentCodeResponse } from "../../api/types";
import { PairingCard } from "./PairingCard";

const NOOP = (): void => undefined;

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("PairingCard countdown", () => {
  it("stops the 250 ms interval when the code expires and unmounts cleanly", () => {
    const issued: CreateEnrollmentCodeResponse = {
      enrollmentCode: "pair-code-once",
      expiresAtMs: Date.now() + 1_000,
      suggestedWorkerId: null,
    };
    const view = render(
      <PairingCard
        baseUrl="http://hub.test"
        issued={issued}
        busy={false}
        onCreateEnrollmentCode={async () => undefined}
        onCopyText={NOOP}
        onClose={NOOP}
      />,
    );

    expect(vi.getTimerCount()).toBeGreaterThan(0);
    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    // The code is dead: the countdown UI is gone and only React's own
    // post-render callback may still be queued once.
    expect(screen.queryByText("Enrollment command")).toBeNull();
    expect(screen.getByText(/The previous code expired/)).toBeTruthy();

    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    // A live interval would keep re-arming; expiry cleared it for good.
    expect(vi.getTimerCount()).toBe(0);

    view.unmount();
    act(() => vi.runOnlyPendingTimers());
    expect(vi.getTimerCount()).toBe(0);
  });

  it("sends autoApprove when toggled and displays the Auto-approve badge on issued codes", async () => {
    const onCreate = vi.fn().mockResolvedValue(undefined);
    const view = render(
      <PairingCard
        baseUrl="http://hub.test"
        issued={null}
        busy={false}
        onCreateEnrollmentCode={onCreate}
        onCopyText={NOOP}
        onClose={NOOP}
      />,
    );
    fireEvent.click(screen.getByLabelText("Auto-approve this Worker"));
    fireEvent.click(screen.getByRole("button", { name: "Generate Pairing Code" }));
    expect(onCreate).toHaveBeenCalledWith({
      ttlSeconds: 600,
      suggestedWorkerId: null,
      autoApprove: true,
    });

    view.rerender(
      <PairingCard
        baseUrl="http://hub.test"
        issued={{
          enrollmentCode: "pair-auto-1",
          expiresAtMs: Date.now() + 60_000,
          suggestedWorkerId: null,
          autoApprove: true,
        }}
        busy={false}
        onCreateEnrollmentCode={onCreate}
        onCopyText={NOOP}
        onClose={NOOP}
      />,
    );
    expect(screen.getByText("Auto-approve")).toBeTruthy();
  });
});
