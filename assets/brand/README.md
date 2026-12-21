# Myrlet brand assets

Use the static monochrome mark with its original square viewBox and clear space. Preserve both paths, including the transparent cutout and separate collar. The wordmark remains text.

| Asset | Use |
| --- | --- |
| `myrlet-mark.svg` | Light surfaces, dark ink |
| `myrlet-mark-inverse.svg` | Dark surfaces, light ink |
| `myrlet-mark-currentcolor.svg` | Inline UI and documentation, inherited ink |
| `favicon.svg` | Adaptive browser icon |
| `readme-light.png`, `readme-dark.png` | README theme-aware banners |

Run `node --test site/tests/build-docs.test.mjs` to verify inline paths and icons across surfaces.
