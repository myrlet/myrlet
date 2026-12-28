// @vitest-environment node

import { describe, expect, it } from "vitest";
import { makeWorker } from "../../test/fixtures";
import { slotMix } from "../../model/dispatch";
import { fleetSummary, nextProjectionId, spaceScopeLabel } from "./chromeFacts";

describe("Workspace chrome facts", () => {
  it("labels the fleet from served online, approval and slot facts", () => {
    const workers = [
      makeWorker("a", { online: true }),
      makeWorker("b", { online: false }),
      makeWorker("c", { online: false, approval: "pending" }),
    ];
    const mix = slotMix(workers, []);
    const online = fleetSummary(workers, mix, "connected");
    expect(online.workerSummary).toBe("1 worker offline");
    expect(online.workerState).toBe("online");
    expect(online.workerTooltip).toContain("Hub live · 1/3 Workers online");
    expect(online.workerTooltip).toContain("1 pending approval");

    const offline = fleetSummary(workers.map(w => ({ ...w, online: false })), mix, "reconnecting");
    expect(offline.workerSummary).toBe("Workers 0/3");
    expect(offline.workerState).toBe("unknown");
  });

  it("wraps roving focus across the two projections and ignores unrelated keys", () => {
    expect(nextProjectionId("topology", null, "ArrowRight")).toBe("workers");
    expect(nextProjectionId("workers", null, "ArrowRight")).toBe("topology");
    expect(nextProjectionId("topology", "workers", "ArrowLeft")).toBe("topology");
    expect(nextProjectionId("topology", null, "End")).toBe("workers");
    expect(nextProjectionId("workers", null, "Home")).toBe("topology");
    expect(nextProjectionId("topology", null, "Tab")).toBeNull();
  });

  it("resolves the Space scope label with truthful fallbacks", () => {
    const spaces = [{ id: "general", name: "General", taskCount: 1 }];
    expect(spaceScopeLabel("", spaces)).toBe("All Tasks");
    expect(spaceScopeLabel("general", spaces)).toBe("General");
    expect(spaceScopeLabel("unknown", spaces)).toBe("unknown");
    expect(spaceScopeLabel(null, spaces)).toBe("No Space");
  });
});
