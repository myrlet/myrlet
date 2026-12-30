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
  let timer;
  let segmenter;

  function escapeHtml(value) {
    return value.replace(/[&<>"']/g, (char) => ({
      '&': '&amp;',
      '<': '&lt;',
      '>': '&gt;',
      '"': '&quot;',
      "'": '&#39;',
    }[char]));
  }

  // Keep CLI flags, paths and identifiers literal. A change of script is a
  // word boundary even without spaces, e.g. "Worker管理" or "Task工作流".
  function tokensFor(query) {
    const terms = new Set();
    for (const part of query.match(/\p{Script=Han}+|[^\s\p{Script=Han}，。；、]+/gu) || []) {
      if (Intl.Segmenter && /^\p{Script=Han}/u.test(part)) {
        segmenter ??= new Intl.Segmenter('zh', { granularity: 'word' });
        for (const { segment } of segmenter.segment(part)) terms.add(segment);
      } else terms.add(part);
    }
    return [...terms];
  }

  function prepare(page) {
    if (typeof page.slug !== 'string' || !/^[\p{L}\p{N}_-]+$/u.test(page.slug) ||
        typeof page.section !== 'string') throw new Error('Invalid search result');
    const body = page.text.startsWith(page.title) ? page.text.slice(page.title.length).trim() : page.text;
    return {
      page, body,
      title: page.title.toLowerCase(),
      headings: page.headings.map(h => ({ ...h, lower: h.text.toLowerCase() })),
      text: body.toLowerCase(),
    };
  }

  function highlighter(tokens) {
    // Match literal terms on raw text; escape every fragment before adding markup.
    const terms = [...tokens].sort((a, b) => b.length - a.length);
    const pattern = new RegExp(`(${terms.map(t => t.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|')})`, 'iu');
    return text => text.split(pattern).map((part, i) =>
      i % 2 ? `<mark>${escapeHtml(part)}</mark>` : escapeHtml(part)
    ).join('');
  }

  function snippet({ body, text }, phrase, tokens) {
    let index = text.indexOf(phrase);
    if (index < 0) {
      for (const term of tokens) {
        const found = text.indexOf(term);
        if (found >= 0 && (index < 0 || found < index)) index = found;
      }
    }
    // Avoid cut-off words at either end, without forcing spaces into Han text.
    let start = Math.max(0, index - 45);
    let end = Math.min(body.length, start + 145);
    const splitWord = i => /[a-z0-9]/i.test(body.charAt(i - 1)) && /[a-z0-9]/i.test(body.charAt(i));
    const limit = Math.min(body.length, end + 16);
    while (start > index - 61 && splitWord(start)) start--;
    while (end < limit && splitWord(end)) end++;
    return `${start ? '…' : ''}${body.slice(start, end).trim()}${end < body.length ? '…' : ''}`;
  }

  function load() {
    if (!loading) {
      loading = fetch(new URL('search-index.json', window.location.href), { cache: 'no-cache' })
        .then((response) => {
          if (!response.ok) throw new Error(`search index ${response.status}`);
          return response.json();
        })
        .then((data) => {
          if (!Array.isArray(data.pages)) throw new Error('Invalid search index');
          pages = data.pages.map(prepare);
          return pages;
        })
        .catch(() => {
          loading = null; // Retry on the next open, not on every keystroke.
        });
    }
    return loading;
  }

  function run(phrase, tokens) {
    const hits = [];
    for (const entry of pages) {
      const { title, headings, text } = entry;
      let score = 0;
      for (const token of tokens) {
        if (title.includes(token)) score += 100;
        else if (headings.some(h => h.lower.includes(token))) score += 45;
        else if (text.includes(token)) score += 12;
        else { score = 0; break; }
      }
      if (!score) continue;
      const heading = !title.includes(phrase) && headings.find(h => h.lower.includes(phrase));
      if (title === phrase) score += 200;
      else if (title.startsWith(phrase)) score += 80;
      else if (title.includes(phrase)) score += 60;
      else if (heading) score += 45;
      else {
        const position = text.indexOf(phrase);
        if (position >= 0) score += 25 + Math.max(0, 40 - position / 2);
      }
      hits.push({ entry, score, heading });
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
    clearTimeout(timer);
    timer = undefined;
    results.inert = false;
    const term = query.slice(0, 256).trim();
    const phrase = term.toLowerCase().replace(/\s+/g, ' ');
    const tokens = pages && term ? tokensFor(phrase) : [];
    const current = tokens.length ? run(phrase, tokens) : [];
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
    const highlight = highlighter(tokens);
    results.innerHTML = current
      .map(({ entry, heading }, i) => {
        const { page } = entry;
        const path = page.slug === 'index' ? './' : `./${page.slug}`;
        const href = heading ? path + '#' + encodeURIComponent(heading.id) : path;
        return `<a class="search-result" id="search-result-${i}" role="option" tabindex="-1" aria-selected="${i === active}" href="${href}" data-index="${i}">
          <div class="search-result-title">${highlight(heading ? heading.text : page.title)}</div>
          <div class="search-result-meta">${escapeHtml(heading ? page.title : page.section)}</div>
          ${heading ? '' : `<div class="search-result-snippet">${highlight(snippet(entry, phrase, tokens))}</div>`}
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
    if (pages) return render('');
    const pending = load();
    render('');
    await pending;
    if (dialog.open) render(input.value);
  }

  openBtn.addEventListener('click', open);
  dialog.querySelector('.search-close').addEventListener('click', () => dialog.close());

  function schedule(event) {
    clearTimeout(timer);
    timer = undefined;
    if (!input.value || !pages) return render(input.value);
    // Stale links must not be clickable while typing or composing a character.
    results.inert = true;
    input.removeAttribute('aria-activedescendant');
    if (!event.isComposing) timer = setTimeout(() => render(input.value), 75);
  }
  input.addEventListener('input', schedule);
  input.addEventListener('compositionend', schedule);

  input.addEventListener('keydown', (event) => {
    if (event.isComposing || event.keyCode === 229) return;
    if (timer !== undefined && ['ArrowDown', 'ArrowUp', 'Enter'].includes(event.key)) render(input.value);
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
        dialog.close();
        link.click();
      }
    }
  });

  dialog.addEventListener('click', (event) => {
    if (event.target === dialog || event.target.closest('.search-result')) dialog.close();
  });

  dialog.addEventListener('close', () => {
    if (dialog.open) return;
    clearTimeout(timer);
    timer = undefined;
    input.setAttribute('aria-expanded', 'false');
    input.removeAttribute('aria-activedescendant');
  });

  document.addEventListener('keydown', (event) => {
    if (!event.isComposing && !event.repeat && (event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      if (dialog.open) dialog.close();
      else open();
    }
  });
})();
