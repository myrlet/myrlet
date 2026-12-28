import { cp } from 'node:fs/promises';
import path from 'node:path';

// Copy only the builder and its brand asset. Each fixture owns its config and guides.
export async function copyBuilder(root) {
  for (const file of ['site/build-docs.mjs', 'site/docs-builder', 'assets/brand/myrlet-mark-currentcolor.svg']) {
    await cp(new URL(`../../${file}`, import.meta.url), path.join(root, file), { recursive: true });
  }
}
