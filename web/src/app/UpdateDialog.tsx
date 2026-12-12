import { useLayoutEffect, useMemo, useRef, useState } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { Button, SlidingTabs } from "@pudding/ui";
import { Dialog } from "@pudding/ui/overlay/Dialog";
import { useT, type Text } from "../i18n";
import "./UpdateDialog.css";
import guideSource from "./release-notes/guide.md?raw";
import faqSource from "./release-notes/faq.md?raw";

const changelogSource = __APP_RELEASE_NOTES__;
export const hasReleaseNotes = Boolean(changelogSource.trim());

/** 更新说明按当前产品版本加载，允许修复版本不提供日志。 */
const CHANGELOG_VERSION = __APP_VERSION__;

function tabs(t: Text): Array<{ key: string; title: string; source: string }> {
  return [
    ...(hasReleaseNotes
      ? [
          {
            key: "changelog",
            title: t.update.changelog,
            source: changelogSource,
          },
        ]
      : []),
    { key: "guide", title: t.update.guide, source: guideSource },
    { key: "faq", title: t.update.faq, source: faqSource },
  ];
}

/**
 * 版本更新弹窗。启动时由 App 在「本地记录的版本 != 当前版本」时打开，
 * 包括第一次使用（无记录）。
 */
export function UpdateDialog({
  open,
  onClose,
  onStartUsageGuide,
  initialTab = "changelog",
}: {
  open: boolean;
  onClose(): void;
  onStartUsageGuide(): void;
  /** 打开时落在哪个标签页；入口是「使用说明」时传 guide。 */
  initialTab?: string;
}) {
  const t = useT();
  const body = useRef<HTMLDivElement>(null);
  const [tab, setTab] = useState(initialTab);
  useLayoutEffect(() => {
    if (open) setTab(initialTab);
  }, [open, initialTab]);
  const items = useMemo(() => tabs(t), [t]);
  const active = items.find((item) => item.key === tab) ?? items[0];
  useLayoutEffect(() => {
    if (open && body.current) body.current.scrollTop = 0;
  }, [tab, open]);
  if (!active) return null;
  return (
    <Dialog
      title={
        active.key === "guide"
          ? t.account.help
          : active.key === "faq"
            ? t.update.faq
            : t.update.title
      }
      open={open}
      onClose={onClose}
      footer={
        <>
          {active.key === "guide" && (
            <Button variant="subtle" onClick={onStartUsageGuide}>
              {t.usageGuide.start}
            </Button>
          )}
          <Button variant="primary" onClick={onClose}>
            {t.update.done}
          </Button>
        </>
      }
    >
      <div className="update-dialog" data-tab={active.key}>
        <div className="update-dialog-toolbar">
          <div
            className="update-dialog-tabs"
            onKeyDown={(event) => {
              if (
                !["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)
              )
                return;
              event.preventDefault();
              const index = items.indexOf(active);
              const at =
                event.key === "Home"
                  ? 0
                  : event.key === "End"
                    ? items.length - 1
                    : (index +
                        (event.key === "ArrowRight" ? 1 : -1) +
                        items.length) %
                      items.length;
              const next = items[at];
              if (!next) return;
              setTab(next.key);
              event.currentTarget.querySelectorAll("button")[at]?.focus();
            }}
          >
            <SlidingTabs
              items={items.map((item) => ({ id: item.key, name: item.title }))}
              value={active.key}
              ariaLabel={t.update.title}
              onChange={setTab}
            />
          </div>
          <span className="update-dialog-version">v{CHANGELOG_VERSION}</span>
        </div>
        <div
          ref={body}
          className="update-dialog-body"
          role="region"
          aria-label={active.title}
          tabIndex={0}
        >
          <article className="update-dialog-article" key={active.key}>
            <Markdown
              remarkPlugins={[remarkGfm]}
              components={{
                a({ node: _node, href, ...props }) {
                  const destination = /^(guide|faq|changelog[^/?#]*)\.md$/.exec(
                    href ?? "",
                  )?.[1];
                  if (!destination) return <a {...props} href={href} />;
                  const key =
                    destination === "guide" || destination === "faq"
                      ? destination
                      : "changelog";
                  return (
                    <button
                      className="update-dialog-link"
                      type="button"
                      onClick={() => setTab(key)}
                    >
                      {props.children}
                    </button>
                  );
                },
              }}
            >
              {active.source.replace(/^# [^\r\n]+\r?\n+/, "")}
            </Markdown>
          </article>
        </div>
      </div>
    </Dialog>
  );
}
