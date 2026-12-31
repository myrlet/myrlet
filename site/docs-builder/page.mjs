import { brandMark, themeInitScript, themeSegmentHtml } from './chrome.mjs';
import { escapeHtml, scriptJson } from './html.mjs';
import { publicDocHref } from './links.mjs';
import { renderNavigation } from './navigation.mjs';

function metadata(item, counterparts, origin) {
  const canonicalHref = origin ? publicDocHref(item, origin) : '';
  const article = {
    '@context': 'https://schema.org',
    '@type': 'TechArticle',
    '@id': canonicalHref + '#article',
    url: canonicalHref,
    mainEntityOfPage: canonicalHref,
    headline: item.title,
    description: item.summary,
    inLanguage: item.locale.htmlLang,
    about: { '@id': origin + '/#software' },
    publisher: { '@id': origin + '/#org' },
  };
  const title = escapeHtml(`${item.title} — ${item.locale.titleSuffix}`);
  const description = escapeHtml(item.summary);
  const { ogLocale, socialAlt } = item.locale.chrome;
  const image = escapeHtml(`${origin}/assets/myrlet-social.png`);
  const alternateTags = [];
  if (origin) {
    let enHref = '';
    for (const target of counterparts) {
      const info = target.locale;
      const href = publicDocHref(target, origin);
      if (info.name === 'en') enHref = href;
      alternateTags.push(
        `  <link rel="alternate" hreflang="${escapeHtml(info.htmlLang)}" href="${escapeHtml(href)}">`
      );
    }
    if (enHref && alternateTags.length > 1) {
      alternateTags.push(
        `  <link rel="alternate" hreflang="x-default" href="${escapeHtml(enHref)}">`
      );
    }
  }
  return [
    canonicalHref ? `  <link rel="canonical" href="${escapeHtml(canonicalHref)}">` : '',
    ...alternateTags,
    `  <script type="application/ld+json">${scriptJson(article)}</script>`,
    `  <meta property="og:type" content="article">`,
    `  <meta property="og:site_name" content="Myrlet">`,
    `  <meta property="og:locale" content="${ogLocale}">`,
    ...counterparts.filter(target => target !== item).map(target =>
      `  <meta property="og:locale:alternate" content="${target.locale.chrome.ogLocale}">`),
    `  <meta property="og:title" content="${title}">`,
    `  <meta property="og:description" content="${description}">`,
    canonicalHref ? `  <meta property="og:url" content="${escapeHtml(canonicalHref)}">` : '',
    `  <meta name="twitter:card" content="summary_large_image">`,
    `  <meta name="twitter:title" content="${title}">`,
    `  <meta name="twitter:description" content="${description}">`,
    ...(origin ? [
      `  <meta property="og:image" content="${image}">`,
      `  <meta property="og:image:width" content="1280">`,
      `  <meta property="og:image:height" content="640">`,
      `  <meta property="og:image:alt" content="${escapeHtml(socialAlt)}">`,
      `  <meta name="twitter:image" content="${image}">`,
      `  <meta name="twitter:image:alt" content="${escapeHtml(socialAlt)}">`,
    ] : []),
  ].filter(Boolean);
}

export function buildPageHtml(item, { bodyHtml, toc }, guides, config, markSprite) {
  const chrome = item.locale.chrome;
  const { counterparts, sidebarHtml, languageHtml, docsHref, tocHtml, pagerHtml } =
    renderNavigation(item, toc, guides, config.githubRepo);
  const seoMetaLines = metadata(item, counterparts, config.siteOrigin);

  // Asset URLs are relative to the generated page. Chinese pages live one
  // directory deeper (`docs/zh/`), so shared assets need an extra `../`.
  const depth = item.locale.output ? item.locale.output.split('/').filter(Boolean).length : 0;
  const assetPrefix = '../'.repeat(1 + depth);
  const homeHref = assetPrefix;

  const rawJson = scriptJson(item.rawMd);
  const copyStrings = scriptJson({
    copied: chrome.copied,
    copyFailed: chrome.copyFailed,
  });
  const searchI18n = scriptJson({
    loading: chrome.searchLoading,
    unavailable: chrome.searchUnavailable,
    empty: chrome.searchEmpty,
    noMatchesTemplate: chrome.searchNoMatches,
  });

  return `<!DOCTYPE html>
<html lang="${escapeHtml(item.locale.htmlLang)}">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>${escapeHtml(item.title)} — ${escapeHtml(item.locale.titleSuffix)}</title>
  <meta name="description" content="${escapeHtml(item.summary)}">
${seoMetaLines.join('\n')}
  <meta name="color-scheme" content="light dark">
  <meta name="theme-color" content="#f6f2e5" media="(prefers-color-scheme: light)">
  <meta name="theme-color" content="#0c1511" media="(prefers-color-scheme: dark)">
  <link rel="icon" type="image/png" sizes="16x16" href="${assetPrefix}assets/favicon-16.png" />
  <link rel="icon" type="image/png" sizes="32x32" href="${assetPrefix}assets/favicon-32.png" />
  <link rel="icon" type="image/svg+xml" sizes="any" href="${assetPrefix}assets/favicon.svg" />
  <link rel="apple-touch-icon" sizes="180x180" href="${assetPrefix}assets/apple-touch-icon-180.png" />
${themeInitScript}
  <link rel="preload" href="${assetPrefix}assets/geist.woff2" as="font" type="font/woff2" crossorigin>
  <link rel="stylesheet" href="${assetPrefix}styles.css">
  <link rel="stylesheet" href="${assetPrefix}docs.css">
</head>
<body class="docs-page">
${markSprite}
  <a class="skip" href="#myrlet-guide">${escapeHtml(chrome.skip)}</a>
  <header class="topbar" id="top">
    <div class="docs-topbar-inner">
      <div class="topbar-left">
        <a class="brand" href="${homeHref}" aria-label="${escapeHtml(chrome.brandHome)}">
          ${brandMark(22)}
          <span class="brand-name">Myrlet</span>
        </a>
        <span class="topbar-sep">/</span>
        <a class="topbar-docs-label" href="${escapeHtml(docsHref)}">${escapeHtml(item.locale.docsLabel)}</a>
      </div>
      <div class="topbar-actions">
        <button type="button" class="search-open" id="search-open" aria-label="${escapeHtml(chrome.searchAria)}" aria-haspopup="dialog" aria-controls="search-dialog">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/></svg>
          <span class="search-open-label">${escapeHtml(chrome.searchAria)}</span>
          <kbd class="search-kbd">Ctrl K</kbd>
        </button>
${languageHtml}
${themeSegmentHtml(chrome)}
        <a class="btn btn-ghost btn-sm topbar-llms-link" href="${assetPrefix}llms.txt">llms.txt</a>
        <a class="repo-link" href="https://github.com/myrlet/myrlet">GitHub ↗</a>
      </div>
    </div>
  </header>

  <dialog class="search-dialog" id="search-dialog" aria-label="${escapeHtml(chrome.searchAria)}">
    <div class="search-form">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/></svg>
      <input class="search-input" id="search-input" type="text" inputmode="search" maxlength="256" aria-label="${escapeHtml(chrome.searchAria)}" placeholder="${escapeHtml(chrome.searchPlaceholder)}" autocomplete="off" role="combobox" aria-expanded="false" aria-controls="search-results" aria-describedby="search-hint" aria-autocomplete="list">
      <button type="button" class="search-close" aria-label="${escapeHtml(chrome.close)}">×</button>
    </div>
    <p class="search-empty" id="search-status" role="status"></p>
    <div class="search-results" id="search-results" hidden role="listbox" aria-label="${escapeHtml(chrome.searchResults)}"></div>
    <p class="search-hint" id="search-hint">${escapeHtml(chrome.searchHint)}</p>
  </dialog>

  <div class="docs-layout">
    <aside class="docs-sidebar" id="docs-sidebar" aria-label="${escapeHtml(chrome.navAria)}">
      <button type="button" class="docs-sidebar-toggle" id="docs-sidebar-toggle" aria-expanded="false" aria-controls="docs-sidebar-content">
        ${escapeHtml(chrome.guides)}
      </button>
      <div class="docs-sidebar-content" id="docs-sidebar-content">
        ${sidebarHtml}
        <div class="side-resources">
          <a href="${assetPrefix}llms.txt">llms.txt</a>
          <a href="https://github.com/myrlet/myrlet">GitHub ↗</a>
        </div>
      </div>
    </aside>

    <div class="doc-tools">
      ${toc.length ? `<details class="compact-toc">
        <summary>${escapeHtml(chrome.onThisPage)}</summary>
        <nav aria-label="${escapeHtml(chrome.onThisPage)}">${tocHtml}</nav>
      </details>` : ''}
      <aside class="docs-toc" aria-label="${escapeHtml(chrome.onThisPage)}">
        <div class="toc-heading">${escapeHtml(chrome.onThisPage)}</div>
        <nav class="toc-nav" aria-label="${escapeHtml(chrome.onThisPage)}">
          ${tocHtml}
        </nav>
      </aside>
      <div class="doc-meta-actions">
        <button type="button" class="btn btn-secondary btn-sm" id="copy-md-btn" aria-live="polite">${escapeHtml(chrome.copyMarkdown)}</button>
        <a class="btn btn-ghost btn-sm" title="${escapeHtml(item.source)}" href="${escapeHtml(`${config.githubRepo}/${item.source}`)}" target="_blank" rel="noopener noreferrer">${escapeHtml(chrome.source)} ↗</a>
      </div>
    </div>

    <main class="docs-main" id="myrlet-guide" tabindex="-1">
      <article class="doc-prose">
        ${bodyHtml}
      </article>

      ${pagerHtml}
    </main>
  </div>

  <script src="${assetPrefix}assets/theme.js" defer></script>
  <script>
    (() => {
      const rawMarkdown = ${rawJson};
      const strings = ${copyStrings};
      document.querySelectorAll('#copy-md-btn, .code-copy-btn').forEach((btn) => {
        const label = btn.textContent;
        let reset;
        btn.addEventListener('click', async () => {
          if (btn.hasAttribute('aria-busy')) return;
          btn.setAttribute('aria-busy', 'true');
          clearTimeout(reset);
          btn.textContent = label;
          try {
            const text = btn.id === 'copy-md-btn' ? rawMarkdown
              : btn.closest('.code-block').querySelector('code').textContent;
            await navigator.clipboard.writeText(text);
            btn.textContent = strings.copied;
          } catch {
            btn.textContent = strings.copyFailed;
          }
          btn.removeAttribute('aria-busy');
          reset = setTimeout(() => { btn.textContent = label; }, 1800);
        });
      });
    })();
  </script>
  <script>window.__MYRLET_DOCS_I18N__ = ${searchI18n};</script>
  <script src="${assetPrefix}assets/reader.js" defer></script>
  <script src="${assetPrefix}search.js" defer></script>
</body>
</html>`;
}
