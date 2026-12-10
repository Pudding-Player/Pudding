import { useEffect, useRef, useState } from "react";
import { BrandIcon, HelpIcon, SettingsIcon } from "@pudding/ui/icons";
import { ThemeSwitch } from "@pudding/ui/controls/ThemeSwitch";
import { SettingRow } from "@pudding/ui/controls/SettingRow";
import { useTheme, writeTheme } from "../../appearance";
import { useT } from "../../i18n";
import { usePresence } from "@pudding/ui/motion";

export function SidebarAccount({
  onHelp,
  onSettings,
}: {
  onHelp(): void;
  onSettings(): void;
}) {
  const [open, setOpen] = useState(false);
  const menu = useRef<HTMLDivElement>(null);
  const present = usePresence(open, menu, { scale: 1 });
  const t = useT();
  const theme = useTheme();
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const keyboardOpen = useRef(false);

  useEffect(() => {
    if (!open || !present) return;
    if (keyboardOpen.current) {
      root.current
        ?.querySelector<HTMLButtonElement>(".app-account-menu button")
        ?.focus({ preventScroll: true });
      keyboardOpen.current = false;
    }
    const close = (event: MouseEvent) => {
      if (!(event.target instanceof Node)) return;
      if (root.current?.contains(event.target)) return;
      setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      setOpen(false);
      trigger.current?.focus({ preventScroll: true });
    };
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("mousedown", close);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [open, present]);

  return (
    <div
      className="app-account-row"
      ref={root}
      onBlur={(event) => {
        const next = event.relatedTarget;
        if (!(next instanceof Node) || event.currentTarget.contains(next))
          return;
        setOpen(false);
      }}
    >
      <div className="app-account-slot">
        <button
          id="app-account-trigger"
          ref={trigger}
          type="button"
          className="app-account"
          aria-haspopup="menu"
          aria-expanded={open}
          data-usage-guide="settings"
          aria-controls="app-account-menu"
          onClick={() => setOpen((value) => !value)}
          onKeyDown={(event) => {
            if (["ArrowUp", "ArrowDown"].includes(event.key)) {
              event.preventDefault();
              keyboardOpen.current = true;
              setOpen(true);
            } else if (event.key === "Enter" || event.key === " ") {
              keyboardOpen.current = !open;
            }
          }}
        >
          <span className="app-account-avatar">
            <BrandIcon />
          </span>
          <span className="app-account-copy">
            <strong>{t.account.localUser}</strong>
            <small>{t.account.onThisMachine}</small>
          </span>
        </button>
      </div>
      {present && (
        <div
          id="app-account-menu"
          data-theme-control-group=""
          ref={menu}
          className="app-account-menu"
          data-open={open}
          inert={!open}
          aria-hidden={!open}
          role="menu"
          aria-label={t.account.menu}
          onKeyDown={(event) => {
            const { key, currentTarget } = event;
            if (!["ArrowUp", "ArrowDown", "Home", "End"].includes(key)) return;
            const items = Array.from(
              currentTarget.querySelectorAll<HTMLButtonElement>(
                '[role="menuitem"], [role="menuitemcheckbox"]',
              ),
            );
            const current = items.findIndex(
              (item) => item === document.activeElement,
            );
            const next =
              key === "Home"
                ? 0
                : key === "End"
                  ? items.length - 1
                  : (current + (key === "ArrowDown" ? 1 : -1) + items.length) %
                    items.length;
            event.preventDefault();
            items[next]?.focus({ preventScroll: true });
          }}
        >
          <div className="app-account-menu-prefs">
            <SettingRow label={t.settings.theme} compact>
              <ThemeSwitch
                theme={theme}
                onChange={writeTheme}
                role="menuitemcheckbox"
              />
            </SettingRow>
          </div>
          <div className="app-account-menu-links">
            <button
              type="button"
              className="app-account-more"
              role="menuitem"
              onClick={() => {
                trigger.current?.focus({ preventScroll: true });
                setOpen(false);
                onHelp();
              }}
            >
              <HelpIcon className="button-icon" />
              {t.account.help}
            </button>
            <button
              type="button"
              className="app-account-more"
              role="menuitem"
              onClick={() => {
                trigger.current?.focus({ preventScroll: true });
                setOpen(false);
                onSettings();
              }}
            >
              <SettingsIcon className="button-icon" />
              {t.account.settings}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
