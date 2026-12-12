import { Button, MotionSwitch } from "@pudding/ui";
import { useEffect, useRef, useState } from "react";
import { api } from "../../ipc/api";
import { readError } from "../../session";
import type {
  Bootstrap,
  PluginConnectionStatus,
  PluginInfo,
} from "../../ipc/types";
import { useErrorMessage, useMessage } from "@pudding/ui/overlay/Message";
import { Select } from "@pudding/ui/controls/Select";
import { SettingRow } from "@pudding/ui/controls/SettingRow";
import { BridgeIcon, ChevronIcon, HistoryIcon } from "@pudding/ui/icons";
import { BridgeRecovery } from "../../components/bridge/BridgeRecovery";
import { BridgeApiExplorer } from "../../components/bridge/BridgeApiExplorer";
import "./BridgePage.css";
import { useT } from "../../i18n";

/** 声明了 status 操作的插件才能在这里管理连接。 */
function reportsStatus(plugin: PluginInfo) {
  return plugin.controls?.includes("status") === true;
}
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
const manifestName = (plugin: PluginInfo) => plugin.manifest.name;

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
  const [statuses, setStatuses] = useState<
    Record<string, PluginConnectionStatus>
  >({});
  const [busyId, setBusyId] = useState<string | null>(null);
  const [disconnecting, setDisconnecting] = useState(false);
  const [page, setPage] = useState<"root" | "recovery" | "catalog">("root");
  // 每次请求取一个序号；切换插件后，较早请求的结果直接丢弃。
  const sequence = useRef(0);
  const candidates = bootstrap.plugins.filter(reportsStatus);
  const selected =
    candidates.find((plugin) => plugin.manifest.id === selectedId) ??
    candidates[0];
  const selectedKey = selected?.manifest.id;
  const controls = selected?.controls ?? [];
  const canConnect = controls.includes("connect");
  const canDisconnect = controls.includes("disconnect");
  const canRecover = declares(controls, recoveryControls);
  const canBrowse = declares(controls, catalogControls);
  const status = selectedKey ? statuses[selectedKey] : undefined;
  const busy = Boolean(selectedKey) && busyId === selectedKey;
  const connected = status?.connected === true;
  useErrorMessage(!busy && status && !connected ? status.reason : undefined);
  useEffect(() => {
    void reload();
  }, [reload]);

  // 序号对得上才写入：切换插件或发起新操作后，较早请求的结果直接丢弃。
  const readStatus = async (id: string, ticket: number) => {
    try {
      const next = await api.pluginControl<PluginConnectionStatus>(
        id,
        "status",
        {},
      );
      if (ticket === sequence.current)
        setStatuses((previous) => ({ ...previous, [id]: next }));
    } catch (reason) {
      if (ticket === sequence.current)
        setStatuses((previous) => ({
          ...previous,
          [id]: { connected: false, reason: readError(reason) },
        }));
    }
  };

  const act = async (action: "connect" | "disconnect") => {
    if (!selectedKey) return;
    const id = selectedKey;
    const ticket = ++sequence.current;
    setBusyId(id);
    setDisconnecting(action === "disconnect");
    message.dismiss();
    try {
      await api.pluginControl(id, action, {});
    } catch (reason) {
      if (ticket === sequence.current) message.error(readError(reason));
    } finally {
      if (ticket === sequence.current) {
        setBusyId(null);
        setDisconnecting(false);
        void readStatus(id, ++sequence.current);
      }
    }
  };

  useEffect(() => {
    if (!selectedKey) return;
    void readStatus(selectedKey, ++sequence.current);
    // 换到另一个插件时读取；操作完成后由操作自己刷新。
  }, [selectedKey]);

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
  if (selected && page === "catalog" && canBrowse) {
    return (
      <MotionSwitch viewKey={selected.manifest.id + ":catalog"} kind="panel">
        <BridgeApiExplorer
          providerId={selected.manifest.id}
          providerName={manifestName(selected)}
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
  const detail = connected
    ? status?.reason || t.connection.connectedDetail
    : status
      ? status.reason || t.connection.disconnectedDetail
      : t.common.loading;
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
              onChange={setSelectedId}
            />
          </SettingRow>
        </section>
      )}
      <section className="bridge-connection-card" data-motion="panel">
        <div className="bridge-connection-row">
          <div>
            <strong>{connected ? t.nav.connected : t.nav.disconnected}</strong>
            <span>{detail}</span>
          </div>
          {((connected && canDisconnect) || canConnect) && (
            <Button
              variant="primary"
              disabled={busy || !status}
              onClick={() => void act(buttonAction)}
            >
              {buttonLabel}
            </Button>
          )}
        </div>
        {status?.endpoint && (
          <div className="bridge-endpoint">
            <span>{t.bridge.addrLabel}</span>
            <code>{status.endpoint}</code>
          </div>
        )}
        {status?.version && (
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
              onClick={() => setPage("catalog")}
            >
              <BridgeIcon />
              <span>
                <strong>{t.bridge.methodCatalog}</strong>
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
