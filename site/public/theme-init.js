// Run before paint on both pages, even when the browser blocks storage.
(() => {
  let saved;
  try { saved = localStorage.getItem('yap-theme'); } catch {}
  const root = document.documentElement;
  if (saved === 'dark' || saved === 'light') {
    root.dataset.theme = saved;
    root.dataset.themeSource = 'user';
  } else {
    root.dataset.theme = matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }
  document
    .querySelector('meta[name="theme-color"]')
    ?.setAttribute('content', root.dataset.theme === 'dark' ? '#0a0a0a' : '#f7f7f2');
})();
