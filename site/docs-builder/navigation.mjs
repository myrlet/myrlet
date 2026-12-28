import { escapeHtml } from './html.mjs';
import { relativeUrl } from './links.mjs';

function buildSidebar(currentItem, { sections, localeItems }, githubRepo) {
  const groups = sections
    .filter((sec) => sec.locale.name === currentItem.locale.name)
    .flatMap((sec) => sec.groups)
    .map((group) => {
      const guideLinks = group.items
        .map((item) => {
          const active = item === currentItem ? ' is-active' : '';
          const aria = item === currentItem ? ' aria-current="page"' : '';
          return `<a class="side-link${active}" href="${escapeHtml(relativeUrl(currentItem, item))}"${aria}>${escapeHtml(item.title)}</a>`;
        })
        .join('\n');
      const crossLinks = group.links
        .map((link) => {
          const target = (localeItems.get(link.locale || 'en') || []).find(
            (entry) => entry.slug === link.slug
          );
          if (!target) return '';
          return `<a class="side-link side-link-other-locale" href="${escapeHtml(relativeUrl(currentItem, target))}" hreflang="${escapeHtml(target.locale.htmlLang)}" lang="${escapeHtml(target.locale.htmlLang)}">${escapeHtml(link.title)}&#8288;<span class="side-external-mark" aria-hidden="true">&nbsp;↗</span></a>`;
        })
        .filter(Boolean)
        .join('\n');
      const links = [guideLinks, crossLinks].filter(Boolean).join('\n');
      return `<div class="side-group"><div class="side-title">${escapeHtml(group.title)}</div>${links}</div>`;
    });

  const reference = currentItem.locale.reference;
  if (reference) {
    const links = reference.links
      .map(
        (link) =>
          `<a class="side-link side-link-external" href="${escapeHtml(`${githubRepo}/${link.path}`)}" target="_blank" rel="noopener noreferrer">${escapeHtml(link.title)}&#8288;<span class="side-external-mark" aria-hidden="true">&nbsp;↗</span></a>`
      )
      .join('\n');
    groups.push(
      `<div class="side-group side-group-reference"><div class="side-title">${escapeHtml(reference.title)}</div>${links}</div>`
    );
  }
  return groups.join('\n');
}

// Use the same counterparts for the language switch and alternate metadata.
function translations(item, localeItems) {
  if (item.unpaired) return [];
  return [...localeItems.values()]
    .map(items => items.find(entry => entry.slug === item.slug))
    .filter(Boolean);
}

function languageSwitchHtml(item, counterparts) {
  if (!counterparts.length) return '';
  const links = counterparts
    .map((target) => {
      const info = target.locale;
      const active = info.name === item.locale.name;
      const attrs = active
        ? ' class="lang-link is-active" aria-current="page"'
        : ' class="lang-link"';
      return `<a${attrs} href="${escapeHtml(relativeUrl(item, target))}" hreflang="${escapeHtml(info.htmlLang)}" lang="${escapeHtml(info.htmlLang)}">${escapeHtml(info.languageName)}</a>`;
    })
    .join('');
  return `<nav class="lang-switch" aria-label="${escapeHtml(item.locale.chrome.langSwitchLabel)}">${links}</nav>`;
}

export function renderNavigation(item, toc, guides, githubRepo) {
  const { localeItems } = guides;
  const chrome = item.locale.chrome;
  const localeOrder = localeItems.get(item.locale.name);
  const idx = localeOrder.indexOf(item);
  const prev = idx > 0 ? localeOrder[idx - 1] : null;
  const next = idx < localeOrder.length - 1 ? localeOrder[idx + 1] : null;
  const sidebarHtml = buildSidebar(item, guides, githubRepo);
  const counterparts = translations(item, localeItems);
  const languageHtml = languageSwitchHtml(item, counterparts);
  const indexItem = localeOrder.find((entry) => entry.slug === 'index') || localeOrder[0];
  const docsHref = relativeUrl(item, indexItem);

  const tocHtml =
    toc.length > 0
      ? toc
          .map(
            (h) =>
              `<a class="toc-link toc-l${h.level}" href="#${escapeHtml(h.id)}">${escapeHtml(h.text)}</a>`
          )
          .join('\n')
      : `<span class="toc-empty">${escapeHtml(chrome.singleSection)}</span>`;

  const pagerHtml = `<nav class="doc-pager" aria-label="${escapeHtml(chrome.pagerAria)}">
    ${prev ? `<a class="pager-card" href="${escapeHtml(relativeUrl(item, prev))}"><span class="pager-dir">${escapeHtml(chrome.previous)}</span><span class="pager-title">${escapeHtml(prev.title)}</span></a>` : '<span></span>'}
    ${next ? `<a class="pager-card pager-next" href="${escapeHtml(relativeUrl(item, next))}"><span class="pager-dir">${escapeHtml(chrome.next)}</span><span class="pager-title">${escapeHtml(next.title)}</span></a>` : '<span></span>'}
  </nav>`;

  return { counterparts, sidebarHtml, languageHtml, docsHref, tocHtml, pagerHtml };
}
