import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { PlusIcon, PluginIcon } from "@pudding/ui/icons";
import { useFlipList } from "@pudding/ui/motion";
import { useT } from "../../i18n";
import { connectionPlugins, pluginConnected } from "../../ipc/providers";
import type { Bootstrap, PluginInfo } from "../../ipc/types";
import "./connection-dock.css";

export function ConnectionDock({
  bootstrap,
  onOpen,
}: {
  bootstrap: Bootstrap;
  onOpen(id?: string): void;
}) {
  const t = useT();
  const { plugins, bridge } = bootstrap;
  const track = useRef<HTMLDivElement>(null);
  const candidates = useMemo(
    () => connectionPlugins({ plugins, bridge }),
    [plugins, bridge],
  );
  const live = useMemo(
    () =>
      new Map(
        candidates
          .filter((p) => pluginConnected(bridge, p, candidates.length))
          .map((p) => [p.manifest.id, p]),
      ),
    [candidates, bridge],
  );
  const next = candidates.find((p) => !live.has(p.manifest.id));
  // 按建立连接的顺序插卡。状态轮询不会重排已有卡片，离线项保留到抽出动画结束。
  const [cards, setCards] = useState<PluginInfo[]>(() => [...live.values()]);
  useLayoutEffect(() => {
    setCards((previous) => {
      const pending = new Map(live);
      const result = previous.map((card) => {
        const id = card.manifest.id;
        const current = pending.get(id);
        pending.delete(id);
        return current ?? card;
      });
      if (!pending.size && result.every((card, i) => card === previous[i]))
        return previous;
      return [...result, ...pending.values()];
    });
  }, [live]);
  const layout = JSON.stringify(cards.map((card) => card.manifest.id));
  useFlipList(track, layout);
  const last = cards.at(-1)?.manifest.id;
  useLayoutEffect(() => {
    const el = track.current;
    if (last && el && el.scrollWidth > el.clientWidth)
      el.scrollTo({ left: el.scrollWidth, behavior: "smooth" });
  }, [last]);
  const action = next ? t.connection.addPlugin : t.connection.managePlugins;
  return (
    <div
      className="app-sidebar-status connection-dock"
      role="group"
      aria-label={t.connection.title}
    >
      <div
        ref={track}
        className="connection-dock-track"
        onWheel={(event) => {
          const node = event.currentTarget;
          if (
            node.scrollWidth > node.clientWidth &&
            Math.abs(event.deltaY) > Math.abs(event.deltaX)
          )
            node.scrollLeft += event.deltaY;
        }}
      >
        {cards.map(({ manifest: { id, name }, icon }) => {
          const inside = live.has(id);
          return (
            <div
              key={id}
              className="connection-dock-slot"
              data-sd-slot="plugin"
              data-sd-id={id}
            >
              <button
                type="button"
                className="connection-dock-card"
                data-connected={inside}
                title={name}
                aria-label={name + " · " + t.nav.connected}
                aria-hidden={!inside}
                disabled={!inside}
                onClick={() => onOpen(id)}
                onAnimationEnd={(event) => {
                  if (
                    event.target === event.currentTarget &&
                    event.animationName === "dock-eject" &&
                    !inside
                  )
                    setCards((current) =>
                      current.filter((item) => item.manifest.id !== id),
                    );
                }}
              >
                <span className="connection-dock-face">
                  {icon ? (
                    <img src={icon} alt="" draggable={false} />
                  ) : (
                    <PluginIcon className="button-icon" />
                  )}
                </span>
              </button>
            </div>
          );
        })}
        <div
          className="connection-dock-slot"
          data-sd-slot="dock-add"
          data-sd-id="add"
        >
          <button
            type="button"
            className="connection-dock-add"
            title={action}
            aria-label={action}
            onClick={() => onOpen(next?.manifest.id)}
          >
            <PlusIcon className="button-icon" />
            {!cards.length && <span>{action}</span>}
          </button>
        </div>
      </div>
    </div>
  );
}
