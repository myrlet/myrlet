(() => {
  const chapters = [...document.querySelectorAll('main section')];
  const links = document.querySelectorAll('header nav a[href^="#"]');
  const counter = document.querySelector('.counter span');
  function updateChapter() {
    const middle = window.innerHeight / 2;
    const current = chapters.findLast(section => section.getBoundingClientRect().top <= middle) || chapters[0];
    if (document.body.dataset.scene === current.id) return;
    document.body.dataset.scene = current.id;
    counter.textContent = String(chapters.indexOf(current) + 1).padStart(2, '0');
    for (const link of links) {
      if (link.hash === `#${current.id}`) link.setAttribute('aria-current', 'location');
      else link.removeAttribute('aria-current');
    }
  }
  updateChapter();
  window.addEventListener('scroll', updateChapter, { passive: true });
  window.addEventListener('resize', updateChapter);
  new ResizeObserver(updateChapter).observe(document.querySelector('main'));

  // Keep the handoff and the result in sync in both scroll directions.
  const steps = document.querySelectorAll('.story span');
  const report = document.querySelectorAll('.report > *');
  const examples = {
    code: {
      steps: [...steps].map(step => step.textContent),
      report: [...report].map(field => field.textContent),
    },
    research: {
      steps: [
        'Asks for a cost estimate and a review of two storage providers.',
        'Models monthly costs from a sample of storage usage.',
        'Checks both providers’ terms for recovery guarantees.',
      ],
      report: [
        'The cheaper plan leaves one question open.',
        'Provider A costs less at current usage. Its terms leave out the time for a full restore. Pi flagged that question for your next call.',
        'Service terms　/　cost-comparison.csv',
      ],
    },
    operations: {
      steps: [
        'Requests a read-only check of last night’s backups.',
        'Finds a skipped volume and returns a redacted log excerpt.',
        'Compares the excerpt with the runbook and spots a quota warning.',
      ],
      report: [
        'The nightly backup skipped one volume.',
        'The archive volume hit its storage limit. Pi left a note in the operator inbox asking whether to increase the quota.',
        'Backup runbook　/　backup-log.txt',
      ],
    },
  };

  function wireChoices(key, select) {
    const buttons = document.querySelectorAll(`[data-${key}]`);
    buttons.forEach((button) => {
      button.addEventListener('click', () => {
        if (button.getAttribute('aria-pressed') === 'true') return;
        const value = button.dataset[key];
        buttons.forEach(item => item.setAttribute('aria-pressed', String(item.dataset[key] === value)));
        select(value);
      });
    });
  }

  wireChoices('example', key => {
    steps.forEach((step, i) => { step.textContent = examples[key].steps[i]; });
    report.forEach((field, i) => { field.textContent = examples[key].report[i]; });
  });

  const prompt = document.getElementById('prompt-text');
  const copy = document.getElementById('copy-prompt-btn');
  const presets = {
    local: prompt.textContent,
    docker: 'Read https://github.com/myrlet/myrlet/blob/main/docs/guides/deployment.md. Help me deploy Myrlet with Docker, an isolated Worker and verified TLS. Confirm the target environment with me before making changes.',
    audit: 'Read docs/architecture/README.md and docs/architecture/authorization.md in https://github.com/myrlet/myrlet. Explain task ownership, permissions and which isolation responsibilities remain with the operator.',
    skill: 'Install the complete skills/myrlet directory from https://github.com/myrlet/myrlet into your agent skill directory. Check the CLI setup and explain how you would delegate a task to an authorized Worker.',
  };
  wireChoices('preset', preset => {
    prompt.textContent = presets[preset];
    copy.textContent = 'Copy prompt';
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
