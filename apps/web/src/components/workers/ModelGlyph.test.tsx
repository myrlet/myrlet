import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { selectTaskPresentation } from "../../model/taskPresentation";
import { makeTaskRecord, makeWorker } from "../../test/fixtures";
import { CardRuntime } from "../cards/CardRuntime";
import { modelFamily, ModelGlyph } from "./ModelGlyph";

afterEach(cleanup);

describe("modelFamily", () => {
  it.each([
    ["gpt-5", "openai"],
    ["gpt4o", "openai"],
    ["o1-preview", "openai"],
    ["o3-mini", "openai"],
    ["o9", "openai"],
    ["codex-mini", "openai"],
    ["6.3-astra", "openai"],
    ["group/codex", "openai"],
    ["openai/chatgpt-4o", "openai"],
    ["claude-sonnet-4", "claude"],
    ["anthropic/opus-4", "claude"],
    ["haiku", "claude"],
    ["gemini-2.5-pro", "gemini"],
    ["gemma-3", "gemini"],
    ["group/grok-4", "grok"],
    ["xai/grok-code", "grok"],
    ["group/deepseek-v3", "deepseek"],
    ["kimi-k2", "kimi"],
    ["moonshot-v1", "kimi"],
    ["glm-4.6", "zai"],
    ["chatglm-4", "zai"],
    ["zai/glm-4", "zai"],
    ["qwen-3", "qwen"],
    ["qwq-32b", "qwen"],
    ["minimax-m1", "minimax"],
    ["abab6.5", "minimax"],
    ["meta-llama-3.1-70b", "meta"],
    ["llama-3", "meta"],
    ["mistral-large", "mistral"],
    ["codestral-2501", "mistral"],
    ["devstral-small", "mistral"],
    ["mixtral-8x22b", "mistral"],
    ["doubao-1.5-pro", "bytedance"],
    ["seed-1.6", "bytedance"],
    ["command-r-plus", "cohere"],
    ["sonar-pro", "perplexity"],
    ["nova-pro", "amazon"],
  ])("maps %s to %s", (model, family) => {
    expect(modelFamily(model)).toBe(family);
  });

  it.each(["custom/model", "mystery-model", "novanet", "o10", "   "])("keeps %s unknown", model => {
    expect(modelFamily(model)).toBeUndefined();
  });
});

describe("ModelGlyph", () => {
  it("renders a family mark or the unknown fallback", () => {
    const view = render(<ModelGlyph model="6.3-astra" />);
    expect(view.container.querySelector('.model-glyph[data-family="openai"]')).toBeTruthy();
    expect(view.container.querySelector(".model-glyph svg")).toBeNull();

    view.rerender(<ModelGlyph model="custom/model" />);
    expect(view.container.querySelector(".model-glyph[data-family]")).toBeNull();
    expect(view.container.querySelector(".model-glyph svg")).toBeTruthy();

    view.rerender(<ModelGlyph model="  " />);
    expect(view.container.querySelector(".model-glyph")).toBeNull();
  });
});

describe("CardRuntime same-vendor collapse", () => {
  const presentation = (model: string, executorKind: "codex" | "claude") => {
    const task = makeTaskRecord("identity", {
      status: "running",
      claimedWorkerId: "machine",
      executorKind,
      run: { executorKind, model, startedAtMs: 1, endedAtMs: null, sessionId: null },
    });
    return selectTaskPresentation(task, { workers: [makeWorker("machine")] });
  };

  it.each(["6.3-astra", "group/codex", "codex-mini"])("collapses Codex with %s", model => {
    const view = render(<CardRuntime model={presentation(model, "codex")} />);
    expect(view.container.querySelector('.card-runtime[data-harness="codex"][data-same-vendor="true"]')).toBeTruthy();
    expect(view.container.querySelector(".model-glyph")).toBeNull();
    expect(view.container.querySelector(".triage-executor")?.getAttribute("aria-label")).toContain(model);
  });

  it("keeps unrelated model families separate and collapses Claude same-vendor runs", () => {
    const view = render(<CardRuntime model={presentation("group/deepseek", "codex")} />);
    expect(view.container.querySelector('.card-runtime[data-harness="codex"]:not([data-same-vendor])')).toBeTruthy();
    expect(view.container.querySelector('.model-glyph[data-family="deepseek"]')).toBeTruthy();

    view.rerender(<CardRuntime model={presentation("claude-sonnet-4", "claude")} />);
    expect(view.container.querySelector('.card-runtime[data-harness="claude"][data-same-vendor="true"]')).toBeTruthy();
    expect(view.container.querySelector(".model-glyph")).toBeNull();
  });
});
