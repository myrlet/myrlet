import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { OsFamily } from "../../api/types";
import { WorkerMark } from "./WorkerMark";

afterEach(cleanup);

describe("WorkerMark", () => {
  it("renders a distinct accessible OS glyph while keeping enrollment color", () => {
    const { rerender } = render(<WorkerMark id="worker-a" label="builder" osFamily="linux" />);
    const linux = screen.getByRole("img", { name: "Linux operating system" });
    expect(linux.getAttribute("data-os")).toBe("linux");
    const tone = linux.getAttribute("data-ink");
    const linuxGlyph = linux.innerHTML;

    rerender(<WorkerMark id="worker-a" label="builder" osFamily="macos" />);
    const macos = screen.getByRole("img", { name: "macOS operating system" });
    expect(macos.getAttribute("data-os")).toBe("macos");
    expect(macos.getAttribute("data-ink")).toBe(tone);
    expect(macos.querySelector("svg")).not.toBeNull();
    expect(macos.innerHTML).not.toBe(linuxGlyph);
  });

  it("falls back to initials for missing or unrecognized OS without guessing", () => {
    for (const osFamily of [null, undefined, "solaris" as OsFamily]) {
      const { container, unmount } = render(
        <WorkerMark id="000000000000ABCD" label="builder" osFamily={osFamily} />,
      );
      expect(screen.queryByRole("img")).toBeNull();
      const mark = container.querySelector(".worker-mark");
      expect(mark?.getAttribute("data-initials")).toBe("BU");
      expect(mark?.getAttribute("aria-hidden")).toBe("true");
      expect(mark?.hasAttribute("data-os")).toBe(false);
      expect(mark?.querySelector("svg")).toBeNull();
      unmount();
    }
  });
});
