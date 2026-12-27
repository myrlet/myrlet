(() => {
  const dialog = document.getElementById('search-dialog');
  const openBtn = document.getElementById('search-open');
  const input = document.getElementById('search-input');
  const results = document.getElementById('search-results');
  const status = document.getElementById('search-status');
  if (!dialog || !openBtn || !input || !results || !status) return;

  // The builder injects the active locale's copy; keep English as the fallback
  // so search.js still works if it is opened outside a generated page.
  const defaultStrings = {
    loading: 'Loading index…',
    unavailable: 'Search is unavailable. Reopen search to retry.',
    empty: 'Type to search the guides and their commands.',
    noMatchesTemplate: 'No matches for “{query}”.',
  };
  const strings = Object.assign({}, defaultStrings, window.__MYRLET_DOCS_I18N__ || {});
  const noMatches = (query) => strings.noMatchesTemplate.replace('{query}', () => query);

  const isMac = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent);
  const shortcut = isMac ? '⌘K' : 'Ctrl K';
  const shortcutKbd = openBtn.querySelector('.search-kbd');
  if (shortcutKbd) shortcutKbd.textContent = shortcut;
  openBtn.setAttribute('aria-keyshortcuts', isMac ? 'Meta+K' : 'Control+K');

  let pages = null;
  let loading = null;
  let active = -1;

  function escapeHtml(value) {
    return value.replace(/[&<>"']/g, (char) => ({
      '&': '&amp;',
      '<': '&lt;',
      '>': '&gt;',
      '"': '&quot;',
      "'": '&#39;',
    }[char]));
  }

  function tokensFor(query) {
    return query.toLowerCase().split(/\s+/).filter(Boolean);
  }

  function highlighter(tokens) {
    // Match literal terms on raw text; escape every fragment before adding markup.
    const terms = [...new Set(tokens)].sort((a, b) => b.length - a.length);
    const pattern = new RegExp(`(${terms.map(t => t.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|')})`, 'iu');
    return text => text.split(pattern).map((part, i) =>
      i % 2 ? `<mark>${escapeHtml(part)}</mark>` : escapeHtml(part)
    ).join('');
  }

  function snippet({ text, title }, tokens) {
    if (text.startsWith(title)) text = text.slice(title.length).trim();
    const lower = text.toLowerCase();
    let index = -1;
    for (const token of tokens) {
      const found = lower.indexOf(token);
      if (found !== -1 && (index === -1 || found < index)) index = found;
    }
    if (index === -1) {
      return `${text.slice(0, 140).trim()}${text.length > 140 ? '…' : ''}`;
    }
    const start = Math.max(0, index - 55);
    const end = Math.min(text.length, index + 100);
    return `${start > 0 ? '…' : ''}${text.slice(start, end).trim()}${end < text.length ? '…' : ''}`;
  }

  function load() {
    if (pages) return Promise.resolve(pages);
    if (!loading) {
      loading = fetch(new URL('search-index.json', window.location.href), { cache: 'no-cache' })
        .then((response) => {
          if (!response.ok) throw new Error(`search index ${response.status}`);
          return response.json();
        })
        .then((data) => {
          if (!Array.isArray(data.pages)) throw new Error('Invalid search index');
          pages = data.pages;
          return pages;
        })
        .catch(() => {
          loading = null; // Retry on the next open, not on every keystroke.
        });
    }
    return loading;
  }

  function run(query) {
    const tokens = tokensFor(query);
    if (tokens.length === 0) return [];
    const phrase = query.trim().toLowerCase();
    const hits = [];

    for (const page of pages) {
      const title = page.title.toLowerCase();
      const headings = page.headings.map((heading) => heading.text.toLowerCase()).join(' ');
      const text = page.text.toLowerCase();
      let score = 0;
      let matched = true;

      for (const token of tokens) {
        let tokenScore = 0;
        if (title.includes(token)) tokenScore += 100;
        if (headings.includes(token)) tokenScore += 45;
        if (text.includes(token)) tokenScore += 12;
        if (tokenScore === 0) {
          matched = false;
          break;
        }
        score += tokenScore;
      }

      if (!matched) continue;
      if (text.includes(phrase)) score += 25;
      hits.push({ page, score });
    }

    return hits.sort((a, b) => b.score - a.score).slice(0, 8);
  }

  function select(index) {
    const items = results.querySelectorAll('.search-result');
    if (items.length === 0) return;
    active = (index + items.length) % items.length;
    items.forEach((item, i) => item.setAttribute('aria-selected', String(i === active)));
    input.setAttribute('aria-activedescendant', `search-result-${active}`);
    items[active].scrollIntoView({ block: 'nearest' });
  }

  function render(query) {
    const term = query.trim();
    const current = pages && term ? run(term) : [];
    active = current.length ? 0 : -1;
    results.hidden = !current.length;
    input.setAttribute('aria-expanded', String(!results.hidden));
    if (results.hidden) {
      input.removeAttribute('aria-activedescendant');
      results.replaceChildren();
      status.textContent = !pages ? (loading ? strings.loading : strings.unavailable)
        : term ? noMatches(term) : strings.empty;
      return;
    }

    status.textContent = '';
    const tokens = tokensFor(term);
    const highlight = highlighter(tokens);
    results.innerHTML = current
      .map(({ page }, i) => {
        const href = page.slug === 'index' ? './' : `./${page.slug}`;
        return `<a class="search-result" id="search-result-${i}" role="option" tabindex="-1" aria-selected="${i === active}" href="${href}" data-index="${i}">
          <div class="search-result-title">${highlight(page.title)}</div>
          <div class="search-result-meta">${escapeHtml(page.section)}</div>
          <div class="search-result-snippet">${highlight(snippet(page, tokens))}</div>
        </a>`;
      })
      .join('');
    results.scrollTop = 0;
    input.setAttribute('aria-activedescendant', 'search-result-0');
  }

  async function open() {
    if (dialog.open) return;
    dialog.showModal();
    input.value = '';
    input.focus();
    const pending = load();
    render('');
    await pending;
    if (dialog.open) render(input.value);
  }

  openBtn.addEventListener('click', open);
  dialog.querySelector('.search-close').addEventListener('click', () => dialog.close());

  input.addEventListener('input', () => render(input.value));

  input.addEventListener('keydown', (event) => {
    if (event.isComposing) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      dialog.close();
    } else if (event.key === 'ArrowDown') {
      event.preventDefault();
      select(active + 1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      select(active - 1);
    } else if (event.key === 'Enter' && active >= 0) {
      const link = results.querySelector(`.search-result[data-index="${active}"]`);
      if (link) {
        event.preventDefault();
        link.click();
        dialog.close();
      }
    }
  });

  dialog.addEventListener('click', (event) => {
    if (event.target === dialog) dialog.close();
  });

  dialog.addEventListener('close', () => {
    input.setAttribute('aria-expanded', 'false');
    input.removeAttribute('aria-activedescendant');
  });

  document.addEventListener('keydown', (event) => {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      if (dialog.open) dialog.close();
      else open();
    }
  });

  if ('requestIdleCallback' in window) {
    window.requestIdleCallback(() => load());
  } else {
    window.setTimeout(load, 1200);
  }
})();
