import { Button, MotionSwitch } from "@pudding/ui";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api } from "../../ipc/api";
import { pluginConnected, connectionPlugins } from "../../ipc/providers";
import { pluginError } from "../../ipc/plugin-display";
import type { Bootstrap, PluginInfo } from "../../ipc/types";
import { useMessage } from "@pudding/ui/overlay/Message";
import { BridgeIcon, PluginIcon, HistoryIcon } from "@pudding/ui/icons";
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
  const candidates = connectionPlugins(bootstrap, true);
  const current = candidates.find((p) => p.manifest.id === detail?.id);
  const canShow = !!(
    current &&
    detail &&
    hasFeature(current, detail.feature) &&
    (detail.feature === "recovery" ||
      pluginConnected(bootstrap.bridge, current, candidates.length))
  );
  // 再点同一张图标也能从功能子页返回列表，状态轮询不抢走用户的滚动位置。
  useLayoutEffect(() => setDetail(undefined), [target]);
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
      <div className="page-sheet bridge-page">
        <h2>{t.connection.title}</h2>
        {candidates.length ? (
          <ul className="bridge-connections" aria-label={t.connection.title}>
            {candidates.map((plugin) => {
              const id = plugin.manifest.id;
              return (
                <ConnectionRow
                  key={id}
                  plugin={plugin}
                  connected={pluginConnected(
                    bootstrap.bridge,
                    plugin,
                    candidates.length,
                  )}
                  version={bootstrap.bridge.connections?.[id]?.version}
                  reason={
                    bootstrap.bridge.connections?.[id]?.reason ??
                    (candidates.length === 1
                      ? bootstrap.bridge.error
                      : undefined)
                  }
                  target={target?.id === id ? target : undefined}
                  onFeature={(feature) => setDetail({ id, feature })}
                  reload={reload}
                />
              );
            })}
          </ul>
        ) : (
          <p className="muted">{t.connection.none}</p>
        )}
      </div>
    </MotionSwitch>
  );
}

function ConnectionRow({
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
  const row = useRef<HTMLLIElement>(null);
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
          : connected || external
            ? t.bridge.reconnect
            : t.connection.connect;
  useEffect(() => {
    const node = row.current;
    if (!target || !node) return;
    const frame = requestAnimationFrame(() => {
      node.scrollIntoView({ block: "nearest", behavior: "smooth" });
      node.animate(
        [
          {
            backgroundColor:
              "color-mix(in srgb, var(--accent) 17%, var(--surface))",
          },
          { backgroundColor: "transparent" },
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
      if (row.current)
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
    <li
      ref={row}
      className="bridge-connection-row"
      data-provider={id}
      aria-label={name}
    >
      <div className="bridge-connection-identity">
        {plugin.icon ? (
          <img src={plugin.icon} alt="" />
        ) : (
          <PluginIcon className="button-icon" />
        )}
        <div>
          <strong>{name}</strong>
          <div className="bridge-connection-state" data-connected={connected}>
            <span>
              {!enabled
                ? "插件已停用"
                : connected
                  ? t.nav.connected
                  : reason
                    ? pluginError(reason, t.nav.disconnected)
                    : t.nav.disconnected}
            </span>
            {connected && version && (
              <span>
                {t.details.version} {version}
              </span>
            )}
          </div>
        </div>
      </div>
      {(canRecover || canBrowse || canAct || canConfigure) && (
        <div className="bridge-connection-actions">
          {canRecover && (
            <button
              type="button"
              className="bridge-feature"
              disabled={busy}
              onClick={() => onFeature("recovery")}
            >
              <HistoryIcon className="button-icon" />
              {t.bridge.recoveryHeading}
            </button>
          )}
          {canBrowse && (
            <button
              type="button"
              className="bridge-feature"
              disabled={!connected || busy}
              title={connected ? undefined : t.bridge.connectToView}
              onClick={() => onFeature("catalog")}
            >
              <BridgeIcon className="button-icon" />
              {t.bridge.methodCatalog}
            </button>
          )}
          {canConfigure && (
            <Button onClick={() => setSettingsOpen(true)}>
              {t.connection.settings}
            </Button>
          )}
          {canAct && (
            <Button
              variant={disconnect ? "secondary" : "primary"}
              disabled={busy}
              onClick={() => void act()}
            >
              {buttonLabel}
            </Button>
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
    </li>
  );
}
