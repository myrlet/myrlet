import { BrainCircuit } from "lucide-react";

// A gateway prefix is routing information. Only the model name itself
// identifies a family. Never infer one from the Harness or Worker inventory.
const FAMILY_ALIASES: ReadonlyArray<readonly [string, readonly string[]]> = [
  ["openai", ["gpt", "openai", "chatgpt", "codex", "astra"]],
  ["claude", ["claude", "anthropic", "opus", "sonnet", "haiku"]],
  ["gemini", ["gemini", "gemma"]],
  ["grok", ["grok", "xai", "x.ai"]],
  ["deepseek", ["deepseek"]],
  ["kimi", ["kimi", "moonshot"]],
  ["zai", ["glm", "chatglm", "zai", "z.ai"]],
  ["qwen", ["qwen", "qwq"]],
  ["minimax", ["minimax", "abab"]],
  ["meta", ["llama", "meta"]],
  ["mistral", ["mistral", "codestral", "devstral", "mixtral"]],
  ["bytedance", ["bytedance", "doubao", "seed"]],
  ["cohere", ["cohere", "command"]],
  ["perplexity", ["perplexity", "sonar"]],
  ["amazon", ["amazon", "nova"]],
];

/** Match one alias at a token boundary; version suffixes and prefixes stay intact. */
function hasAlias(name: string, alias: string): boolean {
  let offset = 0;
  while (offset <= name.length - alias.length) {
    const index = name.indexOf(alias, offset);
    if (index < 0) return false;
    const before = name[index - 1] ?? "";
    const after = name[index + alias.length] ?? "";
    const startsAtBoundary = before === "" || !/[a-z0-9]/.test(before);
    const endsAtBoundary = after === ""
      || (!/[a-z]/.test(after) && (!/[0-9]/.test(alias.at(-1) ?? "") || !/[0-9]/.test(after)));
    if (startsAtBoundary && endsAtBoundary) return true;
    offset = index + 1;
  }
  return false;
}

export function modelFamily(model: string) {
  const name = model.trim().toLowerCase().split("/").at(-1) ?? "";
  if (!name) return undefined;
  if (/(^|[^a-z0-9])o[1-9](?=$|[^a-z0-9])/.test(name)) return "openai";
  for (const [family, aliases] of FAMILY_ALIASES) {
    if (aliases.some(alias => hasAlias(name, alias))) return family;
  }
  return undefined;
}

export function ModelGlyph({ model, showTitle = true }: { model: string | null | undefined; showTitle?: boolean }) {
  if (!model?.trim()) return null;
  const family = modelFamily(model);
  return (
    <span
      className="model-glyph"
      data-family={family}
      title={showTitle ? `Model · ${model}` : undefined}
      role="img"
      aria-label={`Model · ${model}`}
    >
      {!family && <BrainCircuit size={14} aria-hidden />}
    </span>
  );
}
