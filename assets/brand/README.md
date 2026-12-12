# Myrlet brand assets · Concept 03-D

Use the static monochrome mark with its original square viewBox and clear space. Preserve both paths, including the transparent cutout and separate collar. The wordmark remains text.

| Asset | Use |
| --- | --- |
| `myrlet-mark.svg` | Light surfaces, dark ink, 6.2-unit gap |
| `myrlet-mark-inverse.svg` | Dark surfaces, light ink, 7.1-unit gap |
| `myrlet-mark-currentcolor.svg` | Inline UI and documentation, inherited ink, 6.6-unit gap |
| `favicon.svg` | Browser icon with theme-specific ink and collar geometry |
| `myrlet-avatar-512.png` | Dark square avatar for organization profiles |
| `myrlet-avatar-dark-*.png`, `myrlet-avatar-light-*.png` | Larger profile exports |
| `myrlet-mark-*-transparent-1024.png` | Transparent raster exports |

The Web build and the public site each ship the adaptive SVG, 16px and 32px PNG fallbacks, and a 180px Apple touch icon. The static site also keeps the light and dark SVG URLs for existing links. Run `node --test site/tests/build-docs.test.mjs` to verify the inline paths and icons across surfaces.

Use explicit text and status indicators for operational state. The earlier Status Face studies are archived and must stay out of product branding.
