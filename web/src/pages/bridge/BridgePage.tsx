import { Button, MotionSwitch } from "@pudding/ui";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api } from "../../ipc/api";
import { pluginConnected, connectionPlugins } from "../../ipc/providers";
import { pluginError } from "../../ipc/plugin-display";
import type { Bootstrap, PluginInfo } from "../../ipc/types";
import { useMessage } from "@pudding/ui/overlay/Message";
import {
  BridgeIcon,
  ChevronIcon,
  HistoryIcon,
  PluginIcon,
} from "@pudding/ui/icons";
import { BridgeRecovery } from "../../components/bridge/BridgeRecovery";
import { BridgeApiExplorer } from "../../components/bridge/BridgeApiExplorer";
import { SoftwareSupportDialog } from "../extensions/SoftwareSupportDialog";
import { useT } from "../../i18n";
import "./BridgePage.css";

const recoveryControls = [
  "recoveryList",
  "recoveryStatus",
  "recoveryPreview",
  "recoveryRestore",
];
const catalogControls = ["catalog", "describe"];
type Feature = "recovery" | "catalog";

function hasFeature(plugin: PluginInfo, feature: Feature) {
  return (feature === "recovery" ? recoveryControls : catalogControls).every(
    (action) => plugin.controls?.includes(action),
  );
}

export function BridgePage({
  bootstrap,
  reload,
  target,
}: {
  bootstrap: Bootstrap;
  reload(): Promise<void>;
  target?: { id: string } | undefined;
}) {
  const t = useT();
  const [detail, setDetail] = useState<{ id: string; feature: Feature }>();
  const [focus, setFocus] = useState(target);
  const candidates = connectionPlugins(bootstrap, true);
  const current = candidates.find((p) => p.manifest.id === detail?.id);
  const canShow = !!(
    current &&
    detail &&
    hasFeature(current, detail.feature) &&
    (detail.feature === "recovery" ||
      pluginConnected(bootstrap.bridge, current, candidates.length))
  );
  // 点击插槽时定位到对应软件。从功能子页返回时，定位到刚才操作的软件。
  useLayoutEffect(() => {
    setDetail(undefined);
    setFocus(target);
  }, [target]);
  useLayoutEffect(() => {
    if (!canShow) setDetail(undefined);
  }, [canShow]);

  if (current && detail && canShow) {
    return (
      <MotionSwitch viewKey={detail.id + ":" + detail.feature} kind="panel">
        {detail.feature === "recovery" ? (
          <BridgeRecovery
            providerId={detail.id}
            onBack={() => setDetail(undefined)}
          />
        ) : (
          <BridgeApiExplorer
            providerId={detail.id}
            providerName={current.manifest.name}
            onBack={() => setDetail(undefined)}
          />
        )}
      </MotionSwitch>
    );
  }

  return (
    <MotionSwitch viewKey="connections" kind="panel">
      <div
        className="page-sheet bridge-page"
        role="group"
        aria-label={t.connection.title}
      >
        {candidates.map((plugin) => {
          const id = plugin.manifest.id;
          const status = bootstrap.bridge.connections?.[id];
          return (
            <SoftwareConnection
              key={id}
              plugin={plugin}
              connected={pluginConnected(
                bootstrap.bridge,
                plugin,
                candidates.length,
              )}
              version={status?.version}
              reason={
                status?.reason ??
                (candidates.length === 1 ? bootstrap.bridge.error : undefined)
              }
              target={focus?.id === id ? focus : undefined}
              onFeature={(feature) => {
                setFocus({ id });
                setDetail({ id, feature });
              }}
              reload={reload}
            />
          );
        })}
        {!candidates.length && <p className="muted">{t.connection.none}</p>}
      </div>
    </MotionSwitch>
  );
}

function SoftwareConnection({
  plugin,
  connected,
  version,
  reason,
  target,
  onFeature,
  reload,
}: {
  plugin: PluginInfo;
  connected: boolean;
  version: string | undefined;
  reason: string | undefined;
  target: { id: string } | undefined;
  onFeature(feature: Feature): void;
  reload(): Promise<void>;
}) {
  const t = useT();
  const message = useMessage();
  const section = useRef<HTMLElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const [action, setAction] = useState<"connect" | "disconnect">();
  const [settingsOpen, setSettingsOpen] = useState(false);
  const {
    manifest: { id, name },
    controls = [],
  } = plugin;
  const canConnect = controls.includes("connect");
  const enabled = plugin.configuredEnabled ?? plugin.status === "enabled";
  const disconnect = connected && controls.includes("disconnect");
  const canConfigure = plugin.configurableConnection ?? plugin.softwareSupport;
  const external = canConfigure && !(plugin.managedConnection ?? canConnect);
  const canRecover = hasFeature(plugin, "recovery");
  const canBrowse = hasFeature(plugin, "catalog");
  const canAct =
    enabled && (canConnect || disconnect || (external && !connected));
  const busy = !!action;
  const buttonLabel =
    action === "connect"
      ? t.bridge.connectingShort
      : action === "disconnect"
        ? t.connection.disconnecting
        : disconnect
          ? t.connection.disconnect
          : connected
            ? t.bridge.reconnect
            : t.connection.connect;
  useEffect(() => {
    const node = section.current;
    if (!target || !node) return;
    const frame = requestAnimationFrame(() => {
      node.scrollIntoView({ block: "nearest", behavior: "smooth" });
      card.current?.animate(
        [
          {
            backgroundColor:
              "color-mix(in srgb, var(--accent) 17%, var(--surface))",
          },
          { backgroundColor: "var(--surface)" },
        ],
        { duration: 1300, easing: "ease-out" },
      );
    });
    return () => cancelAnimationFrame(frame);
  }, [target]);

  const act = async () => {
    if (busy) return;
    setAction(disconnect ? "disconnect" : "connect");
    message.dismiss();
    try {
      if (disconnect) {
        const result = await api.pluginControl<{ connected?: boolean }>(
          id,
          "disconnect",
        );
        if (result?.connected === true)
          throw new Error(t.connection.disconnectFailed);
      } else {
        const result = await api.connectSoftware(id);
        if (result?.connected === false) message.error(t.connection.failed);
      }
      await reload();
    } catch (reason) {
      if (section.current)
        message.error(
          pluginError(
            reason,
            disconnect ? t.connection.disconnectFailed : t.connection.failed,
          ),
        );
    } finally {
      setAction(undefined);
    }
  };
  return (
    <section
      ref={section}
      className="bridge-overview"
      data-provider={id}
      aria-label={name}
    >
      <header data-motion="panel">
        <h2>
          {plugin.icon ? (
            <img src={plugin.icon} alt="" />
          ) : (
            <PluginIcon className="button-icon" />
          )}
          {name}
        </h2>
      </header>
      <div ref={card} className="bridge-connection-card" data-motion="panel">
        <div className="bridge-connection-row">
          <div className="bridge-connection-state" data-connected={connected}>
            <span>
              {!enabled
                ? t.extensions.disabled
                : connected
                  ? t.nav.connected
                  : reason
                    ? pluginError(reason, t.nav.disconnected)
                    : t.nav.disconnected}
            </span>
          </div>
          {(canConfigure || canAct) && (
            <div className="bridge-connection-actions">
              {canConfigure && (
                <Button onClick={() => setSettingsOpen(true)}>
                  {t.connection.settings}
                </Button>
              )}
              {canAct && (
                <Button
                  variant="primary"
                  disabled={busy}
                  onClick={() => void act()}
                >
                  {buttonLabel}
                </Button>
              )}
            </div>
          )}
        </div>
        {connected && version && (
          <div className="bridge-endpoint">
            <span>{t.details.version}</span>
            <code>{version}</code>
          </div>
        )}
      </div>
      {(canRecover || canBrowse) && (
        <div className="bridge-feature-grid" data-motion="panel">
          {canRecover && (
            <button
              type="button"
              className="bridge-feature"
              disabled={busy}
              onClick={() => onFeature("recovery")}
            >
              <HistoryIcon />
              <span>
                <strong>{t.bridge.recoveryHeading}</strong>
              </span>
              <ChevronIcon />
            </button>
          )}
          {canBrowse && (
            <button
              type="button"
              className="bridge-feature"
              disabled={!connected || busy}
              onClick={() => onFeature("catalog")}
            >
              <BridgeIcon />
              <span>
                <strong>{t.bridge.methodCatalog}</strong>
                {!connected && <small>{t.bridge.connectToView}</small>}
              </span>
              <ChevronIcon />
            </button>
          )}
        </div>
      )}
      {canConfigure && (
        <SoftwareSupportDialog
          plugin={plugin}
          settingsOnly
          open={settingsOpen}
          onClose={() => setSettingsOpen(false)}
          onRefresh={reload}
        />
      )}
    </section>
  );
}
