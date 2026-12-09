import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import { ClockIcon, PlusIcon, ToolIcon } from "@pudding/ui/icons";
import { usePresence } from "@pudding/ui/motion";
import type { SkillInfo } from "../../ipc/types";
import "./SkillMenu.css";

/** 内建技能的用户可读名称；其余技能按短描述或名字回退，菜单里不再展示 `$命令号`。 */
const SKILL_LABELS: Record<string, string> = {
  "create-shortcut": "创建快捷任务",
  "create-schedule": "创建定时任务",
};

export function manualSkills(skills: SkillInfo[]): SkillInfo[] {
  const order = (name: string) =>
    name === "create-shortcut" ? 0 : name === "create-schedule" ? 1 : 2;
  return skills
    .filter((skill) => skill.enabled !== false && skill.available !== false)
    .sort((left, right) => order(left.name) - order(right.name));
}

export function skillLabel(skill: SkillInfo): string {
  if (skill.displayName?.trim()) return skill.displayName.trim();
  const known = SKILL_LABELS[skill.name];
  if (known) return known;
  // 长机器描述截断会变成假标题：只有本身就很短的首句才当名称，否则回退技能名。
  const line = (skill.description.split(/[。；;：:\n（(]/, 1)[0] ?? "").trim();
  return line.length > 0 && line.length <= 24 ? line : skill.name;
}

export function skillCommandName(skill: SkillInfo): string {
  return skill.displayName?.trim() || skill.name;
}

/** `/` 菜单的筛选：显示名与内部名都可匹配。 */
export function filterSkills(skills: SkillInfo[], query: string): SkillInfo[] {
  const q = query.trim().toLowerCase();
  if (!q) return skills;
  return skills.filter(
    (skill) =>
      skillLabel(skill).toLowerCase().includes(q) ||
      skill.name.toLowerCase().includes(q),
  );
}

/**
 * 输入框左下角的技能入口：列出可手动调用的技能，点选把 `$技能名` 插进输入框。
 * 运行时把 `$技能名` 识别为显式装载指令。
 * 受控 slash 模式：用户在输入框里打 `/` 时由 ChatPage 传入查询与高亮下标，
 * 复用同一份 popover 渲染，焦点保持在输入框里。
 */
export function SkillMenu({
  skills,
  disabled,
  onPick,
  slash,
  onSlashPick,
  onSlashClose,
  anchorElement,
}: {
  skills: SkillInfo[];
  disabled?: boolean;
  onPick(name: string): void;
  slash?: { query: string; index: number } | null;
  onSlashPick?(name: string): void;
  onSlashClose?(): void;
  anchorElement?: HTMLElement | null;
}) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const exitItems = useRef<SkillInfo[]>([]);
  const slashItems = slash ? filterSkills(skills, slash.query) : [];
  const slashOpen = !!slash && slashItems.length > 0;
  const activeIndex =
    slash && slashItems.length
      ? Math.min(slash.index, slashItems.length - 1)
      : -1;
  const popOpen = !disabled && skills.length > 0 && (open || slashOpen);
  const present = usePresence(popOpen, menu, { y: 4, duration: 180 });
  const shownItems = popOpen
    ? slashOpen
      ? slashItems
      : skills
    : exitItems.current;
  const close = () => {
    setOpen(false);
    onSlashClose?.();
  };
  useEffect(() => {
    if (disabled || !skills.length) setOpen(false);
  }, [disabled, skills.length]);

  useLayoutEffect(() => {
    if (popOpen) exitItems.current = shownItems;
  }, [popOpen, shownItems]);

  useLayoutEffect(() => {
    if (!popOpen) return;
    const el = slashOpen && anchorElement ? anchorElement : trigger.current;
    const pop = menu.current;
    if (!el || !pop) return;
    const place = () => {
      const anchor = el.getBoundingClientRect();
      const margin = 8;
      const maxTop = innerHeight - pop.offsetHeight - margin;
      const above = anchor.top - pop.offsetHeight - 6;
      const top =
        above >= margin
          ? above
          : Math.max(margin, Math.min(anchor.bottom + 6, maxTop));
      const left = Math.max(
        margin,
        Math.min(anchor.left, innerWidth - pop.offsetWidth - margin),
      );
      pop.style.left = left + "px";
      pop.style.top = top + "px";
      pop.dataset.side = above >= margin ? "top" : "bottom";
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(el);
    observer.observe(pop);
    return () => observer.disconnect();
  }, [popOpen, slashOpen, anchorElement]);

  useEffect(() => {
    if (!popOpen) return;
    const onDown = (event: Event) => {
      if (
        !menu.current?.contains(event.target as Node) &&
        !trigger.current?.contains(event.target as Node)
      )
        close();
    };
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // 只有按钮手动打开时把焦点还给 +；slash 模式焦点留在输入框，外点也不抢焦点。
      const manual = !slashOpen && open;
      close();
      if (manual) trigger.current?.focus();
    };
    // 菜单内部滚动（scrollIntoView 高亮项）与锚元素自身的滚动都不算脱锚；
    // 只有外部视口滚动或窗口变化才收起。
    const onScroll = (event: Event) => {
      const target = event.target as Node | null;
      if (menu.current?.contains(target)) return;
      if (
        anchorElement &&
        (target === anchorElement || anchorElement.contains(target))
      )
        return;
      close();
    };
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", close);
    document.addEventListener("pointerdown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", close);
    };
  }, [popOpen, slashOpen, open, anchorElement, onSlashClose]);

  useLayoutEffect(() => {
    const pop = menu.current;
    const item = pop?.querySelector<HTMLElement>('[data-active="true"]');
    if (!slashOpen || !popOpen || !pop || !item) return;
    const panel = pop.getBoundingClientRect();
    const row = item.getBoundingClientRect();
    if (row.top < panel.top) pop.scrollTop += row.top - panel.top;
    else if (row.bottom > panel.bottom)
      pop.scrollTop += row.bottom - panel.bottom;
  }, [slashOpen, activeIndex, slash?.query, popOpen]);

  const onMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!popOpen) return;
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const items = Array.from(
      menu.current?.querySelectorAll<HTMLButtonElement>("button") ?? [],
    );
    if (!items.length) return;
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    const next =
      (index + (event.key === "ArrowDown" ? 1 : -1) + items.length) %
      items.length;
    items[next]?.focus();
  };

  return (
    <div className="skill-menu" data-open={popOpen}>
      <button
        ref={trigger}
        type="button"
        className="icon-button skill-menu-trigger sd-composer-leading-action"
        aria-label="快捷命令"
        title="快捷命令"
        aria-haspopup="menu"
        aria-expanded={popOpen}
        disabled={disabled || !skills.length}
        onClick={() => (popOpen ? close() : setOpen(true))}
      >
        <PlusIcon className="button-icon" />
      </button>
      {present &&
        createPortal(
          <div
            ref={menu}
            className="skill-menu-popover"
            role="menu"
            aria-label="快捷命令"
            data-state={popOpen ? "open" : "closing"}
            inert={!popOpen}
            aria-hidden={!popOpen}
            onKeyDown={onMenuKeyDown}
          >
            {shownItems.map((skill, index) => (
              <button
                key={skill.name}
                type="button"
                role="menuitem"
                data-active={slashOpen && index === activeIndex}
                disabled={!popOpen}
                onClick={() => {
                  if (!popOpen) return;
                  // 先统一关闭（清掉手动打开与 slash 状态）再插入。
                  close();
                  if (slashOpen) onSlashPick?.(skill.name);
                  else onPick(skill.name);
                }}
              >
                {skill.name === "create-schedule" ? (
                  <ClockIcon className="skill-menu-item-icon" />
                ) : (
                  <ToolIcon className="skill-menu-item-icon" />
                )}
                <strong>{skillLabel(skill)}</strong>
              </button>
            ))}
          </div>,
          document.body,
        )}
    </div>
  );
}
