(() => {
  const chapters = [...document.querySelectorAll('main section')];
  const links = document.querySelectorAll('nav a[href^="#"]');
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
  const themeColors = document.querySelectorAll('meta[name="theme-color"]');
  function matchPageColor() {
    // Match mobile browser chrome and the overscroll area to the selected theme.
    const paper = getComputedStyle(document.body).getPropertyValue('--paper').trim();
    themeColors.forEach(meta => { meta.content = paper; });
    document.documentElement.style.backgroundColor = paper;
  }
  new MutationObserver(matchPageColor).observe(document.documentElement, { attributeFilter: ['data-theme'] });

  const deck = document.querySelector('main');
  const parentChapter = { machines: 'native', workspace: 'workflow' };
  const menu = document.querySelector('.mobile-nav');
  const chapterFor = hash => chapters.find(section => `#${section.id}` === hash);
  let active;

  function showChapter(current, pace = 0) {
    if (!current || current === active) return;
    const previous = active;
    deck.style.removeProperty('translate');
    const direction = chapters.indexOf(current) > chapters.indexOf(previous) ? 1 : -1;
    const moveFocus = previous?.contains(document.activeElement) || menu.contains(document.activeElement);
    active = current;
    for (const section of chapters) section.hidden = section !== current;
    menu.open = false;
    deck.scrollTop = 0;
    document.body.dataset.scene = current.id;
    matchPageColor();
    for (const link of links) {
      const id = link.closest('.sections') ? parentChapter[current.id] || current.id : current.id;
      if (link.hash === `#${id}`) link.setAttribute('aria-current', 'location');
      else link.removeAttribute('aria-current');
    }
    const marker = document.querySelector('.pager [aria-current]');
    const number = String(chapters.indexOf(current) + 1).padStart(2, '0');
    document.querySelector('.page-name').textContent = `${number}  /  ${marker.title}`;
    if (moveFocus) current.focus({ preventScroll: true });
    if (!previous) return;
    deck.dispatchEvent(new CustomEvent('chapterchange', { detail: { pace } }));
    if (!reducedMotion.matches && pace) {
      deck.animate([
        { opacity: .15, transform: `translateY(${direction * 28}px)` },
        { opacity: 1, transform: 'none' },
      ], { duration: 260, easing: getComputedStyle(deck).getPropertyValue('--ease-out') });
    }
  }

  function goTo(current, pace = 2.6, push = false) {
    if (!current) return;
    if (current === active) {
      deck.scrollTop = 0;
      return;
    }
    const hash = `#${current.id}`;
    if (push) history.pushState(null, '', hash);
    else history.replaceState(null, '', hash);
    showChapter(current, pace);
  }
  function step(direction, pace) {
    goTo(chapters[chapters.indexOf(active) + direction], pace);
  }
  function canReadMore(direction) {
    return direction > 0 ? deck.scrollTop + deck.clientHeight < active.offsetHeight - 1 : deck.scrollTop > 1;
  }
  function followLocation() {
    showChapter(chapterFor(location.hash) || chapters[0], 2.6);
  }
  followLocation();
  window.addEventListener('hashchange', followLocation);

  // One wheel burst turns one page. Ignore its momentum tail, but accept a
  // reversal immediately, even while the previous formation is still moving.
  const threshold = 24;
  let lastWheel = 0, distance = 0, direction = 0, reading = false;
  window.addEventListener('wheel', event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || menu.open || event.defaultPrevented ||
        window.visualViewport?.scale > 1 ||
        Math.abs(event.deltaX) >= Math.abs(event.deltaY)) return;
    const now = performance.now();
    const sign = Math.sign(event.deltaY);
    if (now - lastWheel > 160 || sign !== direction) {
      direction = sign;
      reading = canReadMore(sign);
      distance = 0;
    }
    lastWheel = now;
    if (reading && canReadMore(sign)) return;
    event.preventDefault();
    if (reading || distance >= threshold) return;
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? deck.clientHeight : 1;
    const amount = Math.abs(event.deltaY) * unit;
    distance += amount;
    if (distance >= threshold) step(sign, Math.min(3.5, 1.4 + amount / 30));
  }, { passive: false });

  let swipe;
  deck.addEventListener('touchstart', event => {
    deck.style.removeProperty('translate');
    swipe = null;
    if (event.touches.length !== 1 || event.target.closest('select, button') ||
        window.visualViewport?.scale > 1 || menu.open) return;
    const { clientX, clientY } = event.touches[0];
    swipe = {
      clientX, clientY, time: performance.now(),
      up: active !== chapters[0] && !canReadMore(-1),
      down: active !== chapters.at(-1) && !canReadMore(1),
    };
  }, { passive: true });
  deck.addEventListener('touchmove', event => {
    if (!swipe || reducedMotion.matches) return;
    const touch = event.touches[0];
    const dy = swipe.clientY - touch.clientY;
    if (Math.abs(dy) <= Math.abs(swipe.clientX - touch.clientX) || !(dy > 0 ? swipe.down : swipe.up)) {
      deck.style.removeProperty('translate');
      return;
    }
    deck.style.translate = `0 ${Math.max(-52, Math.min(52, -dy * .35))}px`;
  }, { passive: true });
  function release(event) {
    if (!swipe) return;
    const start = swipe;
    swipe = null;
    deck.style.removeProperty('translate');
    if (event.type === 'touchcancel' || window.getSelection()?.type === 'Range') return;
    const touch = event.changedTouches[0];
    const dy = start.clientY - touch.clientY;
    if (Math.abs(dy) < 36 || Math.abs(dy) < Math.abs(start.clientX - touch.clientX)) return;
    if (dy > 0 ? start.down : start.up) {
      step(Math.sign(dy), Math.min(3.5, 1.4 + 2 * Math.abs(dy) / (performance.now() - start.time)));
    }
  }
  deck.addEventListener('touchend', release);
  deck.addEventListener('touchcancel', release);

  document.addEventListener('keydown', event => {
    if (event.altKey || event.ctrlKey || event.metaKey || menu.open || event.defaultPrevented ||
        event.target.closest('select, input, textarea, [contenteditable]')) return;
    if (event.key === ' ' && event.target.closest('button, summary')) return;
    const next = ['ArrowDown', 'PageDown', 'ArrowRight'].includes(event.key) || (event.key === ' ' && !event.shiftKey);
    const prev = ['ArrowUp', 'PageUp', 'ArrowLeft'].includes(event.key) || (event.key === ' ' && event.shiftKey);
    if (!next && !prev && event.key !== 'Home' && event.key !== 'End') return;
    event.preventDefault();
    if (event.key === 'Home' || event.key === 'End') {
      goTo(event.key === 'Home' ? chapters[0] : chapters.at(-1), 0);
      return;
    }
    const sign = next ? 1 : -1;
    if (canReadMore(sign) && event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') {
      const amount = event.key.startsWith('Arrow') ? 48 : deck.clientHeight * .6;
      deck.scrollBy({ top: sign * amount });
    } else if (!event.repeat) step(sign, 0);
  });

  // The request and the outcome describe a single example across two chapters.
  const example = document.getElementById('example');
  const brief = document.getElementById('brief');
  const steps = document.querySelectorAll('.story span');
  const report = document.querySelectorAll('.report > *');
  const examples = {
    code: {
      brief: brief.textContent,
      steps: [...steps].map(step => step.textContent),
      report: [...report].map(field => field.textContent),
    },
    research: {
      brief: '“Can we cut storage costs?”',
      steps: [
        'Asks one worker to price both plans and another to check the fine print.',
        'Calculates storage and retrieval fees on the machine that holds your usage logs.',
        'Checks the public contracts for restore guarantees without access to the logs.',
      ],
      report: [
        'The cheaper plan leaves a question open.',
        'The first provider costs less, even with retrieval fees. Its contract gives no deadline for a full restore. Your agent flags that question for your next call.',
        'Open the task in the Web UI to download the comparison and read both contracts.',
      ],
    },
    operations: {
      brief: '“Did last night’s backup finish?”',
      steps: [
        'Requests a read-only check from a worker inside your private network.',
        'Finds a skipped volume and returns a redacted excerpt from the backup log.',
        'Compares the excerpt with the runbook and spots a quota warning.',
      ],
      report: [
        'One volume was skipped.',
        'The archive ran out of space. Your agent asks whether to raise the quota before tonight’s backup. The storage limit stays unchanged until you decide.',
        'Find the question in your operator inbox and the redacted log on the task.',
      ],
    },
  };
  function showExample() {
    const current = examples[example.value];
    brief.textContent = current.brief;
    steps.forEach((step, i) => { step.textContent = current.steps[i]; });
    report.forEach((field, i) => { field.textContent = current.report[i]; });
  }
  example.addEventListener('change', showExample);
  document.querySelector('.next-example').addEventListener('click', event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    example.selectedIndex = (example.selectedIndex + 1) % example.length;
    showExample();
  });

  const preset = document.getElementById('preset');
  const prompt = document.getElementById('prompt-text');
  const copy = document.getElementById('copy-prompt-btn');
  const presets = {
    local: prompt.textContent,
    docker: 'Read https://github.com/myrlet/myrlet/blob/main/docs/guides/deployment.md. Help me deploy Myrlet with Docker, an isolated Worker and verified TLS. Confirm the target environment with me before making changes.',
    audit: 'Read docs/architecture/README.md and docs/architecture/authorization.md in https://github.com/myrlet/myrlet. Explain task ownership, permissions and which isolation responsibilities remain with the operator.',
    skill: 'Install the complete skills/myrlet directory from https://github.com/myrlet/myrlet into your agent skill directory. Check the CLI setup and explain how you would delegate a task to an authorized Worker.',
  };
  function showPrompt() {
    prompt.textContent = presets[preset.value];
    copy.textContent = 'Copy prompt';
  }
  preset.addEventListener('change', showPrompt);
  window.addEventListener('pageshow', () => {
    showExample();
    showPrompt();
  });

  let reset;
  copy.addEventListener('click', async () => {
    const text = prompt.textContent;
    try {
      await navigator.clipboard.writeText(text);
      if (text !== prompt.textContent) return;
      copy.textContent = 'Copied';
    } catch {
      if (text !== prompt.textContent) return;
      window.getSelection().selectAllChildren(prompt);
      copy.textContent = 'Selected for copy';
    }
    clearTimeout(reset);
    reset = setTimeout(() => { copy.textContent = 'Copy prompt'; }, 2000);
  });

  document.body.classList.add('interactive');
  document.addEventListener('click', event => {
    const link = event.target.closest('a[href^="#"]');
    if (link && !event.defaultPrevented && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) {
      event.preventDefault();
      goTo(chapterFor(link.hash), event.detail ? 2.6 : 0, true);
    }
    if (!menu.contains(event.target) || link) menu.open = false;
  });
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && menu.open) {
      menu.open = false;
      menu.querySelector('summary').focus();
    }
  });
})();
