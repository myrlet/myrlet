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
    if (document.body.classList.contains('docs-page')) {
      const paper = getComputedStyle(root).backgroundColor;
      document.querySelectorAll('meta[name="theme-color"]').forEach(meta => { meta.content = paper; });
    }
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
    if (event.key !== storageKey && event.key !== null) return;
    try { preference = window.localStorage.getItem(storageKey) || 'system'; } catch { preference = 'system'; }
    if (!valid.includes(preference)) preference = 'system';
    apply();
  });

  apply();
})();
