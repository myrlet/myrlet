import { describe, expect, it } from "vitest";

import { lifecycleCommands, shellQuote } from "./lifecycleCommands";

describe("lifecycleCommands", () => {
  it("offers trigger and cancel for a draft, with a POSIX-quoted Task ID", () => {
    const state = lifecycleCommands({ id: "ABCDEFGHJKMNPQRS", status: "draft" });
    expect(state.commands.map((entry) => entry.key)).toEqual(["trigger", "cancel"]);
    expect(state.commands[0].command).toBe("myrlet trigger 'ABCDEFGHJKMNPQRS'");
    expect(state.commands[1].command).toBe("myrlet cancel 'ABCDEFGHJKMNPQRS'");
    expect(state.note).toBeNull();
  });

  it("does not invent a release command for held, which waits on dependencies", () => {
    const state = lifecycleCommands({ id: "ABCDEFGHJKMNPQRT", status: "held" });
    expect(state.commands.map((entry) => entry.key)).toEqual(["cancel"]);
    expect(state.note).toContain("waits on its dependencies");
  });

  it("offers only cancel while a Task is queued or dispatched", () => {
    for (const status of ["queued", "dispatched"] as const) {
      const state = lifecycleCommands({ id: "ABCDEFGHJKMNPQRV", status });
      expect(state.commands.map((entry) => entry.key)).toEqual(["cancel"]);
      expect(state.note).toBeNull();
    }
  });

  it("offers only a business retry for a terminal Task", () => {
    for (const status of ["finished", "cancelled"] as const) {
      const state = lifecycleCommands({ id: "ABCDEFGHJKMNPQRW", status });
      expect(state.commands.map((entry) => entry.key)).toEqual(["retry"]);
      expect(state.commands[0].detail).toContain("new Task");
    }
  });

  it("escapes embedded single quotes instead of changing the command", () => {
    expect(shellQuote("a'b")).toBe("'a'\\''b'");
    expect(shellQuote("plain")).toBe("'plain'");
    // A quoted argument stays one word under POSIX shell word splitting.
    expect(shellQuote("$(rm -rf ~)")).toBe("'$(rm -rf ~)'");
  });
});
