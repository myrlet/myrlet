// Check source imports (including type-only imports) with the existing TypeScript toolchain.
import { readFileSync } from "node:fs";
import { posix as path } from "node:path";
import ts from "typescript";

for (const file of ts.sys.readDirectory("src", [".ts", ".tsx"], ["**/*.test.*"])) {
  const { importedFiles } = ts.preProcessFile(readFileSync(file, "utf8"), true, true);
  for (const { fileName: name } of importedFiles) {
    const target = name.startsWith(".") ? path.join(path.dirname(file), name) : name;
    const ui = file.startsWith("src/shared/ui/");
    const invalid =
      (!ui && /^@base-ui\/react(?:\/|$)/.test(name)) ||
      (ui && /^(src\/(?!shared\/)|zustand\b)/.test(target)) ||
      (file.startsWith("src/model/") && /^(src\/(components|state|shared\/ui|api\/(?!types))|react\b|zustand\b)/.test(target)) ||
      (file.startsWith("src/state/") && target.startsWith("src/components/"));
    if (invalid) {
      console.error(`${file} cannot import ${name}. See Frontend ownership in docs/contributing/design.md.`);
      process.exitCode = 1;
    }
  }
}
