(() => {
  /* --------------------------------------------------------------------------
     1. Hero Interactive Broker Inspector
     -------------------------------------------------------------------------- */
  const taskData = {
    review: {
      id: 'ABCDEFGHJKMNPQRS',
      title: 'Independent review of JWT rotation',
      state: 'running',
      glyph: '●',
      worker: 'ABCDEFGHJKMNPQRT · slot-1',
      caps: ['docker', 'read-only'],
      progress: 'Round 2 · 3 of 4 known steps done',
      run: 'claude · 4,210 tok',
      traceLabel: 'Round 2 activity',
      trace: [
        ['seq 0', 'message: Inspecting base..head commits'],
        ['seq 6', 'toolCall: git diff 91f2a..c4e81 auth/'],
        ['seq 14', 'message: Found refresh-token race in revoke()'],
      ],
    },
    xcode: {
      id: 'ABCDEFGHJKMNPQRT',
      title: 'Verify iOS keychain migration',
      state: 'queued',
      glyph: '◌',
      worker: 'Awaiting eligible claim',
      caps: ['xcode'],
      progress: 'No progress reported yet',
      run: 'Pending harness launch',
      traceLabel: 'Hub readiness status',
      trace: [
        ['ready', 'All prerequisites finished'],
        ['match', '1 online worker advertises capability: xcode'],
        ['wakeup', 'Wake frame sent over outbound WSS'],
      ],
    },
    merge: {
      id: 'ABCDEFGHJKMNPQRV',
      title: 'Summarize findings for release PR',
      state: 'held',
      glyph: '◷',
      worker: 'Unclaimed',
      caps: [],
      progress: 'Waiting on prerequisites',
      run: 'Not started',
      traceLabel: 'Blocking dependencies (blockedBy)',
      trace: [
        ['dep 1', 'ABCDEFGHJKMNPQRS (running)'],
        ['dep 2', 'ABCDEFGHJKMNPQRT (queued)'],
        ['rule', 'Moves to queued automatically when both finish'],
      ],
    },
    patch: {
      id: 'ABCDEFGHJKMNPQRW',
      title: 'Prepare auth rotation patch',
      state: 'finished',
      glyph: '◎',
      worker: 'ABCDEFGHJKMNPQRV · slot-2',
      caps: ['mac-dev'],
      progress: '4 of 4 known steps done',
      run: 'codex · 6,420 tok · 84s',
      traceLabel: 'Stored Markdown Result (sha256: 8f3a91c)',
      trace: [
        ['result', 'Branch feat/jwt-rotation pushed (commit c4e81)'],
        ['sync', 'Result synced to Hub; readable if worker disconnects'],
        ['verdict', 'Handling ended (owner decides next action)'],
      ],
    },
  };

  const taskRows = document.querySelectorAll('.task-row');
  const inspId = document.getElementById('insp-id');
  const inspTitle = document.getElementById('insp-title');
  const inspPill = document.getElementById('insp-pill');
  const inspWorker = document.getElementById('insp-worker');
  const inspCaps = document.getElementById('insp-caps');
  const inspProgress = document.getElementById('insp-progress');
  const inspRun = document.getElementById('insp-run');
  const inspTraceLabel = document.getElementById('insp-trace-label');
  const inspTrace = document.getElementById('insp-trace');

  function selectTask(key) {
    const t = taskData[key];
    if (!t) return;
    inspId.textContent = t.id;
    inspTitle.textContent = t.title;
    inspPill.className = `pill pill-${t.state}`;
    inspPill.innerHTML = `<span class="pill-glyph">${t.glyph}</span>${t.state}`;
    inspWorker.textContent = t.worker;
    inspCaps.textContent = t.caps.join(', ') || 'none required';
    inspProgress.textContent = t.progress;
    inspRun.textContent = t.run;
    inspTraceLabel.textContent = t.traceLabel;
    inspTrace.innerHTML = t.trace
      .map(
        ([seq, msg]) =>
          `<div class="trace-line"><span class="trace-seq">${seq}</span><span>${msg}</span></div>`
      )
      .join('');

    taskRows.forEach((row) => {
      const active = row.dataset.task === key;
      row.classList.toggle('is-selected', active);
      row.setAttribute('aria-selected', String(active));
      row.setAttribute('tabindex', active ? '0' : '-1');
    });
  }

  const taskRowList = Array.from(taskRows);
  taskRowList.forEach((row, index) => {
    row.addEventListener('click', () => selectTask(row.dataset.task));
    row.addEventListener('keydown', (event) => {
      let nextIndex = -1;
      if (event.key === 'ArrowDown' || event.key === 'ArrowRight') {
        nextIndex = (index + 1) % taskRowList.length;
      } else if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') {
        nextIndex = (index - 1 + taskRowList.length) % taskRowList.length;
      } else if (event.key === 'Home') {
        nextIndex = 0;
      } else if (event.key === 'End') {
        nextIndex = taskRowList.length - 1;
      }
      if (nextIndex !== -1) {
        event.preventDefault();
        const nextRow = taskRowList[nextIndex];
        selectTask(nextRow.dataset.task);
        nextRow.focus();
      }
    });
  });

  /* --------------------------------------------------------------------------
     2. Honest Task Lifecycle Tabs
     -------------------------------------------------------------------------- */
  function taskExample(task, fields) {
    return { id: task.id, status: task.state, ...fields };
  }

  const stateData = {
    draft: {
      title: 'Draft captures a reusable definition',
      desc: 'A draft keeps its ID until a manual or scheduled trigger releases it. The Hub checks dependencies and creates a successor draft if repeat is set.',
      json: { id: 'ABCDEFGHJKMNPQRX', status: 'draft' },
    },
    held: {
      title: 'Held until prerequisites finish',
      desc: 'Submission authorizes execution immediately. If any declared dependency is not yet finished, the task stays held and exposes the exact blocking task IDs in blockedBy.',
      json: taskExample(taskData.merge, {
        blockedBy: [taskData.review, taskData.xcode].map(dependency => ({ taskId: dependency.id, status: dependency.state })),
        task: { routing: { requiredCapabilities: taskData.merge.caps } },
      }),
    },
    queued: {
      title: 'Queued for an eligible worker',
      desc: 'Once every prerequisite reports finished, the Hub moves the task to queued and wakes an approved online worker advertising all required capabilities.',
      json: taskExample(taskData.xcode, {
        blockedBy: [],
        task: { routing: { requiredCapabilities: taskData.xcode.caps } },
      }),
    },
    starting: {
      title: 'A claim reserves a slot',
      desc: 'The worker prepares the first prompt or a new input after idle. A rejected input creates no round.',
      json: { id: taskData.review.id, status: 'starting', slotId: 'slot-1', rounds: { observed: 0 } },
    },
    running: {
      title: 'A round begins when execution starts',
      desc: 'Steering and follow-ups stay in this round until the worker observes idle. Several native turns can contribute to the same round.',
      json: taskExample(taskData.review, { slotId: 'slot-1', rounds: { current: 2, settled: 1 } }),
    },
    idle: {
      title: 'Read the settled output and decide what comes next',
      desc: 'The worker has drained accepted work. An owner can append new input or close the task while control is available. The same claim and slot remain in place.',
      json: { id: taskData.review.id, status: 'idle', slotId: 'slot-1', controlAvailable: true, rounds: { current: null, settled: 2 } },
    },
    closing: {
      title: 'Close stops new input',
      desc: 'The worker drains accepted work and checks that execution has ended before releasing the slot. Automatic completion takes this path after settlement.',
      json: { id: taskData.review.id, status: 'closing', claimReleasedAtMs: null },
    },
    finished: {
      title: 'Finished means handling ended',
      desc: 'The claiming worker reports finished when harness handling ends. The owner reads the output and decides whether the work meets the goal.',
      json: taskExample(taskData.patch, { run: { executorKind: 'codex' } }),
    },
    cancelled: {
      title: 'Explicitly cancelled and terminal',
      desc: 'The task stays cancelled. A claimed slot remains occupied until the worker confirms execution ended. Dependent tasks stay held until edited or cancelled.',
      json: { id: 'ABCDEFGHJKMNPQRX', status: 'cancelled' },
    },
  };

  const stateTabs = document.querySelectorAll('.state-tab');
  const statePanel = document.getElementById('lifecycle-panel');
  const stTitle = document.getElementById('st-title');
  const stDesc = document.getElementById('st-desc');
  const stJson = document.getElementById('st-json');

  function selectState(key) {
    const s = stateData[key];
    if (!s) return;
    stTitle.textContent = s.title;
    stDesc.textContent = s.desc;
    stJson.textContent = JSON.stringify(s.json, null, 2);
    stateTabs.forEach((tab) => {
      const active = tab.dataset.state === key;
      tab.classList.toggle('is-active', active);
      tab.setAttribute('aria-selected', String(active));
      tab.setAttribute('tabindex', active ? '0' : '-1');
      if (active && statePanel && tab.id) {
        statePanel.setAttribute('aria-labelledby', tab.id);
      }
    });
  }

  selectState('draft');
  const stateTabList = Array.from(stateTabs);
  stateTabList.forEach((tab, index) => {
    tab.addEventListener('click', () => selectState(tab.dataset.state));
    tab.addEventListener('keydown', (event) => {
      let nextIndex = -1;
      if (event.key === 'ArrowRight' || event.key === 'ArrowDown') {
        nextIndex = (index + 1) % stateTabList.length;
      } else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') {
        nextIndex = (index - 1 + stateTabList.length) % stateTabList.length;
      } else if (event.key === 'Home') {
        nextIndex = 0;
      } else if (event.key === 'End') {
        nextIndex = stateTabList.length - 1;
      }
      if (nextIndex !== -1) {
        event.preventDefault();
        const nextTab = stateTabList[nextIndex];
        selectState(nextTab.dataset.state);
        nextTab.focus();
      }
    });
  });

  /* --------------------------------------------------------------------------
     3. AI-Native Agent Prompt Switcher
     -------------------------------------------------------------------------- */
  const presets = {
    local:
      'Read https://github.com/myrlet/myrlet (start with docs/guides/getting-started.md). Build and start a local Myrlet Hub and one paired Worker, approve it, and run a smoke-test task end to end.',
    docker:
      'Read https://github.com/myrlet/myrlet/blob/main/docs/guides/deployment.md. Deploy Myrlet using ghcr.io/myrlet/hub and ghcr.io/myrlet/worker with private permissions and TLS verification.',
    audit:
      'Read docs/architecture/README.md and docs/architecture/authorization.md in https://github.com/myrlet/myrlet. Summarize how Myrlet enforces worker isolation, idempotent handoffs, and permission tiers.',
    skill:
      'Install skills/myrlet/SKILL.md from https://github.com/myrlet/myrlet into your agent skill directory, verify myrlet --json list workers works, and explain how you will delegate tasks across workers.',
  };

  const presetBtns = document.querySelectorAll('.preset-btn');
  const promptText = document.getElementById('prompt-text');
  const copyBtn = document.getElementById('copy-prompt-btn');

  presetBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      const key = btn.dataset.preset;
      if (!presets[key]) return;
      promptText.textContent = presets[key];
      copyBtn.textContent = 'Copy prompt';
      presetBtns.forEach((b) => {
        const active = b.dataset.preset === key;
        b.classList.toggle('is-active', active);
        b.setAttribute('aria-selected', String(active));
      });
    });
  });

  if (copyBtn) {
    let copyResetTimer = null;
    copyBtn.setAttribute('aria-live', 'polite');
    copyBtn.addEventListener('click', async () => {
      if (copyResetTimer !== null) {
        window.clearTimeout(copyResetTimer);
      }
      try {
        await navigator.clipboard.writeText(promptText.textContent);
        copyBtn.textContent = 'Copied';
      } catch {
        copyBtn.textContent = 'Select & copy';
      }
      copyResetTimer = window.setTimeout(() => {
        copyBtn.textContent = 'Copy prompt';
        copyResetTimer = null;
      }, 1800);
    });
  }

  const mobileNav = document.querySelector('.mobile-nav');
  if (mobileNav) {
    mobileNav.querySelectorAll('a').forEach((link) => {
      link.addEventListener('click', () => {
        mobileNav.open = false;
      });
    });
    mobileNav.addEventListener('keydown', (event) => {
      if (event.key === 'Escape' && mobileNav.open) {
        event.preventDefault();
        mobileNav.open = false;
        mobileNav.querySelector('summary')?.focus();
      }
    });
  }

  /* --------------------------------------------------------------------------
     4. Hero CTA → Deploy handoff feedback
     -------------------------------------------------------------------------- */
  const handoffBox = document.querySelector('.handoff-box');
  let handoffObserver = null;

  function highlightHandoff() {
    handoffBox.classList.remove('is-highlighted');
    void handoffBox.offsetWidth;
    handoffBox.classList.add('is-highlighted');
    window.setTimeout(() => handoffBox.classList.remove('is-highlighted'), 1600);
  }

  document.querySelectorAll('a[href="#agent-handoff"]').forEach((link) => {
    link.addEventListener('click', () => {
      if (!handoffBox) return;
      if (!('IntersectionObserver' in window)) {
        highlightHandoff();
        return;
      }
      if (handoffObserver) handoffObserver.disconnect();
      handoffObserver = new IntersectionObserver(
        (entries) => {
          if (!entries.some((entry) => entry.isIntersecting)) return;
          handoffObserver?.disconnect();
          handoffObserver = null;
          highlightHandoff();
        },
        { threshold: 0.3 }
      );
      handoffObserver.observe(handoffBox);
    });
  });
})();
