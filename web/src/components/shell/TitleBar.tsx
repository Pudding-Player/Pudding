import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { createPortal } from "react-dom";
import { IconButton } from "@pudding/ui";
import { PlusIcon, SidebarIcon, Wordmark } from "@pudding/ui/icons";
import { api } from "../../ipc/api";
import { useT } from "../../i18n";
import "./title-bar.css";

/** 自绘的窗口标题栏。 */
export function TitleBar({
  canMaximize = true,
  closeDisabled = false,
  sidebar,
}: {
  canMaximize?: boolean;
  closeDisabled?: boolean;
  sidebar?: {
    expanded: boolean;
    label: string;
    onToggle(): void;
    onNewChat?: (() => void) | undefined;
  };
} = {}) {
  const [maximized, setMaximized] = useState(false);
  const t = useT();
  const barRef = useRef<HTMLDivElement>(null);
  const brandRef = useRef<HTMLDivElement>(null);
  const controlsRef = useRef<HTMLElement>(null);
  const sidebarToggleRef = useRef<HTMLDivElement>(null);
  const newChatRef = useRef<HTMLDivElement>(null);
  const hasSidebar = Boolean(sidebar);

  useLayoutEffect(() => {
    // 布局前打上 frameless 标记，CSS 靠它让出标题栏高度。
    document.documentElement.dataset.frameless = "true";
    return () => {
      delete document.documentElement.dataset.frameless;
    };
  }, []);

  useEffect(() => {
    window.__puddingWindow = (state) => setMaximized(state.maximized);
    void api.windowState();
    return () => {
      delete window.__puddingWindow;
    };
  }, []);

  useLayoutEffect(() => {
    // 最大化后不再画圆角。
    if (maximized) document.documentElement.dataset.maximized = "true";
    else delete document.documentElement.dataset.maximized;
    return () => {
      delete document.documentElement.dataset.maximized;
    };
  }, [maximized]);

  useLayoutEffect(() => {
    // 上报拖拽条带的几何，之后由原生命中测试接管标题栏。上报的是 CSS 像素。
    const bar = barRef.current;
    const brand = brandRef.current;
    const controls = controlsRef.current;
    if (!bar || !brand || !controls) return;
    const sidebarToggle = sidebarToggleRef.current;
    const newChat = newChatRef.current;
    const reportGeometry = () => {
      const rightWidth = controls.offsetWidth + (newChat?.offsetWidth ?? 0);
      bar.style.right = `${rightWidth}px`;
      const toggleBounds = sidebarToggle?.getBoundingClientRect();
      window.ipc?.postMessage(
        JSON.stringify({
          id: crypto.randomUUID(),
          method: "window.setDragStrip",
          params: {
            height: bar.offsetHeight,
            leftControlsStart: Math.floor(toggleBounds?.left ?? 0),
            leftControlsEnd: Math.ceil(toggleBounds?.right ?? 0),
            controls: rightWidth,
            maximize: canMaximize,
          },
        }),
      );
    };
    reportGeometry();
    const resize = new ResizeObserver(reportGeometry);
    resize.observe(brand);
    resize.observe(controls);
    if (newChat) resize.observe(newChat);
    return () => resize.disconnect();
  }, [canMaximize, hasSidebar]);

  const onDragPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    // 条带上报后由原生命中测试接管；此处保留浏览器事件作为后备。
    if (event.button !== 0) return;
    void api.windowDrag();
  };

  const onDragDoubleClick = () => {
    if (!canMaximize) return;
    void api.windowToggleMaximize();
  };

  return createPortal(
    <div className="title-bar-host" data-can-maximize={canMaximize}>
      <div
        ref={barRef}
        className="title-bar"
        onPointerDown={onDragPointerDown}
        onDoubleClick={onDragDoubleClick}
      >
        <div ref={brandRef} className="title-bar-brand">
          <Wordmark className="title-bar-wordmark" />
          {sidebar && (
            <div ref={sidebarToggleRef} className="title-bar-sidebar-toggle">
              <IconButton
                title={sidebar.label}
                aria-label={sidebar.label}
                aria-controls="pudding-sidebar"
                aria-expanded={sidebar.expanded}
                onPointerDown={(event) => event.stopPropagation()}
                onDoubleClick={(event) => event.stopPropagation()}
                onClick={sidebar.onToggle}
              >
                <SidebarIcon className="button-icon" />
              </IconButton>
            </div>
          )}
        </div>
      </div>
      {sidebar && (
        <div ref={newChatRef} className="title-bar-new-chat">
          {sidebar.onNewChat && (
            <IconButton
              title={t.nav.newChat}
              aria-label={t.nav.newChat}
              onClick={sidebar.onNewChat}
            >
              <PlusIcon className="button-icon" />
            </IconButton>
          )}
        </div>
      )}
      <nav
        ref={controlsRef}
        className="title-bar-controls"
        data-guide-window-controls=""
        aria-label={t.titlebar.controls}
      >
        <button
          type="button"
          className="title-bar-button"
          title={t.titlebar.minimize}
          aria-label={t.titlebar.minimize}
          onClick={() => void api.windowMinimize()}
        >
          <Glyph>
            <path d="M5 12h14" />
          </Glyph>
        </button>
        {canMaximize ? (
          <button
            type="button"
            className="title-bar-button"
            title={maximized ? t.titlebar.restore : t.titlebar.maximize}
            aria-label={maximized ? t.titlebar.restore : t.titlebar.maximize}
            onClick={() => void api.windowToggleMaximize()}
          >
            {maximized ? (
              <Glyph>
                <rect x="8" y="8" width="11" height="11" rx="1" />
                <path d="M16 8V5H5v11h3" />
              </Glyph>
            ) : (
              <Glyph>
                <rect x="5" y="5" width="14" height="14" rx="1" />
              </Glyph>
            )}
          </button>
        ) : null}
        <button
          type="button"
          className="title-bar-button title-bar-close"
          title={t.titlebar.close}
          aria-label={t.titlebar.close}
          disabled={closeDisabled}
          onClick={() => void api.windowClose()}
        >
          <Glyph>
            <path d="M5 5l14 14M19 5 5 19" />
          </Glyph>
        </button>
      </nav>
    </div>,
    document.body,
  );
}

const resizeDirections = [
  "left",
  "right",
  "top",
  "bottom",
  "topLeft",
  "topRight",
  "bottomLeft",
  "bottomRight",
] as const;

export function WindowResizeHandles() {
  const onResize = (
    event: ReactPointerEvent<HTMLDivElement>,
    direction: (typeof resizeDirections)[number],
  ) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    window.ipc?.postMessage(
      JSON.stringify({
        id: crypto.randomUUID(),
        method: "window.resize",
        params: { direction },
      }),
    );
  };
  return resizeDirections.map((direction) => (
    <div
      key={direction}
      className={`window-resize-handle resize-${direction}`}
      aria-hidden="true"
      onPointerDown={(event) => onResize(event, direction)}
    />
  ));
}

function Glyph({ children }: { children: React.ReactNode }) {
  return (
    <svg
      className="title-bar-glyph"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      {children}
    </svg>
  );
}
