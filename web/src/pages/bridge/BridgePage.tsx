import { Button, MotionSwitch } from "@pudding/ui";
import { useEffect, useRef, useState } from "react";
import { api } from "../../ipc/api";
import { bridgeConnected, connectionPlugins } from "../../ipc/providers";
import { pluginError } from "../../ipc/plugin-display";
import type { Bootstrap } from "../../ipc/types";
import { useMessage } from "@pudding/ui/overlay/Message";
import { Select } from "@pudding/ui/controls/Select";
import { SettingRow } from "@pudding/ui/controls/SettingRow";
import { BridgeIcon, ChevronIcon, HistoryIcon } from "@pudding/ui/icons";
import { BridgeRecovery } from "../../components/bridge/BridgeRecovery";
import { BridgeApiExplorer } from "../../components/bridge/BridgeApiExplorer";
import "./BridgePage.css";
import { useT } from "../../i18n";

const recoveryControls = [
  "recoveryList",
  "recoveryStatus",
  "recoveryPreview",
  "recoveryRestore",
];
const catalogControls = ["catalog", "describe"];

function declares(controls: string[], required: string[]) {
  return required.every((action) => controls.includes(action));
}

export function BridgePage({
  bootstrap,
  reload,
}: {
  bootstrap: Bootstrap;
  reload(): Promise<void>;
}) {
  const t = useT();
  const message = useMessage();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [disconnecting, setDisconnecting] = useState(false);
  const [page, setPage] = useState<"root" | "recovery" | "catalog">("root");
  // 离开页面后不再显示先前操作的提示。
  const sequence = useRef(0);
  const candidates = connectionPlugins(bootstrap);
  const selected =
    candidates.find((plugin) => plugin.manifest.id === selectedId) ??
    candidates[0];
  const selectedKey = selected?.manifest.id;
  const controls = selected?.controls ?? [];
  const canConnect = controls.includes("connect");
  const canDisconnect = controls.includes("disconnect");
  const canRecover = declares(controls, recoveryControls);
  const canBrowse = declares(controls, catalogControls);
  // 仅使用应用已有的状态快照。进入页面、切换软件都不会发起连接。
  const status = selectedKey
    ? bootstrap.bridge.connections?.[selectedKey]
    : undefined;
  const busy = Boolean(selectedKey) && busyId === selectedKey;
  const connected =
    status?.connected ??
    (candidates.length === 1 && bridgeConnected(bootstrap.bridge));
  useEffect(
    () => () => {
      sequence.current++;
    },
    [],
  );

  const act = async (action: "connect" | "disconnect") => {
    if (!selectedKey || busyId) return;
    const ticket = ++sequence.current;
    setBusyId(selectedKey);
    setDisconnecting(action === "disconnect");
    message.dismiss();
    try {
      if (action === "connect") {
        await api.connectSoftware(selectedKey);
      } else {
        const result = await api.pluginControl<{ connected?: boolean }>(
          selectedKey,
          action,
        );
        if (result?.connected === true)
          throw new Error(t.connection.disconnectFailed);
      }
      if (ticket === sequence.current) await reload();
    } catch (reason) {
      if (ticket === sequence.current) {
        message.error(
          pluginError(
            reason,
            action === "connect"
              ? t.connection.failed
              : t.connection.disconnectFailed,
          ),
        );
      }
    } finally {
      if (ticket === sequence.current) {
        setBusyId(null);
        setDisconnecting(false);
      }
    }
  };

  // 子页只属于当前提供方；按提供方重建，换提供方时不沿用上一家的数据。
  if (selected && page === "recovery" && canRecover) {
    return (
      <MotionSwitch viewKey={selected.manifest.id + ":recovery"} kind="panel">
        <BridgeRecovery
          providerId={selected.manifest.id}
          onBack={() => setPage("root")}
        />
      </MotionSwitch>
    );
  }
  if (selected && page === "catalog" && canBrowse && connected) {
    return (
      <MotionSwitch viewKey={selected.manifest.id + ":catalog"} kind="panel">
        <BridgeApiExplorer
          providerId={selected.manifest.id}
          providerName={selected.manifest.name}
          onBack={() => setPage("root")}
        />
      </MotionSwitch>
    );
  }

  if (!selected) {
    return (
      <div className="page-sheet bridge-page">
        <header className="bridge-overview" data-motion="panel">
          <h2>{t.connection.title}</h2>
        </header>
        <section className="bridge-connection-card" data-motion="panel">
          <div className="bridge-connection-row">
            <div>
              <span>{t.connection.none}</span>
            </div>
          </div>
        </section>
      </div>
    );
  }
  const { manifest } = selected;
  const buttonLabel = busy
    ? disconnecting
      ? t.connection.disconnecting
      : t.bridge.connectingShort
    : connected && canDisconnect
      ? t.connection.disconnect
      : connected
        ? t.bridge.reconnect
        : t.connection.connect;
  const buttonAction = connected && canDisconnect ? "disconnect" : "connect";
  const overview = (
    <div className="page-sheet bridge-page">
      <header className="bridge-overview" data-motion="panel">
        <h2>
          {selected.icon && <img src={selected.icon} alt="" />}
          {candidates.length === 1 ? manifest.name : t.connection.title}
        </h2>
      </header>
      {candidates.length > 1 && (
        <section className="bridge-preferences" data-motion="panel">
          <SettingRow label={t.connection.pick}>
            <Select
              label={t.connection.pick}
              value={manifest.id}
              disabled={busy}
              options={candidates.map((plugin) => ({
                value: plugin.manifest.id,
                label: plugin.manifest.name,
              }))}
              onChange={(id) => {
                setSelectedId(id);
                setPage("root");
                message.dismiss();
              }}
            />
          </SettingRow>
        </section>
      )}
      <section className="bridge-connection-card" data-motion="panel">
        <div className="bridge-connection-row">
          <div>
            <strong>{connected ? t.nav.connected : t.nav.disconnected}</strong>
          </div>
          {((connected && canDisconnect) || canConnect) && (
            <Button
              variant="primary"
              disabled={busy}
              onClick={() => void act(buttonAction)}
            >
              {buttonLabel}
            </Button>
          )}
        </div>
        {connected && status?.version && (
          <div className="bridge-endpoint">
            <span>{t.details.version}</span>
            <code>{status.version}</code>
          </div>
        )}
      </section>
      {(canRecover || canBrowse) && (
        <div className="bridge-feature-grid" data-motion="panel">
          {canRecover && (
            <button
              type="button"
              className="bridge-feature"
              onClick={() => setPage("recovery")}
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
              onClick={() => setPage("catalog")}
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
    </div>
  );
  return (
    <MotionSwitch viewKey="connection" kind="panel">
      {overview}
    </MotionSwitch>
  );
}
