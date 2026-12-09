export function touchViewport() {
  return !window.__PUDDING_DESKTOP__ && matchMedia("(pointer: coarse)").matches;
}

/** 移动浏览器把键盘占用报告给 visualViewport，输入区随可见页面一起收缩。 */
export function installTouchViewport() {
  if (!touchViewport()) return;
  const root = document.documentElement;
  root.dataset.touchViewport = "true";
  const viewport = window.visualViewport;
  if (!viewport) return;
  const update = () => {
    if (viewport.scale === 1) {
      const height = Math.floor(Math.min(viewport.height, window.innerHeight));
      root.style.setProperty("--pudding-viewport-height", `${height}px`);
    } else {
      root.style.removeProperty("--pudding-viewport-height");
    }
  };
  viewport.addEventListener("resize", update);
  update();
}
