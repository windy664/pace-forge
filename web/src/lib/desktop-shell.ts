/* 桌面外壳：Rust 侧在地址上带 ?shell=desktop。这里只做三件事：标记外壳、
 * 接管刷新与缩放快捷键（WebView2 的浏览器快捷键已关掉）、把缩放记住。
 * 网页版直接返回。 */
const ZOOM_KEY = 'pace.zoom';

export function installDesktopShell(): void {
  if (new URLSearchParams(location.search).get('shell') !== 'desktop') return;
  document.documentElement.dataset.shell = 'desktop';

  const apply = (value: number): void => {
    const zoom = Math.min(1.6, Math.max(0.8, Math.round(value * 10) / 10));
    document.documentElement.style.setProperty('zoom', String(zoom));
    try {
      localStorage.setItem(ZOOM_KEY, String(zoom));
    } catch {
      // 隐私模式禁写：本次会话仍然生效。
    }
  };

  let saved = 1;
  try {
    saved = Number(localStorage.getItem(ZOOM_KEY)) || 1;
  } catch {
    // 读不到就按 100%。
  }
  apply(saved);

  window.addEventListener(
    'keydown',
    (event) => {
      const ctrl = event.ctrlKey || event.metaKey;
      const current = Number(document.documentElement.style.getPropertyValue('zoom')) || 1;
      if (event.key === 'F5' || (ctrl && event.key.toLowerCase() === 'r')) {
        event.preventDefault();
        location.reload();
      } else if (ctrl && (event.key === '=' || event.key === '+')) {
        event.preventDefault();
        apply(current + 0.1);
      } else if (ctrl && event.key === '-') {
        event.preventDefault();
        apply(current - 0.1);
      } else if (ctrl && event.key === '0') {
        event.preventDefault();
        apply(1);
      }
    },
    { capture: true },
  );
}
