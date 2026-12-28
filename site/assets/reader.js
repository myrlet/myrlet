(() => {
  const sidebar = document.getElementById('docs-sidebar');
  const toggle = document.getElementById('docs-sidebar-toggle');
  const compact = document.querySelector('.compact-toc');
  function setOpen(open) {
    sidebar.dataset.open = String(open);
    toggle.setAttribute('aria-expanded', String(open));
    if (open && compact) compact.open = false;
  }
  toggle.addEventListener('click', () => setOpen(sidebar.dataset.open !== 'true'));
  matchMedia('(max-width: 840px)').addEventListener('change', () => setOpen(false));
  if (compact) {
    matchMedia('(max-width: 1150px)').addEventListener('change', () => { compact.open = false; });
    compact.addEventListener('toggle', () => { if (compact.open) setOpen(false); });
    compact.addEventListener('click', event => {
      if (event.target.closest('a')) compact.open = false;
    });
  }
  document.addEventListener('keydown', event => {
    if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing || document.querySelector('dialog[open]')) return;
    if (sidebar.dataset.open === 'true') {
      setOpen(false);
      toggle.focus();
    } else if (compact?.open) {
      compact.open = false;
      compact.querySelector('summary').focus();
    }
  });

  // Each outline is generated from the same ordered h2/h3 list. Jumping by
  // hash or scrollbar can skip many headings in either direction.
  const headings = [...document.querySelectorAll('.doc-prose h2, .doc-prose h3')];
  if (headings.length) {
    const outlines = [document.querySelectorAll('.toc-nav a'), compact.querySelectorAll('nav a')];
    const tools = document.querySelector('.doc-tools');
    let current = -1, pending = 0;
    function trackHeading() {
      pending = 0;
      const line = parseFloat(getComputedStyle(headings[0]).scrollMarginTop) + 1;
      let low = 0, high = headings.length;
      while (low + 1 < high) {
        const mid = (low + high) >> 1;
        if (headings[mid].getBoundingClientRect().top <= line) low = mid;
        else high = mid;
      }
      // A short final section cannot scroll all the way up to the reading line.
      if (scrollY > 0 && scrollY + innerHeight >= document.documentElement.scrollHeight - 1) {
        const target = document.querySelector('.doc-prose :is(h2, h3):target');
        low = target && target.getBoundingClientRect().top >= line - 1 ? headings.indexOf(target) : headings.length - 1;
      }
      if (current === low) return;
      for (const links of outlines) {
        links[current]?.classList.remove('is-active');
        links[current]?.removeAttribute('aria-current');
        links[low].classList.add('is-active');
        links[low].setAttribute('aria-current', 'location');
      }
      current = low;
      revealHeading();
    }
    function revealHeading() {
      // Pan only the sticky rail, never the article or a keyboard user's focus.
      const active = outlines[0][current];
      if (!active?.offsetHeight || tools.contains(document.activeElement)) return;
      const top = active.offsetTop - 12, bottom = active.offsetTop + active.offsetHeight + 12;
      if (top < tools.scrollTop) tools.scrollTop = top;
      else if (bottom > tools.scrollTop + tools.clientHeight) tools.scrollTop = bottom - tools.clientHeight;
    }
    function schedule() {
      if (!pending) pending = requestAnimationFrame(trackHeading);
    }
    window.addEventListener('scroll', schedule, { passive: true });
    window.addEventListener('resize', () => { schedule(); revealHeading(); });
    window.addEventListener('hashchange', schedule);
    document.fonts.ready.then(schedule);
  }

  // Only add a tab stop when there is more content to pan to.
  const overflow = new ResizeObserver(entries => {
    for (const { target } of entries) {
      if (target.scrollWidth > target.clientWidth) target.tabIndex = 0;
      else target.removeAttribute('tabindex');
    }
  });
  document.querySelectorAll('.code-block pre, .table-wrap').forEach(el => overflow.observe(el));
})();
