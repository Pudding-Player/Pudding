import { RunningCountBadge, SearchField } from "@pudding/ui";
import { IconButton } from "@pudding/ui";
import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent,
  type ReactNode,
  type CSSProperties,
} from "react";
import { createPortal, flushSync } from "react-dom";
import type { Page } from "../../App";
import { isSettingsPage } from "../../app/navigation";
import { UsageGuide } from "../../app/UsageGuide";
import { api, framelessWindow } from "../../ipc/api";
import {
  isRunning,
  isTaskRunActive,
  readError,
  taskLabels,
  forgetSession,
} from "../../session";
import type { Bootstrap, ConversationInfo } from "../../ipc/types";
import { bridgeConnected, connectionPlugins } from "../../ipc/providers";
import {
  HistoryIcon,
  BridgeIcon,
  ChevronIcon,
  ClockIcon,
  EditIcon,
  FolderIcon,
  PanelIcon,
  PluginIcon,
  PlusIcon,
  SidebarIcon,
  ToolIcon,
  TrashIcon,
  Wordmark,
} from "@pudding/ui/icons";
import { SidebarAccount } from "./SidebarAccount";
import { TitleBar } from "./TitleBar";
import { InlineRename } from "@pudding/ui/controls/InlineRename";
import { DisclosureChevron } from "@pudding/ui/controls/DisclosureChevron";
import { useMessage } from "@pudding/ui/overlay/Message";
import { ConfirmDialog } from "@pudding/ui/overlay/ConfirmDialog";
import {
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  SIDEBAR_WIDTH_KEY,
  clampPreferredSidebarWidth,
  clampSidebarWidth,
} from "./sidebar-layout";
import { touchViewport } from "../../appearance/touch-viewport";
import {
  createGroup,
  deleteGroup,
  layoutAfterDrop,
  readLayout,
  renameGroup,
  setCollapsed as setGroupCollapsed,
  setMembership,
  splitConversations,
  orderConversations,
  writeLayout,
  type DropSlot,
  type GroupLayout,
} from "../../session/conversation-groups";
import "./app-shell.css";
import { useT } from "../../i18n";
import {
  cancelVisual,
  motionDisabled,
  springPosition,
  useCssPresence,
  usePresence,
  useFlipList,
} from "@pudding/ui/motion";

const NAV = [
  { page: "tasks", labelKey: "tasks" as const, Icon: ToolIcon },
  { page: "schedules", labelKey: "schedules" as const, Icon: ClockIcon },
  { page: "memory", labelKey: "memory" as const, Icon: HistoryIcon },
  { page: "extensions", labelKey: "extensions" as const, Icon: PluginIcon },
] as const;

const DRAG_THRESHOLD = 6;
const SWIPE_START_SLOP = 5;
const SWIPE_DIRECTION_RATIO = 1.1;
const SWIPE_OPEN_THRESHOLD = 0.3;
const SWIPE_CLOSE_THRESHOLD = 0.7;
const SWIPE_FLICK_VELOCITY = 0.3;

function hasBlockingSwipeOverlay(target: Element) {
  return Boolean(
    target.closest(
      ".driver-popover, .app-context-menu, .task-menu, .app-account-menu",
    ) ||
    document.querySelector(
      '.sd-dialog-layer[data-visible="true"], dialog[open], .driver-active, [data-ui="select-menu"]:not([inert])',
    ),
  );
}

const VERTICAL_SCROLL_VIEWPORTS =
  ".app-main, .app-body, .app-view, .page-sheet, .sd-scroll-area, .sd-scroll-viewport, .list-page, .list-page-viewport, .settings-layout, .settings-column, .settings-panel, .chat-workspace, .chat-scroll, .schedule-list-region, .model-form-scroll";

function hasHorizontallyScrollableAncestor(target: Element, boundary: Element) {
  let cursor: Element | null = target;
  while (cursor && cursor !== boundary) {
    if (!cursor.matches(VERTICAL_SCROLL_VIEWPORTS)) {
      if (cursor.scrollWidth > cursor.clientWidth + 4) {
        const overflowX = getComputedStyle(cursor).overflowX;
        if (overflowX === "auto" || overflowX === "scroll") return true;
      }
    }
    cursor = cursor.parentElement;
  }
  return false;
}

type DragItem = { kind: "group" | "conversation"; id: string; label: string };

type DragSession = DragItem & {
  width: number;
  height: number;
  grabX: number;
  grabY: number;
};

function slotFromPoint(
  x: number,
  y: number,
  kind: DragItem["kind"],
  sourceId: string,
): DropSlot | null {
  const slots = document
    .elementsFromPoint(x, y)
    .filter(
      (node): node is HTMLElement =>
        node instanceof HTMLElement && Boolean(node.dataset.sdSlot),
    );
  const conversation = slots.find(
    (node) =>
      node.dataset.sdSlot === "conversation" && node.dataset.sdId !== sourceId,
  );
  if (conversation?.dataset.sdId) {
    const rect = conversation.getBoundingClientRect();
    return {
      target: "conversation",
      id: conversation.dataset.sdId,
      groupId: conversation.dataset.sdGroup || null,
      edge: y < rect.top + rect.height / 2 ? "before" : "after",
    };
  }
  const group = slots.find(
    (node) => node.dataset.sdSlot === "group" && node.dataset.sdId !== sourceId,
  );
  if (group?.dataset.sdId) {
    const rect = group.getBoundingClientRect();
    if (kind === "conversation") {
      return { target: "group", id: group.dataset.sdId, edge: "into" };
    }
    return {
      target: "group",
      id: group.dataset.sdId,
      edge: y < rect.top + rect.height / 2 ? "before" : "after",
    };
  }
  if (slots.some((node) => node.dataset.sdSlot === "ungrouped")) {
    return { target: "ungrouped" };
  }
  return null;
}

interface Props {
  bootstrap: Bootstrap;
  page: Page;
  conversationId?: string | undefined;
  detailsOpen: boolean;
  details?: ReactNode | undefined;
  children?: ReactNode | undefined;
  onPage(page: Page): void;
  onExitSettings(): void;
  onNew(): void;
  onConversation(id: string): void;
  onToggleDetails?: (() => void) | undefined;
  reload(): Promise<void>;
  navigation: {
    canGoBack: boolean;
    canGoForward: boolean;
    onBack(): void;
    onForward(): void;
  };
  usageGuideOpen: boolean;
  onUsageGuideClose(reason: "complete" | "dismiss"): void;
  /** 输入框已有内容时，在侧栏放一条未落库的新会话。 */
  composingNewChat?: boolean;
}

export function AppShell({
  bootstrap,
  page,
  conversationId,
  detailsOpen,
  details,
  children,
  onPage,
  onExitSettings,
  onNew,
  onConversation,
  onToggleDetails,
  reload,
  navigation,
  usageGuideOpen,
  onUsageGuideClose,
  composingNewChat = false,
}: Props) {
  const t = useT();
  const frameless = framelessWindow();
  const [viewport, setViewport] = useState(() => window.innerWidth);
  const touch = touchViewport();
  const compact = !frameless && (viewport <= 700 || (touch && viewport <= 920));
  const touchCompact = compact && touch;
  const [swiping, setSwiping] = useState(false);
  const [collapsed, setCollapsed] = useState(() => {
    const stored = localStorage.getItem("pudding-sidebar-collapsed");
    return stored === null ? compact : stored === "true";
  });
  const [preferredWidth, setPreferredWidth] = useState(() =>
    clampPreferredSidebarWidth(
      Number(localStorage.getItem(SIDEBAR_WIDTH_KEY)) || SIDEBAR_DEFAULT_WIDTH,
    ),
  );
  const sidebarWidth = clampSidebarWidth(preferredWidth, viewport);
  const [peek, setPeek] = useState(false);
  const [resizing, setResizing] = useState(false);
  const shell = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const detailsSlot = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const ghostNode = useRef<HTMLDivElement>(null);
  const dragCleanup = useRef<(() => void) | null>(null);
  const dragGeneration = useRef(0);
  const dragPosition = useRef({ x: 0, y: 0 });
  const settleMotion = useRef<(() => void) | null>(null);
  const widthRef = useRef(preferredWidth);
  const resizingRef = useRef(false);
  const resizeCleanup = useRef<(() => void) | null>(null);
  const peekTimer = useRef(0);
  const [query, setQuery] = useState("");
  const [layout, setLayout] = useState<GroupLayout>(() => {
    const local = readLayout();
    const remote = bootstrap.conversationGroups;
    if (!remote) return local;
    if (!remote.groups.length && local.groups.length) return local;
    return {
      ...remote,
      order: remote.order?.length ? remote.order : local.order,
    };
  });
  const layoutRef = useRef(layout);
  layoutRef.current = layout;
  const pendingGroupRef = useRef<string | null>(null);
  const destinationRef = useRef<string | null>(
    conversationId ? (layout.membership[conversationId] ?? null) : null,
  );
  const [destinationGroupId, setDestinationGroupId] = useState<string | null>(
    destinationRef.current,
  );
  const [startedNew, setStartedNew] = useState(false);
  const [renamingGroupId, setRenamingGroupId] = useState<string | null>(null);
  const setDestination = (id: string | null) => {
    destinationRef.current = id;
    setDestinationGroupId(id);
  };
  const draggingRef = useRef(false);
  const draftRef = useRef<GroupLayout | null>(null);
  const [draft, setDraft] = useState<GroupLayout | null>(null);
  const [ghost, setGhost] = useState<
    (DragSession & { x: number; y: number }) | null
  >(null);
  const runningConversations = useRef<Set<string>>(new Set());
  const message = useMessage();
  const [wide, setWide] = useState(
    () => window.matchMedia("(min-width: 960px)").matches,
  );

  useEffect(() => {
    if (!window.ipc) return;
    const container = shell.current;
    const sidebar = container?.querySelector<HTMLElement>(".app-sidebar");
    const main = container?.querySelector<HTMLElement>(".app-main");
    let remaining = 24;
    let frame = 0;
    const sample = (node?: HTMLElement | null) => {
      if (!node) return null;
      const style = getComputedStyle(node);
      const box = node.getBoundingClientRect();
      return {
        duration: style.transitionDuration,
        property: style.transitionProperty,
        transform: style.transform,
        x: box.x,
        width: box.width,
      };
    };
    const report = (phase: string) => {
      if (remaining <= 0) return;
      remaining--;
      const rootStyle = getComputedStyle(document.documentElement);
      const body = document.body as HTMLElement & {
        startViewTransition?: unknown;
      };
      window.ipc?.postMessage(
        JSON.stringify({
          id: crypto.randomUUID(),
          method: "window.motionState",
          params: {
            phase,
            disabled: motionDisabled(),
            explicitReducedMotion:
              document.documentElement.dataset.reducedMotion === "true",
            staticVideo: Boolean((window as { __VIDEO__?: unknown }).__VIDEO__),
            visibility: document.visibilityState,
            stylesheets: [
              ...document.querySelectorAll<HTMLLinkElement>(
                'link[rel="stylesheet"]',
              ),
            ]
              .slice(0, 8)
              .map((link) => link.href.split("/").at(-1)?.split("?")[0]),
            browserReducedMotion: matchMedia("(prefers-reduced-motion: reduce)")
              .matches,
            fast: rootStyle.getPropertyValue("--motion-fast").trim(),
            base: rootStyle.getPropertyValue("--motion-base").trim(),
            slow: rootStyle.getPropertyValue("--motion-slow").trim(),
            documentTransition:
              typeof document.startViewTransition === "function",
            bodyTransition: typeof body.startViewTransition === "function",
            webAnimations: typeof Element.prototype.animate === "function",
            sidebar: sample(sidebar),
            main: sample(main),
            active: (typeof document.getAnimations === "function"
              ? document.getAnimations()
              : []
            )
              .filter(
                (animation) =>
                  (animation.playState === "running" || animation.pending) &&
                  Number.isFinite(
                    animation.effect?.getComputedTiming().activeDuration,
                  ),
              )
              .slice(0, 8)
              .map((animation) => ({
                target:
                  animation.effect instanceof KeyframeEffect &&
                  animation.effect.target instanceof Element
                    ? (animation.effect.target
                        .getAttribute("class")
                        ?.slice(0, 120) ?? animation.effect.target.tagName)
                    : null,
                duration: animation.effect?.getComputedTiming().activeDuration,
                currentTime: Number(animation.currentTime ?? 0),
                state: animation.playState,
              })),
          },
        }),
      );
    };
    const schedule = (phase: string) => {
      if (!remaining || frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        report(phase);
      });
    };
    const transition = (event: TransitionEvent) => {
      if (event.target === sidebar || event.target === main)
        schedule(
          `${event.type}:${event.propertyName}:${Math.round(event.elapsedTime * 1000)}ms`,
        );
    };
    const interaction = () => schedule("interaction");
    schedule("ready");
    document.addEventListener("pointerup", interaction, true);
    container?.addEventListener("transitionrun", transition);
    container?.addEventListener("transitionend", transition);
    container?.addEventListener("transitioncancel", transition);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("pointerup", interaction, true);
      container?.removeEventListener("transitionrun", transition);
      container?.removeEventListener("transitionend", transition);
      container?.removeEventListener("transitioncancel", transition);
    };
  }, []);

  useEffect(() => {
    localStorage.setItem("pudding-sidebar-collapsed", String(collapsed));
  }, [collapsed]);
  useEffect(() => {
    widthRef.current = preferredWidth;
  }, [preferredWidth]);
  useEffect(() => {
    const onResize = () => setViewport(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  useEffect(() => () => window.clearTimeout(peekTimer.current), []);
  useEffect(() => () => resizeCleanup.current?.(), []);
  useEffect(
    () => () => {
      dragCleanup.current?.();
      cancelVisual(ghostNode.current);
    },
    [],
  );
  useEffect(() => {
    // 断点按 CSS 像素判定，窗口缩放改变的是 CSS 宽度。
    const sidebar = window.matchMedia("(min-width: 960px)");
    const sync = () => {
      setWide(sidebar.matches);
    };
    sync();
    sidebar.addEventListener("change", sync);
    return () => {
      sidebar.removeEventListener("change", sync);
    };
  }, []);
  const conversation = bootstrap.conversations.find(
    (entry) => entry.id === conversationId,
  );
  const bridgeLabel = bridgeConnected(bootstrap.bridge)
    ? t.nav.connected
    : t.nav.disconnected;
  // 单个软件插件直接显示它的名字；多个时用汇总的连接标题。没有则收起入口。
  const connectionTargets = useMemo(
    () => connectionPlugins(bootstrap),
    [bootstrap.plugins],
  );
  const connectionTarget =
    connectionTargets.length === 1 ? connectionTargets[0] : undefined;

  const persistLayout = (next: GroupLayout) => {
    layoutRef.current = next;
    setLayout(next);
    writeLayout(next);
    if (bootstrap.conversationGroups === undefined) return;
    void api.saveConversationGroups(next).catch((reason) => {
      if (layoutRef.current === next) message.error(readError(reason));
    });
  };
  const startNew = (groupId: string | null = null) => {
    pendingGroupRef.current = groupId;
    setDestination(groupId);
    setStartedNew(true);
    if (groupId) {
      const current = layoutRef.current;
      const group = current.groups.find((item) => item.id === groupId);
      if (group?.collapsed) {
        persistLayout(setGroupCollapsed(current, groupId, false));
      }
    }
    onNew();
    if (!wide) foldSidebar();
  };
  const openExisting = (id: string) => {
    pendingGroupRef.current = null;
    setStartedNew(false);
    setDestination(layoutRef.current.membership[id] ?? null);
    onConversation(id);
    if (!wide) foldSidebar();
  };
  useEffect(() => {
    if (conversationId) setStartedNew(false);
  }, [conversationId]);
  useEffect(() => {
    if (!conversationId) return;
    if (pendingGroupRef.current) return;
    setDestination(layoutRef.current.membership[conversationId] ?? null);
  }, [conversationId]);
  useEffect(() => {
    const groupId = pendingGroupRef.current;
    if (!groupId || !conversationId) return;
    pendingGroupRef.current = null;
    const current = layoutRef.current;
    if (current.membership[conversationId] === groupId) return;
    persistLayout(setMembership(current, conversationId, groupId));
  }, [conversationId]);

  const shownLayout = draft ?? layout;
  const orderedConversations = useMemo(() => {
    const runningIds = new Set(
      bootstrap.tasks
        .filter((task) => isRunning(task))
        .map((task) => task.conversationId),
    );
    const ordered = orderConversations(
      bootstrap.conversations,
      layout.order,
      runningIds,
      runningConversations.current,
    );
    runningConversations.current = runningIds;
    return ordered;
  }, [bootstrap.conversations, bootstrap.tasks, layout.order]);
  useEffect(() => {
    if (ghost) return;
    const ids = orderedConversations.map((entry) => entry.id);
    const current = layoutRef.current;
    if (ids.join("\0") === current.order.join("\0")) return;
    persistLayout({ ...current, order: ids });
  }, [ghost, orderedConversations]);
  const shownConversations = orderedConversations;
  const conversations = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return shownConversations.filter(
      (entry) => !needle || entry.title.toLowerCase().includes(needle),
    );
  }, [shownConversations, query]);
  const grouped = useMemo(
    () => splitConversations(conversations, shownLayout),
    [conversations, shownLayout],
  );
  const showDraft =
    page === "chat" &&
    !conversationId &&
    !query.trim() &&
    (composingNewChat || startedNew);
  useFlipList(
    list,
    JSON.stringify([shownLayout, conversations.map((item) => item.id)]),
  );
  useLayoutEffect(() => {
    settleMotion.current?.();
  }, [shownLayout, conversations]);
  useLayoutEffect(() => {
    if (ghost && ghostNode.current && draggingRef.current)
      ghostNode.current.style.transform = `translate3d(${dragPosition.current.x}px,${dragPosition.current.y}px,0)`;
  }, [ghost]);

  const armDrag = (event: PointerEvent<HTMLElement>, item: DragItem) => {
    if (event.button !== 0 || event.pointerType === "touch") return;
    if (
      event.target instanceof Element &&
      event.target.closest(
        ".app-conversation-actions, .sd-inline-rename, input",
      )
    ) {
      return;
    }
    dragCleanup.current?.();
    settleMotion.current = null;
    draftRef.current = null;
    setDraft(null);
    cancelVisual(ghostNode.current);
    setGhost(null);
    const token = ++dragGeneration.current;
    const handle = event.currentTarget;
    const captureTarget = list.current ?? handle;
    const pointerId = event.pointerId;
    const origin = handle.getBoundingClientRect();
    const session: DragSession = {
      ...item,
      width: origin.width,
      height: origin.height,
      grabX: event.clientX - origin.left,
      grabY: event.clientY - origin.top,
    };
    const startX = event.clientX;
    const startY = event.clientY;
    let active = false;
    let frame = 0;
    let point = { x: startX, y: startY };
    let sample = { x: startX, y: startY, time: performance.now() };
    const velocity = { x: 0, y: 0 };
    let draftKey = JSON.stringify(layoutRef.current);
    const preview = (clientX: number, clientY: number) => {
      const slot = slotFromPoint(clientX, clientY, session.kind, session.id);
      const next = slot
        ? layoutAfterDrop(layoutRef.current, session, slot)
        : (draftRef.current ?? layoutRef.current);
      const key = JSON.stringify(next);
      if (key !== draftKey) {
        draftKey = key;
        draftRef.current = next;
        setDraft(next);
      }
      dragPosition.current = {
        x: clientX - session.grabX,
        y: clientY - session.grabY,
      };
      if (ghostNode.current)
        ghostNode.current.style.transform = `translate3d(${dragPosition.current.x}px,${dragPosition.current.y}px,0)`;
    };
    const paint = () => {
      frame = 0;
      preview(point.x, point.y);
    };
    const move = (next: globalThis.PointerEvent) => {
      if (next.pointerId !== pointerId) return;
      const dx = next.clientX - startX;
      const dy = next.clientY - startY;
      if (!active && dx * dx + dy * dy < DRAG_THRESHOLD * DRAG_THRESHOLD)
        return;
      if (!active) {
        active = true;
        draggingRef.current = true;
        document.documentElement.dataset.sdDragging = session.kind;
        try {
          captureTarget.setPointerCapture(pointerId);
        } catch {
          /* 部分嵌入预览没有 capture。 */
        }
        setGhost({ ...session, x: next.clientX, y: next.clientY });
      }
      next.preventDefault();
      const now = performance.now();
      const elapsed = Math.max(1, now - sample.time) / 1000;
      velocity.x =
        velocity.x * 0.4 + ((next.clientX - sample.x) / elapsed) * 0.6;
      velocity.y =
        velocity.y * 0.4 + ((next.clientY - sample.y) / elapsed) * 0.6;
      sample = { x: next.clientX, y: next.clientY, time: now };
      point = { x: next.clientX, y: next.clientY };
      if (!frame) frame = requestAnimationFrame(paint);
    };
    const dispose = () => {
      cancelAnimationFrame(frame);
      frame = 0;
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      window.removeEventListener("keydown", key);
      window.removeEventListener("blur", cancel);
      captureTarget.removeEventListener("lostpointercapture", cancel);
      delete document.documentElement.dataset.sdDragging;
      try {
        if (captureTarget.hasPointerCapture(pointerId))
          captureTarget.releasePointerCapture(pointerId);
      } catch {
        /* 嵌入预览可能不支持捕获。 */
      }
      dragCleanup.current = null;
    };
    const finish = (cancelled: boolean) => {
      if (!cancelled && frame) {
        cancelAnimationFrame(frame);
        paint();
      }
      dispose();
      if (!active) {
        draggingRef.current = false;
        return;
      }
      const dropped = draftRef.current ?? layoutRef.current;
      draftRef.current = null;
      draggingRef.current = false;
      setDraft(null);
      if (!cancelled) persistLayout(dropped);
      let lastTarget: { x: number; y: number } | null = null;
      const retarget = () => {
        if (dragGeneration.current !== token || draggingRef.current) return;
        const node = ghostNode.current;
        const target = list.current?.querySelector<HTMLElement>(
          `[data-sd-slot="${item.kind}"][data-sd-id="${CSS.escape(item.id)}"]`,
        );
        if (!node || !target) {
          settleMotion.current = null;
          setGhost(null);
          return;
        }
        const rect = target.getBoundingClientRect();
        const transform = new DOMMatrixReadOnly(
          getComputedStyle(target).transform,
        );
        const scale = rect.width / (target.offsetWidth || rect.width || 1);
        const destination = {
          x: rect.left - transform.m41 * scale,
          y: rect.top - transform.m42 * scale,
        };
        if (
          lastTarget &&
          Math.abs(lastTarget.x - destination.x) < 0.5 &&
          Math.abs(lastTarget.y - destination.y) < 0.5
        )
          return;
        lastTarget = destination;
        void springPosition(
          node,
          dragPosition.current,
          destination,
          cancelled ? { x: 0, y: 0 } : velocity,
        ).then(
          () => {
            if (dragGeneration.current === token) {
              settleMotion.current = null;
              dragCleanup.current = null;
              setGhost(null);
            }
          },
          () => {},
        );
      };
      settleMotion.current = retarget;
      const settle = requestAnimationFrame(retarget);
      dragCleanup.current = () => {
        settleMotion.current = null;
        cancelAnimationFrame(settle);
        cancelVisual(ghostNode.current);
        dragGeneration.current++;
      };
      const block = (click: MouseEvent) => {
        click.preventDefault();
        click.stopPropagation();
      };
      window.addEventListener("click", block, { capture: true, once: true });
      window.setTimeout(() => {
        window.removeEventListener("click", block, { capture: true });
      }, 50);
    };
    const stop = (next: globalThis.PointerEvent) => {
      if (next.pointerId !== pointerId) return;
      if (active) next.preventDefault();
      finish(next.type === "pointercancel");
    };
    const cancel = () => finish(true);
    const key = (next: KeyboardEvent) => {
      if (next.key === "Escape") {
        next.preventDefault();
        finish(true);
      }
    };
    dragCleanup.current = () => {
      dispose();
      draggingRef.current = false;
      dragGeneration.current++;
    };
    window.addEventListener("pointermove", move, { passive: false });
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
    window.addEventListener("keydown", key);
    window.addEventListener("blur", cancel);
    captureTarget.addEventListener("lostpointercapture", cancel);
  };

  const detailsPane = detailsOpen && (page === "chat" || page === "tasks");
  const detailsPresent = useCssPresence(
    detailsPane,
    compact ? detailsSlot : body,
  );
  const previousDetails = useRef<ReactNode>(null);
  useLayoutEffect(() => {
    if (detailsPane) previousDetails.current = details;
    else if (!detailsPresent) previousDetails.current = null;
  }, [details, detailsPane, detailsPresent]);
  // 宽窗口未折叠时侧栏占布局列，其余情况靠左缘悬停唤出悬浮抽屉。
  const docked = wide && !collapsed;
  const overlayOpen = !docked && (peek || !collapsed);
  const sidebarVisible = docked || overlayOpen;
  const collapseLabel = wide ? t.nav.collapseSidebar : t.nav.closeSidebar;
  const scrim = useRef<HTMLButtonElement>(null);
  const scrimOpen = !wide && (!collapsed || swiping);
  const scrimPresent = usePresence(scrimOpen, scrim, {
    y: 0,
    scale: 1,
    duration: 180,
  });
  const showPeek = () => {
    window.clearTimeout(peekTimer.current);
    setPeek(true);
  };
  const hidePeek = (event?: { relatedTarget: EventTarget | null }) => {
    if (resizingRef.current || draggingRef.current) return;
    // 指针移出浏览器窗口时 relatedTarget 为空，此时不收起。
    if (event && event.relatedTarget == null) return;
    if (
      event?.relatedTarget instanceof Element &&
      (event.relatedTarget.closest(".app-sidebar") ||
        event.relatedTarget.closest(".app-sidebar-peek"))
    ) {
      return;
    }
    window.clearTimeout(peekTimer.current);
    peekTimer.current = window.setTimeout(() => setPeek(false), 220);
  };
  useEffect(() => {
    if (docked || !peek) return;
    const onMove = (event: globalThis.PointerEvent) => {
      if (resizingRef.current || draggingRef.current) return;
      const x = event.clientX;
      const y = event.clientY;
      if (x < 0 || y < 0 || x > window.innerWidth || y > window.innerHeight) {
        return;
      }
      if (x > sidebarWidth) {
        window.clearTimeout(peekTimer.current);
        setPeek(false);
      }
    };
    window.addEventListener("pointermove", onMove);
    return () => window.removeEventListener("pointermove", onMove);
  }, [docked, peek, sidebarWidth]);
  const pinSidebar = () => {
    window.clearTimeout(peekTimer.current);
    setPeek(false);
    setCollapsed(false);
  };
  const foldSidebar = () => {
    window.clearTimeout(peekTimer.current);
    setPeek(false);
    setCollapsed(true);
  };
  const revealSidebarForGuide = async () => {
    if (collapsed) flushSync(pinSidebar);
    await new Promise<void>((resolve) =>
      requestAnimationFrame(() => resolve()),
    );
    const sidebar = shell.current?.querySelector(".app-sidebar");
    await Promise.allSettled(
      (sidebar?.getAnimations() ?? []).map((animation) => animation.finished),
    );
  };
  const openSidebarPage = (target: Page) => {
    onPage(target);
    if (!wide) foldSidebar();
  };
  useEffect(() => {
    // 模型配置从首次引导直接进入，窄窗抽屉必须让出表单和引导的操作空间。
    if (!wide && page === "models") foldSidebar();
  }, [page, wide]);
  useEffect(() => {
    // 窄窗口优先给对话和任务面板留出空间。
    if (detailsPane && viewport - sidebarWidth < 800) foldSidebar();
  }, [detailsPane, viewport, sidebarWidth]);
  const onResizePointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    resizeCleanup.current?.();
    const origin = event.clientX;
    const start = sidebarWidth;
    const pointerId = event.pointerId;
    const handle = event.currentTarget;
    try {
      handle.setPointerCapture(event.pointerId);
    } catch {
      /* 部分嵌入预览没有 capture，改听 window。 */
    }
    resizingRef.current = true;
    widthRef.current = start;
    setResizing(true);
    document.documentElement.dataset.sidebarResizing = "true";
    let resizeFrame = 0;
    const paintWidth = () => {
      resizeFrame = 0;
      shell.current?.style.setProperty(
        "--sidebar-user-width",
        `${widthRef.current}px`,
      );
      shell.current?.style.setProperty(
        "--sidebar-width",
        `${docked ? widthRef.current : 0}px`,
      );
      handle.setAttribute("aria-valuenow", String(widthRef.current));
    };
    const move = (next: globalThis.PointerEvent) => {
      if (next.pointerId !== pointerId) return;
      const width = clampSidebarWidth(
        start + next.clientX - origin,
        window.innerWidth,
      );
      widthRef.current = width;
      if (!resizeFrame) resizeFrame = requestAnimationFrame(paintWidth);
    };
    const stop = (next?: Event, update = true) => {
      if (
        next instanceof globalThis.PointerEvent &&
        next.pointerId !== pointerId
      )
        return;
      resizeCleanup.current = null;
      resizingRef.current = false;
      cancelAnimationFrame(resizeFrame);
      const cancelled = next?.type !== "pointerup";
      if (cancelled) widthRef.current = start;
      paintWidth();
      if (update) {
        setResizing(false);
        setPreferredWidth(cancelled ? preferredWidth : widthRef.current);
      }
      delete document.documentElement.dataset.sidebarResizing;
      if (!cancelled && update)
        localStorage.setItem(SIDEBAR_WIDTH_KEY, String(widthRef.current));
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      window.removeEventListener("blur", stop);
      handle.removeEventListener("lostpointercapture", stop);
      try {
        if (handle.hasPointerCapture(pointerId))
          handle.releasePointerCapture(pointerId);
      } catch {
        /* 部分嵌入预览没有 capture。 */
      }
    };
    resizeCleanup.current = () => stop(undefined, false);
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
    window.addEventListener("blur", stop);
    handle.addEventListener("lostpointercapture", stop);
  };
  const mobileSettings = touchCompact && isSettingsPage(page);
  const showHeader =
    touchCompact || page === "chat" || (!frameless && (collapsed || compact));
  const swipeStateRef = useRef({ collapsed, detailsPane, dragging: false });
  swipeStateRef.current = {
    collapsed,
    detailsPane,
    dragging: draggingRef.current || resizingRef.current,
  };
  useEffect(() => {
    const container = shell.current;
    if (!container || !touchCompact) return;
    let activeId: number | null = null;
    let startX = 0;
    let startY = 0;
    let lastX = 0;
    let lastTime = 0;
    let velocityX = 0;
    let opening = false;
    let drawerWidth = 276;
    let lock: "horizontal" | "vertical" | null = null;
    let frame = 0;
    let pendingProgress = 0;
    let overlayAtPointerDown = false;

    const findTouch = (list: TouchList, id: number) => {
      for (let i = 0; i < list.length; i++) {
        if (list[i]!.identifier === id) return list[i]!;
      }
      return null;
    };

    const paint = () => {
      frame = 0;
      const offset = -drawerWidth * (1 - pendingProgress);
      container.style.setProperty("--sidebar-drag-x", `${offset}px`);
      container.style.setProperty(
        "--sidebar-scrim-opacity",
        `${pendingProgress}`,
      );
    };

    const resetSwipeDom = () => {
      cancelAnimationFrame(frame);
      frame = 0;
      delete container.dataset.sidebarSwiping;
      container.style.removeProperty("--sidebar-drag-x");
      container.style.removeProperty("--sidebar-scrim-opacity");
    };

    const capturePointerDown = (event: globalThis.PointerEvent) => {
      const target = event.target;
      // 下拉菜单可能在 touchstart 前响应外部 pointerdown 并关闭。
      overlayAtPointerDown =
        event.pointerType === "touch" &&
        target instanceof Element &&
        container.contains(target) &&
        hasBlockingSwipeOverlay(target);
    };

    const onTouchStart = (event: TouchEvent) => {
      const startedWithOverlay = overlayAtPointerDown;
      overlayAtPointerDown = false;
      if (event.touches.length !== 1 || activeId !== null) {
        finishSwipe(true);
        return;
      }
      const {
        collapsed: isClosed,
        detailsPane: detailsOpenNow,
        dragging,
      } = swipeStateRef.current;
      if (dragging) return;
      const target = event.target;
      if (!(target instanceof Element)) return;
      if (startedWithOverlay || hasBlockingSwipeOverlay(target)) return;
      if (isClosed) {
        if (detailsOpenNow) return;
        if (
          target.closest(
            'input, textarea, select, [contenteditable="true"], [role="slider"]',
          )
        ) {
          return;
        }
        if (hasHorizontallyScrollableAncestor(target, container)) return;
      } else {
        if (!target.closest(".app-sidebar") && !target.closest(".app-scrim")) {
          return;
        }
        if (
          target.closest(
            'input, textarea, select, [contenteditable="true"], [role="slider"], .app-sidebar-resize',
          )
        ) {
          return;
        }
      }
      const touch = event.touches[0]!;
      const asideNode = container.querySelector<HTMLElement>(".app-sidebar");
      drawerWidth = Math.max(
        180,
        asideNode?.getBoundingClientRect().width ?? 276,
      );
      activeId = touch.identifier;
      startX = touch.clientX;
      startY = touch.clientY;
      lastX = touch.clientX;
      lastTime = performance.now();
      velocityX = 0;
      opening = isClosed;
      lock = null;
      pendingProgress = opening ? 0 : 1;
    };

    const onTouchMove = (event: TouchEvent) => {
      if (activeId === null) return;
      const touch = findTouch(event.touches, activeId);
      if (!touch) return;
      if (swipeStateRef.current.dragging) {
        activeId = null;
        if (lock === "horizontal") {
          resetSwipeDom();
          setSwiping(false);
        }
        return;
      }
      const dx = touch.clientX - startX;
      const dy = touch.clientY - startY;
      if (lock === null) {
        if (Math.hypot(dx, dy) < SWIPE_START_SLOP) return;
        const validDirection = opening ? dx > 0 : dx < 0;
        if (
          validDirection &&
          Math.abs(dx) > Math.abs(dy) * SWIPE_DIRECTION_RATIO
        ) {
          if (!event.cancelable) {
            activeId = null;
            return;
          }
          lock = "horizontal";
          const progress = opening ? dx / drawerWidth : 1 + dx / drawerWidth;
          pendingProgress = Math.max(0, Math.min(1, progress));
          paint();
          container.dataset.sidebarSwiping = "true";
          flushSync(() => setSwiping(true));
        } else {
          lock = "vertical";
          activeId = null;
          return;
        }
      }
      if (lock !== "horizontal") return;
      event.preventDefault();
      const now = performance.now();
      const dt = now - lastTime;
      if (dt > 0) {
        velocityX = (touch.clientX - lastX) / dt;
        lastX = touch.clientX;
        lastTime = now;
      }
      const raw = opening ? dx / drawerWidth : 1 + dx / drawerWidth;
      pendingProgress = Math.max(0, Math.min(1, raw));
      if (!frame) frame = requestAnimationFrame(paint);
    };

    const finishSwipe = (cancelled: boolean) => {
      if (activeId === null && lock !== "horizontal") return;
      const wasHorizontal = lock === "horizontal";
      activeId = null;
      lock = null;
      if (!wasHorizontal) return;
      resetSwipeDom();
      const releaseVelocity =
        performance.now() - lastTime < 100 ? velocityX : 0;
      const shouldOpen = cancelled
        ? !opening
        : opening
          ? pendingProgress > SWIPE_OPEN_THRESHOLD ||
            releaseVelocity > SWIPE_FLICK_VELOCITY
          : pendingProgress > SWIPE_CLOSE_THRESHOLD &&
            releaseVelocity > -SWIPE_FLICK_VELOCITY;
      flushSync(() => {
        setSwiping(false);
        if (shouldOpen) pinSidebar();
        else foldSidebar();
      });
      const suppressClick = (click: MouseEvent) => {
        click.preventDefault();
        click.stopPropagation();
      };
      window.addEventListener("click", suppressClick, {
        capture: true,
        once: true,
      });
      window.setTimeout(() => {
        window.removeEventListener("click", suppressClick, { capture: true });
      }, 100);
    };

    const onTouchEnd = (event: TouchEvent) => {
      if (activeId === null) return;
      if (findTouch(event.changedTouches, activeId)) finishSwipe(false);
    };
    const onTouchCancel = () => finishSwipe(true);

    window.addEventListener("pointerdown", capturePointerDown, {
      capture: true,
      passive: true,
    });
    container.addEventListener("touchstart", onTouchStart, { passive: true });
    container.addEventListener("touchmove", onTouchMove, { passive: false });
    container.addEventListener("touchend", onTouchEnd, { passive: true });
    container.addEventListener("touchcancel", onTouchCancel, { passive: true });
    return () => {
      resetSwipeDom();
      if (lock === "horizontal") setSwiping(false);
      window.removeEventListener("pointerdown", capturePointerDown, true);
      container.removeEventListener("touchstart", onTouchStart);
      container.removeEventListener("touchmove", onTouchMove);
      container.removeEventListener("touchend", onTouchEnd);
      container.removeEventListener("touchcancel", onTouchCancel);
    };
  }, [touchCompact]);
  const chatTitle =
    page === "chat" ? (conversation?.title ?? t.nav.newConversation) : null;
  const previousHeaderTitle = useRef(chatTitle);
  useLayoutEffect(() => {
    if (showHeader) previousHeaderTitle.current = chatTitle;
  }, [showHeader, chatTitle]);
  const headerTitle = showHeader ? chatTitle : previousHeaderTitle.current;
  const detailsTrigger = onToggleDetails ? (
    <IconButton
      aria-pressed={detailsOpen}
      data-details-trigger=""
      aria-label={detailsOpen ? t.nav.hideDetails : t.nav.showDetails}
      title={detailsOpen ? t.nav.hideDetails : t.nav.showDetails}
      onClick={onToggleDetails}
    >
      <PanelIcon className="button-icon" />
    </IconButton>
  ) : null;
  const conversationAct = async (action: () => Promise<unknown>) => {
    message.dismiss();
    try {
      await action();
      await reload();
    } catch (reason) {
      message.error(readError(reason));
    }
  };

  const aside = (
    <aside
      className="app-sidebar"
      id="pudding-sidebar"
      aria-label={t.nav.sidebar}
      aria-hidden={!sidebarVisible}
      inert={!sidebarVisible}
      onPointerEnter={!docked && !touchCompact ? showPeek : undefined}
      onPointerLeave={!docked && !touchCompact ? hidePeek : undefined}
    >
      {!frameless && (
        <div
          className="app-brand"
          onPointerDown={(event) => {
            if (!window.ipc || event.button !== 0) return;
            if (
              event.target instanceof Element &&
              event.target.closest("button")
            )
              return;
            void api.windowDrag();
          }}
        >
          <Wordmark />
          <IconButton
            title={collapseLabel}
            aria-label={collapseLabel}
            data-usage-guide={sidebarVisible ? "sidebar" : undefined}
            onClick={foldSidebar}
          >
            <SidebarIcon className="button-icon" />
          </IconButton>
        </div>
      )}
      <button className="app-new" onClick={() => startNew(null)}>
        <PlusIcon className="button-icon" />
        <span>{t.nav.newChat}</span>
      </button>
      <nav className="app-nav" aria-label={t.nav.mainNav}>
        {NAV.map(({ page: target, labelKey, Icon }) => (
          <button
            key={target}
            className={`app-nav-item${page === target ? " is-active" : ""}`}
            aria-current={page === target ? "page" : undefined}
            data-usage-guide={target}
            onClick={() => openSidebarPage(target)}
          >
            <Icon className="app-nav-icon" />
            <span className="app-nav-label">{t.nav[labelKey]}</span>
            {target === "tasks" && bootstrap.tasks.some(isTaskRunActive) && (
              <RunningCountBadge title={t.nav.runningBadge}>
                {bootstrap.tasks.filter(isTaskRunActive).length}
              </RunningCountBadge>
            )}
          </button>
        ))}
      </nav>
      <div className="app-sidebar-tools">
        <div className="app-section-head">
          <span>{t.app.recent}</span>
          <IconButton
            title={t.nav.newGroup}
            aria-label={t.nav.newGroup}
            onClick={() => {
              const next = createGroup(layout);
              const created = next.groups[next.groups.length - 1];
              if (!created) return;
              persistLayout(next);
              setRenamingGroupId(created.id);
            }}
          >
            <FolderIcon className="button-icon" />
          </IconButton>
        </div>
        <SearchField
          compact
          aria-label={t.nav.searchConversations}
          placeholder={t.nav.searchPlaceholder}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      </div>
      <div className="app-conversations" ref={list}>
        <ul
          data-sd-list
          onPointerDown={(event) => {
            if (!ghost) return;
            event.preventDefault();
          }}
        >
          {grouped.groups.map(({ group, items }) => (
            <GroupRow
              key={group.id}
              group={group}
              items={items}
              page={page}
              conversationId={conversationId}
              bootstrap={bootstrap}
              layout={shownLayout}
              persistLayout={persistLayout}
              draggingId={ghost?.id}
              onDragArm={armDrag}
              onConversation={openExisting}
              onAct={conversationAct}
              draft={showDraft && destinationGroupId === group.id}
              renaming={renamingGroupId === group.id}
              onRenaming={(open) => setRenamingGroupId(open ? group.id : null)}
              onNew={() => startNew(group.id)}
              onDelete={() => {
                if (destinationRef.current === group.id) setDestination(null);
                persistLayout(deleteGroup(layout, group.id));
              }}
            />
          ))}
          {showDraft && !destinationGroupId && <DraftRow />}
          {grouped.ungrouped.map((entry) => (
            <ConversationRow
              key={entry.id}
              entry={entry}
              current={page === "chat" && conversationId === entry.id}
              running={bootstrap.tasks.find(
                (task) => task.conversationId === entry.id && isRunning(task),
              )}
              onOpen={() => openExisting(entry.id)}
              onAct={conversationAct}
              draggingId={ghost?.id}
              onDragArm={armDrag}
            />
          ))}
          {ghost?.kind === "conversation" && (
            <li
              data-sd-slot="ungrouped"
              className="app-drop-end"
              aria-hidden="true"
            />
          )}
          {!conversations.length && !showDraft && query.trim() ? (
            <li className="app-conversation-empty">{t.nav.noMatch}</li>
          ) : null}
        </ul>
      </div>
      {connectionTargets.length > 0 && (
        <div className="app-sidebar-status">
          <button
            className="app-connection"
            onClick={() => openSidebarPage("bridge")}
          >
            {connectionTarget?.icon ? (
              <img
                className="app-nav-icon"
                src={connectionTarget.icon}
                alt=""
              />
            ) : (
              <BridgeIcon className="app-nav-icon" />
            )}
            <span>
              {connectionTarget
                ? connectionTarget.manifest.name
                : t.connection.title}
            </span>
            <small>{bridgeLabel}</small>
          </button>
        </div>
      )}
      <div className="app-sidebar-foot">
        <SidebarAccount
          onHelp={() => {
            if (!wide) foldSidebar();
            window.dispatchEvent(
              new CustomEvent("pudding:open-release-notes", {
                detail: "guide",
              }),
            );
          }}
          onSettings={() => openSidebarPage("settings")}
        />
      </div>
      <div
        className="app-sidebar-resize"
        role="separator"
        aria-orientation="vertical"
        aria-label={t.nav.resizeSidebar}
        title={t.nav.resizeSidebar}
        aria-valuenow={sidebarWidth}
        aria-valuemin={SIDEBAR_MIN_WIDTH}
        aria-valuemax={SIDEBAR_MAX_WIDTH}
        onPointerDown={onResizePointerDown}
      />
    </aside>
  );

  return (
    <>
      {frameless && (
        <TitleBar
          navigation={navigation}
          sidebar={{
            expanded: sidebarVisible,
            label: sidebarVisible ? collapseLabel : t.nav.expandSidebar,
            onToggle: sidebarVisible ? foldSidebar : pinSidebar,
            onNewChat: sidebarVisible ? undefined : () => startNew(null),
          }}
        />
      )}
      <div
        className="app-shell"
        ref={shell}
        data-collapsed={!docked}
        data-drawer={overlayOpen}
        data-resizing={resizing}
        data-details={detailsPane}
        data-compact-web={compact}
        data-touch-compact={touchCompact}
        data-header-open={showHeader}
        style={
          {
            "--sidebar-user-width": `${resizingRef.current ? widthRef.current : sidebarWidth}px`,
            "--sidebar-width": `${docked ? (resizingRef.current ? widthRef.current : sidebarWidth) : 0}px`,
          } as CSSProperties
        }
      >
        {!docked && !compact && (
          <div
            className="app-sidebar-peek"
            onPointerEnter={showPeek}
            onPointerDown={showPeek}
            onPointerLeave={hidePeek}
          />
        )}
        {aside}
        {scrimPresent && (
          <button
            ref={scrim}
            inert={!scrimOpen}
            className="app-scrim"
            aria-label={t.nav.closeSidebar}
            onClick={foldSidebar}
          />
        )}
        <main className="app-main" inert={!wide && !collapsed}>
          <div
            className="app-header-slot"
            data-open={showHeader}
            inert={!showHeader}
          >
            {touchCompact ? (
              <header className="app-header app-header-mobile">
                {mobileSettings ? (
                  <IconButton
                    aria-label={t.settings.exit}
                    title={t.settings.exit}
                    onClick={onExitSettings}
                  >
                    <ChevronIcon className="button-icon" />
                  </IconButton>
                ) : (
                  <IconButton
                    aria-label={t.nav.expandSidebar}
                    aria-controls="pudding-sidebar"
                    aria-expanded={sidebarVisible}
                    data-usage-guide={sidebarVisible ? undefined : "sidebar"}
                    onClick={pinSidebar}
                  >
                    <SidebarIcon className="button-icon" />
                  </IconButton>
                )}
                {mobileSettings ? (
                  <h1>{t.account.settings}</h1>
                ) : chatTitle !== null ? (
                  <h1>{chatTitle}</h1>
                ) : (
                  <Wordmark />
                )}
                <div className="app-header-actions">
                  {!mobileSettings && (
                    <IconButton
                      aria-label={t.nav.newChat}
                      onClick={() => startNew(null)}
                    >
                      <PlusIcon className="button-icon" />
                    </IconButton>
                  )}
                  {detailsTrigger}
                </div>
              </header>
            ) : (
              <header className="app-header">
                <div className="app-header-title">
                  {!frameless && (
                    <div
                      className="app-header-fold"
                      data-collapsed={collapsed || compact}
                      inert={!collapsed || overlayOpen}
                    >
                      <IconButton
                        title={t.nav.expandSidebar}
                        aria-label={t.nav.expandSidebar}
                        data-usage-guide={
                          sidebarVisible ? undefined : "sidebar"
                        }
                        onClick={pinSidebar}
                      >
                        <SidebarIcon className="button-icon" />
                      </IconButton>
                      <IconButton
                        title={t.nav.newChat}
                        aria-label={t.nav.newChat}
                        onClick={() => startNew(null)}
                      >
                        <PlusIcon className="button-icon" />
                      </IconButton>
                    </div>
                  )}
                  {headerTitle !== null && <h1>{headerTitle}</h1>}
                </div>
                {detailsTrigger && (
                  <div className="app-header-actions">{detailsTrigger}</div>
                )}
              </header>
            )}
          </div>

          <div className="app-body" ref={body}>
            <div className="app-view" inert={compact && detailsPane}>
              {children}
            </div>
            <div
              ref={detailsSlot}
              className="details-slot"
              data-open={detailsPane}
              aria-hidden={!detailsPane}
              inert={!detailsPane}
            >
              {detailsPane
                ? details
                : detailsPresent
                  ? previousDetails.current
                  : null}
            </div>
          </div>
        </main>
        {ghost
          ? createPortal(
              <div
                className="app-drag-ghost"
                ref={ghostNode}
                style={{
                  left: 0,
                  top: 0,
                  transform: `translate3d(${ghost.x - ghost.grabX}px,${ghost.y - ghost.grabY}px,0)`,
                  width: ghost.width,
                  height: ghost.height,
                }}
              >
                {ghost.label}
              </div>,
              document.body,
            )
          : null}
      </div>
      <UsageGuide
        open={usageGuideOpen}
        interactiveSidebar={frameless || touchCompact}
        swipeSidebar={touchCompact}
        revealSidebar={revealSidebarForGuide}
        onClose={onUsageGuideClose}
      />
    </>
  );
}

/** 只移动放不下的文字。侧栏拖宽、按钮显隐和标题更新都可能改变可读范围。 */
function SidebarTitle({ children }: { children: string }) {
  const clip = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const viewport = clip.current!;
    const text = viewport.firstElementChild!;
    let available = 0;
    let natural = 0;
    const observer = new ResizeObserver((entries) => {
      for (const { target, contentRect } of entries) {
        if (target === viewport) available = contentRect.width;
        else natural = contentRect.width;
      }
      const overflow = Math.max(0, natural - available);
      viewport.toggleAttribute("data-overflow", overflow > 0);
      viewport.style.setProperty("--title-overflow", String(overflow));
    });
    observer.observe(viewport);
    observer.observe(text);
    return () => observer.disconnect();
  }, []);
  return (
    <span ref={clip} className="app-conversation-title">
      <span>{children}</span>
    </span>
  );
}

function DraftRow({ nested = false }: { nested?: boolean }) {
  const t = useT();
  return (
    <li className={`is-current${nested ? " is-nested" : ""}`}>
      <button type="button" aria-current="page">
        <SidebarTitle>{t.nav.newConversation}</SidebarTitle>
      </button>
    </li>
  );
}

function GroupContextMenu({
  point,
  onRename,
  onDelete,
  onClose,
}: {
  point: { x: number; y: number } | null;
  onRename(): void;
  onDelete(): void;
  onClose(): void;
}) {
  const t = useT();
  const root = useRef<HTMLDivElement>(null);
  const open = point !== null;
  const present = usePresence(open, root, { y: -4, duration: 180 });
  const [pos, setPos] = useState({ left: 0, top: 0 });
  useLayoutEffect(() => {
    const node = root.current;
    if (!node || !point) return;
    const rect = node.getBoundingClientRect();
    setPos({
      left: Math.max(8, Math.min(point.x, window.innerWidth - rect.width - 8)),
      top: Math.max(8, Math.min(point.y, window.innerHeight - rect.height - 8)),
    });
  }, [point]);
  useEffect(() => {
    if (!open) return;
    const onDown = (event: MouseEvent) => {
      if (
        event.target instanceof Node &&
        root.current?.contains(event.target)
      ) {
        return;
      }
      onClose();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    document.addEventListener("scroll", onClose, true);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("scroll", onClose, true);
    };
  }, [open, onClose]);
  if (!present) return null;
  return createPortal(
    <div
      ref={root}
      className="app-context-menu"
      role="menu"
      aria-label={t.app.group}
      inert={!open}
      aria-hidden={!open}
      style={{ left: pos.left, top: pos.top }}
    >
      <button
        type="button"
        role="menuitem"
        onClick={() => {
          onClose();
          onRename();
        }}
      >
        重命名
      </button>
      <button
        type="button"
        role="menuitem"
        onClick={() => {
          onClose();
          onDelete();
        }}
      >
        {t.app.deleteGroup}
      </button>
    </div>,
    document.body,
  );
}

function GroupRow({
  group,
  items,
  page,
  conversationId,
  bootstrap,
  layout,
  persistLayout,
  draggingId,
  onDragArm,
  onConversation,
  onAct,
  draft = false,
  renaming = false,
  onRenaming,
  onNew,
  onDelete,
}: {
  group: { id: string; name: string; collapsed: boolean };
  items: ConversationInfo[];
  page: Page;
  conversationId?: string | undefined;
  bootstrap: Bootstrap;
  layout: GroupLayout;
  persistLayout(next: GroupLayout): void;
  draggingId?: string | undefined;
  onDragArm(event: PointerEvent<HTMLElement>, item: DragItem): void;
  onConversation(id: string): void;
  onAct(action: () => Promise<unknown>): void;
  draft?: boolean;
  renaming?: boolean;
  onRenaming(open: boolean): void;
  onNew(): void;
  onDelete(): void;
}) {
  const t = useT();
  const [editing, setEditing] = useState(renaming);
  const [name, setName] = useState(group.name);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const [asking, setAsking] = useState(false);
  useEffect(() => setName(group.name), [group.name]);
  useEffect(() => {
    if (renaming) setEditing(true);
  }, [renaming]);
  const stopEditing = (save: boolean) => {
    setEditing(false);
    onRenaming(false);
    if (save) persistLayout(renameGroup(layout, group.id, name));
  };
  const remove = () => {
    if (!items.length && !draft) {
      onDelete();
      return;
    }
    setAsking(true);
  };
  const showBody = items.length > 0 || draft;
  return (
    <li
      className={`app-group${draggingId === group.id ? " is-source" : ""}`}
      data-sd-slot="group"
      data-sd-id={group.id}
    >
      {editing ? (
        <InlineRename
          label={t.app.groupName}
          value={name}
          onChange={setName}
          onSubmit={() => stopEditing(true)}
          onCancel={() => stopEditing(false)}
        />
      ) : (
        <div
          className="app-group-head"
          onPointerDown={(event) =>
            onDragArm(event, { kind: "group", id: group.id, label: group.name })
          }
          onContextMenu={(event) => {
            event.preventDefault();
            event.stopPropagation();
            setMenu({ x: event.clientX, y: event.clientY });
          }}
        >
          <button
            type="button"
            className="app-group-toggle"
            aria-expanded={!group.collapsed}
            aria-label={group.name}
            onClick={() =>
              persistLayout(
                setGroupCollapsed(layout, group.id, !group.collapsed),
              )
            }
          >
            <span className="app-group-disclose" aria-hidden="true">
              <span className="app-row-lead">
                <DisclosureChevron
                  expanded={!group.collapsed}
                  className="app-group-chevron"
                />
              </span>
            </span>
            <SidebarTitle>{group.name}</SidebarTitle>
            <small aria-hidden="true">{items.length}</small>
          </button>
          <div className="app-conversation-actions">
            <IconButton
              aria-label={t.app.newChatInGroup}
              title={t.app.newChatInGroup}
              onClick={onNew}
            >
              <PlusIcon className="button-icon" />
            </IconButton>
          </div>
        </div>
      )}
      <GroupContextMenu
        point={menu}
        onRename={() => {
          setEditing(true);
          onRenaming(true);
        }}
        onDelete={remove}
        onClose={() => setMenu(null)}
      />
      {showBody && (
        <div
          className={`app-group-chats${group.collapsed ? " is-collapsed" : ""}`}
          inert={group.collapsed}
        >
          <ul className="app-group-chats-inner">
            {draft && <DraftRow nested />}
            {items.map((entry) => (
              <ConversationRow
                key={entry.id}
                entry={entry}
                current={page === "chat" && conversationId === entry.id}
                running={bootstrap.tasks.find(
                  (task) => task.conversationId === entry.id && isRunning(task),
                )}
                onOpen={() => onConversation(entry.id)}
                onAct={onAct}
                nested
                groupId={group.id}
                draggingId={draggingId}
                onDragArm={onDragArm}
              />
            ))}
          </ul>
        </div>
      )}
      <ConfirmDialog
        open={asking}
        title={t.app.deleteGroup}
        confirmLabel={t.app.deleteGroup}
        onClose={() => setAsking(false)}
        onConfirm={() => {
          setAsking(false);
          onDelete();
        }}
      >
        <p>删除「{group.name}」后，里面的对话会回到未分组。</p>
      </ConfirmDialog>
    </li>
  );
}

function ConversationRow({
  entry,
  current,
  running,
  onOpen,
  onAct,
  nested = false,
  groupId = null,
  draggingId,
  onDragArm,
}: {
  entry: ConversationInfo;
  current: boolean;
  running?: { state: string } | undefined;
  onOpen(): void;
  onAct(action: () => Promise<unknown>): void;
  nested?: boolean;
  groupId?: string | null;
  draggingId?: string | undefined;
  onDragArm(event: PointerEvent<HTMLElement>, item: DragItem): void;
}) {
  const t = useT();
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState(entry.title);
  const [previewingDelete, setPreviewingDelete] = useState(false);
  const [asking, setAsking] = useState<{
    title: string;
    tasks: number;
    keeps: string;
  } | null>(null);
  useEffect(() => setTitle(entry.title), [entry.title]);
  if (editing) {
    return (
      <li className={current ? "is-current" : undefined}>
        <InlineRename
          label={t.app.conversationName}
          value={title}
          onChange={setTitle}
          onSubmit={() => {
            setEditing(false);
            void onAct(() => api.renameConversation(entry.id, title));
          }}
          onCancel={() => setEditing(false)}
        />
      </li>
    );
  }
  return (
    <>
      <li
        className={`${current ? "is-current" : ""}${nested ? " is-nested" : ""}${
          draggingId === entry.id ? " is-source" : ""
        }`.trim()}
        data-sd-slot="conversation"
        data-sd-id={entry.id}
        data-sd-group={groupId ?? ""}
        onPointerDown={(event) =>
          onDragArm(event, {
            kind: "conversation",
            id: entry.id,
            label: entry.title,
          })
        }
      >
        <button aria-current={current ? "page" : undefined} onClick={onOpen}>
          {running && (
            <span
              className="conversation-status running"
              title={taskLabels[running.state] ?? t.app.running}
              aria-label={taskLabels[running.state] ?? t.app.running}
            />
          )}
          <SidebarTitle>{entry.title}</SidebarTitle>
        </button>
        <div className="app-conversation-actions">
          <IconButton
            aria-label={t.app.rename}
            title={t.app.rename}
            onClick={() => setEditing(true)}
          >
            <EditIcon className="button-icon" />
          </IconButton>
          <IconButton
            aria-label={t.app.deleteConversation}
            title={t.app.deleteConversation}
            disabled={previewingDelete}
            onClick={() => {
              setPreviewingDelete(true);
              void onAct(async () => {
                try {
                  const first = await api.deleteConversation(entry.id, false);
                  if (!first.requiresConfirmation) return;
                  setAsking({
                    title: first.affects?.title ?? entry.title,
                    tasks: first.affects?.taskCount ?? 0,
                    keeps: first.keeps ?? "",
                  });
                } finally {
                  setPreviewingDelete(false);
                }
              });
            }}
          >
            <TrashIcon className="button-icon" />
          </IconButton>
        </div>
      </li>
      <ConfirmDialog
        open={asking != null}
        title={t.app.deleteConversation}
        confirmLabel={t.app.deleteConversation}
        onClose={() => setAsking(null)}
        onConfirm={() => {
          const preview = asking;
          setAsking(null);
          if (!preview) return;
          void onAct(async () => {
            const result = await api.deleteConversation(entry.id, true);
            if (result.deleted) forgetSession(entry.id);
            return result;
          });
        }}
      >
        {asking ? (
          <>
            <p>
              会永久删除「{asking.title}」里的消息和运行记录
              {asking.tasks ? `，其中 ${asking.tasks} 个快捷任务会保留` : ""}。
            </p>
            {asking.keeps ? <p>{asking.keeps}</p> : null}
          </>
        ) : null}
      </ConfirmDialog>
    </>
  );
}
