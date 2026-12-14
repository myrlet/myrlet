(() => {
  const chapters = [...document.querySelectorAll('main section')];
  const links = document.querySelectorAll('header nav a[href^="#"]');
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
  const themeColors = document.querySelectorAll('meta[name="theme-color"]');
  function matchPageColor() {
    // Match mobile browser chrome and the overscroll area to the selected theme.
    const paper = getComputedStyle(document.body).getPropertyValue('--paper').trim();
    themeColors.forEach(meta => { meta.content = paper; });
    document.documentElement.style.backgroundColor = paper;
  }
  new MutationObserver(matchPageColor).observe(document.documentElement, { attributeFilter: ['data-theme'] });

  let active;
  function updateChapter() {
    // Read the untransformed section edges. Only the artwork and text settle,
    // so the browser keeps full control of scroll position and momentum.
    const middle = scrollY + innerHeight / 2;
    const current = chapters.findLast(section => section.offsetTop <= middle) || chapters[0];
    if (active !== current) active?.style.removeProperty('translate');
    active = current;
    const delta = scrollY - current.offsetTop;
    const range = Math.min(120, innerHeight * 0.15);
    const t = Math.abs(delta) / range;
    // The document edges already stop naturally. Ease only the two interior
    // chapters toward their reading positions, with no timer or hard stop.
    const interior = current !== chapters[0] && current !== chapters.at(-1);
    const align = interior && !reducedMotion.matches && t < 1 && current.offsetHeight <= innerHeight + 1;
    const offset = align ? delta * (1 - t * t * (3 - 2 * t)) : 0;
    current.style.translate = offset ? `0 ${offset}px` : '';
    if (document.body.dataset.scene === current.id) return;
    document.body.dataset.scene = current.id;
    matchPageColor();
    for (const link of links) {
      const inExample = current.id === 'workspace' && link.closest('.sections');
      if (link.hash === (inExample ? '#workflow' : `#${current.id}`)) link.setAttribute('aria-current', 'location');
      else link.removeAttribute('aria-current');
    }
  }

  updateChapter();
  window.addEventListener('scroll', updateChapter, { passive: true });
  window.addEventListener('resize', updateChapter);
  reducedMotion.addEventListener('change', updateChapter);
  new ResizeObserver(updateChapter).observe(document.querySelector('main'));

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
        'The first provider costs less, even with retrieval fees. Its contract gives no deadline for a full restore. Pi flags that question for your next call.',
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
        'The archive ran out of space. Pi asks whether to raise the quota before tonight’s backup. The storage limit stays unchanged until you decide.',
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
  document.querySelector('.alternative').addEventListener('click', event => {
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
  const menu = document.querySelector('.mobile-nav');
  document.addEventListener('click', (event) => {
    if (!menu.contains(event.target) || event.target.closest('a')) menu.open = false;
  });
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && menu.open) {
      menu.open = false;
      menu.querySelector('summary').focus();
    }
  });
})();
