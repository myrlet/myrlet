import { BrainCircuit } from "lucide-react";

// A gateway prefix is routing information. Only the model name itself
// identifies a family. Never infer one from the Harness or Worker inventory.
export function modelFamily(model: string) {
  const name = model.trim().toLowerCase().split("/").at(-1) ?? "";
  const family = name.match(/^(deepseek|claude|gpt|o[134]|gemini|qwen|kimi|minimax|glm|grok)(?=$|[-_.:\s\d])/)?.[1];
  if (family === "gpt" || family?.startsWith("o")) return "openai";
  if (family === "glm") return "zai";
  return family;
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
