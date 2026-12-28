import fs from 'node:fs/promises';
import path from 'node:path';
import { escapeHtml } from './html.mjs';

/*
 * Inline the complete mark once per page as an SVG symbol. Both paths inherit
 * `currentColor`, so switching themes recolors it without a second request
 * and without the invisible-logo flash caused by swapped background images.
 */
export async function readMarkSprite(repoRoot) {
  const brandSvg = await fs.readFile(
    path.join(repoRoot, 'assets/brand/myrlet-mark-currentcolor.svg'),
    'utf8'
  );
  const brandPaths = brandSvg.match(/<path\b[^>]*\/>/g);
  if (!brandPaths?.length) throw new Error('Could not read the Myrlet brand mark');

  return `  <svg class="svg-sprite" aria-hidden="true" focusable="false">
    <symbol id="myrlet-mark" viewBox="0 0 100 100">
      ${brandPaths.join('\n      ')}
    </symbol>
  </svg>`;
}

export function brandMark(size) {
  return `<svg class="brand-mark brand-mark-${size}" viewBox="0 0 100 100" aria-hidden="true" focusable="false"><use href="#myrlet-mark"></use></svg>`;
}

/*
 * Shared public-site appearance contract. Keep these snippets in sync with
 * site/index.html: the inline script resolves the stored preference before
 * first paint, and the inline controller wires the segmented control.
 */
export const themeInitScript = `  <script>
    (() => {
      const root = document.documentElement;
      const key = 'myrlet.theme';
      let preference = 'system';
      try {
        const stored = window.localStorage.getItem(key);
        if (stored === 'system' || stored === 'light' || stored === 'dark') preference = stored;
      } catch {}
      const dark = typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: dark)').matches;
      root.dataset.theme = preference === 'system' ? (dark ? 'dark' : 'light') : preference;
      root.dataset.themePreference = preference;
    })();
  </script>`;

export function themeSegmentHtml(chrome) {
  return `        <div class="theme-segment" role="group" aria-label="${escapeHtml(chrome.colorTheme)}">
          <button type="button" class="theme-segment-btn" data-theme-choice="system" aria-label="${escapeHtml(chrome.themeSystem)}" title="${escapeHtml(chrome.themeSystemTitle)}" aria-pressed="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8M12 17v4"/></svg>
          </button>
          <button type="button" class="theme-segment-btn" data-theme-choice="light" aria-label="${escapeHtml(chrome.themeLight)}" title="${escapeHtml(chrome.themeLightTitle)}" aria-pressed="false">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"/></svg>
          </button>
          <button type="button" class="theme-segment-btn" data-theme-choice="dark" aria-label="${escapeHtml(chrome.themeDark)}" title="${escapeHtml(chrome.themeDarkTitle)}" aria-pressed="false">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>
          </button>
        </div>`;
}

export const themeControllerScript = `  <script>
    (() => {
      const storageKey = 'myrlet.theme';
      const root = document.documentElement;
      const media = window.matchMedia('(prefers-color-scheme: dark)');
      const buttons = Array.from(document.querySelectorAll('[data-theme-choice]'));
      const valid = ['system', 'light', 'dark'];
      let preference = valid.includes(root.dataset.themePreference) ? root.dataset.themePreference : 'system';

      function apply() {
        const dark = preference === 'system' ? media.matches : preference === 'dark';
        root.dataset.theme = dark ? 'dark' : 'light';
        root.dataset.themePreference = preference;
        const paper = getComputedStyle(root).getPropertyValue('--bg-canvas').trim();
        document.querySelectorAll('meta[name="theme-color"]').forEach(meta => { meta.content = paper; });
        buttons.forEach((button) => {
          button.setAttribute('aria-pressed', String(button.dataset.themeChoice === preference));
        });
      }

      function select(next) {
        if (!valid.includes(next)) return;
        preference = next;
        try { window.localStorage.setItem(storageKey, next); } catch {}
        apply();
      }

      buttons.forEach((button) => {
        button.addEventListener('click', () => select(button.dataset.themeChoice));
      });

      const onSystemChange = () => { if (preference === 'system') apply(); };
      if (typeof media.addEventListener === 'function') media.addEventListener('change', onSystemChange);
      else if (typeof media.addListener === 'function') media.addListener(onSystemChange);

      window.addEventListener('storage', (event) => {
        if (event.key !== storageKey) return;
        try { preference = window.localStorage.getItem(storageKey) || 'system'; } catch { preference = 'system'; }
        if (!valid.includes(preference)) preference = 'system';
        apply();
      });

      apply();
    })();
  </script>`;
