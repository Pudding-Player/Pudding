import { useEffect, useRef, useState } from "react";
import { Button, Dialog } from "@pudding/ui";
import { Switch } from "@pudding/ui/controls/Switch";
import { api } from "../../ipc/api";
import type {
  SoftwarePreferences,
  SoftwareSource,
  SoftwareSupportStatus,
} from "../../ipc/types";
import { readError } from "../../session";
import bgi from "../../brand/bgi.png";
import "./SoftwareSupportDialog.css";

export const software = {
  bgi: {
    name: "BetterGI",
    icon: bgi,
    description:
      "开源的《原神》视觉辅助工具，支持自动拾取、剧情对话、钓鱼和地图追踪。",
  },
} as const;
export type SoftwareId = keyof typeof software;

export function isSoftware(id: string): id is SoftwareId {
  return Object.hasOwn(software, id);
}

function megabytes(bytes: number) {
  return `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 }).format(bytes / 1_000_000)} MB`;
}

export function SoftwareSupportDialog({
  app,
  enabled,
  onClose,
  onRefresh,
}: {
  app: SoftwareId;
  enabled: boolean;
  onClose(): void;
  onRefresh(): Promise<void>;
}) {
  const product = software[app];
  const [status, setStatus] = useState<SoftwareSupportStatus>();
  const [view, setView] = useState<
    "detail" | "settings" | "history" | "confirm" | "update"
  >("detail");
  const [fromHistory, setFromHistory] = useState(false);
  const [selected, setSelected] = useState<SoftwareSource>();
  const [preferences, setPreferences] = useState<SoftwarePreferences>();
  const returnToHistoryLink = useRef(false);
  const historyLink = useRef<HTMLButtonElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const current = status?.packages.find((item) => item.current);
  const downloading =
    status?.packages.some((item) => item.download?.state === "downloading") ??
    false;
  const icon = <img className="software-icon" alt="" src={product.icon} />;

  useEffect(() => {
    if (view !== "detail" || !returnToHistoryLink.current) return;
    const frame = requestAnimationFrame(() => {
      historyLink.current?.focus();
      returnToHistoryLink.current = false;
    });
    return () => cancelAnimationFrame(frame);
  }, [view]);

  useEffect(() => {
    let active = true;
    api
      .softwareSupport(app)
      .then((value) => {
        if (!active) return;
        setStatus(value);
        if (value.configured) {
          return api.softwareSupport(app, true).then((refreshed) => {
            if (active)
              setStatus((previous) =>
                previous?.packages.some(
                  (source) => source.download?.state === "downloading",
                )
                  ? previous
                  : refreshed,
              );
          });
        }
      })
      .catch((reason) => {
        if (active) setError(readError(reason));
      });
    return () => {
      active = false;
    };
  }, [app]);

  useEffect(() => {
    if (!downloading) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const tick = async () => {
      try {
        const value = await api.softwareSupport(app);
        if (active) setStatus(value);
      } catch (reason) {
        if (active) setError(readError(reason));
      } finally {
        if (active) timer = setTimeout(tick, 950);
      }
    };
    timer = setTimeout(tick, 950);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [app, downloading]);

  async function act(action: () => Promise<unknown>, next?: typeof view) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await action();
      setStatus(await api.softwareSupport(app));
      if (next) setView(next);
    } catch (reason) {
      setError(readError(reason));
    } finally {
      setBusy(false);
    }
  }

  function sourceAction(item: SoftwareSource, history = false) {
    if (item.installed)
      return history ? <span className="muted">已下载</span> : null;
    if (item.download?.state === "downloading") {
      return (
        <Button
          disabled={busy}
          onClick={() => void act(() => api.cancelSoftwareSource(app, item.id))}
        >
          取消下载
        </Button>
      );
    }
    return (
      <Button
        variant={history ? "secondary" : "primary"}
        disabled={busy}
        onClick={() => {
          setSelected(item);
          setFromHistory(history);
          setError("");
          setView("confirm");
        }}
      >
        {item.download?.state === "failed" ||
        item.download?.state === "cancelled"
          ? "重试下载"
          : history
            ? "下载"
            : item.updateAvailable
              ? "更新当前版本"
              : "下载当前版本"}
      </Button>
    );
  }

  function progress(item: SoftwareSource) {
    if (item.download?.state !== "downloading") return null;
    return (
      <progress
        className="software-progress"
        aria-label={`正在下载 ${item.version}`}
        value={item.download.received}
        max={item.bytes}
      />
    );
  }

  const back = () => {
    setError("");
    if (view === "history") returnToHistoryLink.current = true;
    setView(view === "confirm" && fromHistory ? "history" : "detail");
  };
  const alert = error ? (
    <p className="software-alert" role="alert">
      {error}
    </p>
  ) : null;
  const connection = status?.connected ? "已连接" : "未连接";
  const connect = () =>
    act(async () => {
      await api.connectSoftware(app);
      await onRefresh();
    }, "detail");
  const openSettings = () => {
    setPreferences(status?.preferences);
    setError("");
    setView("settings");
  };
  const identification = current
    ? `当前版本 ${current.version}`
    : status?.hostVersion
      ? `当前版本 ${status.hostVersion} 暂无匹配的分析资料。`
      : "尚未识别本机软件版本。";

  return (
    <>
      <Dialog
        open={view === "detail"}
        compact
        className="extensions-dialog software-dialog"
        title={product.name}
        titleIcon={icon}
        description={product.description}
        onClose={onClose}
      >
        {alert}
        <section className="software-row" aria-labelledby={`${app}-connection`}>
          <div>
            <h3 id={`${app}-connection`}>软件连接</h3>
            <p className="muted">{status ? connection : "正在检查连接…"}</p>
          </div>
          <div className="software-actions">
            <Button disabled={busy || !enabled} onClick={() => void connect()}>
              {status?.connected ? "重新连接" : "连接"}
            </Button>
            <Button
              variant="primary"
              disabled={!status || busy}
              onClick={openSettings}
            >
              连接设置
            </Button>
          </div>
        </section>
        <section
          className="software-materials"
          aria-labelledby={`${app}-materials`}
        >
          <div className="software-title">
            <h3 id={`${app}-materials`}>分析资料</h3>
            {(current?.installed || current?.updateAvailable) && (
              <span className="tag">已下载</span>
            )}
          </div>
          <div className="software-row">
            <div className="software-version">
              <p>
                {status
                  ? status.configured
                    ? identification
                    : "分析资料分发尚未配置。"
                  : error
                    ? "暂时无法读取分析资料。"
                    : "正在读取分析资料…"}
              </p>
              {!!status?.packages.length && (
                <button
                  ref={historyLink}
                  className="software-history-link"
                  type="button"
                  aria-haspopup="dialog"
                  onClick={() => {
                    setError("");
                    setView("history");
                  }}
                >
                  历史版本
                </button>
              )}
            </div>
            {current && sourceAction(current)}
          </div>
          {current && progress(current)}
        </section>
      </Dialog>
      <Dialog
        open={view === "settings"}
        compact
        className="extensions-dialog software-dialog"
        title={`${product.name} 连接设置`}
        onClose={back}
        footer={
          <>
            <Button type="button" onClick={back}>
              返回
            </Button>
            <Button
              type="button"
              variant="primary"
              disabled={busy || !preferences}
              onClick={() =>
                preferences &&
                void act(
                  () => api.saveSoftwarePreferences(app, preferences),
                  "detail",
                )
              }
            >
              保存
            </Button>
          </>
        }
      >
        {alert}
        {preferences &&
          (
            [
              {
                title: "启动 Pudding 时",
                fields: [
                  {
                    id: "autoConnect",
                    label: "自动连接",
                    note: "连接已运行的 BetterGI。",
                  },
                  {
                    id: "launch",
                    label: "软件未运行时启动",
                    note: "等待软件就绪后连接。",
                  },
                ],
              },
              {
                title: "连接断开时",
                fields: [
                  {
                    id: "reconnect",
                    label: "自动重连",
                    note: "软件重新可用时恢复连接。",
                  },
                ],
              },
              {
                title: "退出 Pudding 时",
                fields: [
                  {
                    id: "closeLaunched",
                    label: "关闭由 Pudding 启动的软件",
                    note: "手动打开的软件继续运行。",
                  },
                ],
              },
            ] as const
          ).map((group) => (
            <section key={group.title} className="software-preferences">
              <h3>{group.title}</h3>
              {group.fields.map(({ id, label, note }) => (
                <div className="software-row" key={id}>
                  <div>
                    <strong>{label}</strong>
                    <p className="muted">{note}</p>
                  </div>
                  <Switch
                    label={label}
                    checked={preferences[id]}
                    disabled={
                      busy || (id === "launch" && !preferences.autoConnect)
                    }
                    onChange={(checked) =>
                      setPreferences({ ...preferences, [id]: checked })
                    }
                  />
                </div>
              ))}
            </section>
          ))}
        {status?.connectionPending ? (
          <p>连接组件已下载，重新启动 Pudding 后生效。</p>
        ) : (
          status?.connectionUpdate && (
            <div className="software-row software-update">
              <strong>连接组件有可用更新</strong>
              <Button
                disabled={busy}
                onClick={() => {
                  setError("");
                  setView("update");
                }}
              >
                查看更新
              </Button>
            </div>
          )
        )}
      </Dialog>
      <Dialog
        open={view === "update"}
        compact
        className="extensions-dialog software-dialog"
        title={`${product.name} 连接更新`}
        onClose={() => !busy && setView("settings")}
        footer={
          <>
            <Button disabled={busy} onClick={() => setView("settings")}>
              返回设置
            </Button>
            <Button
              variant="primary"
              disabled={busy || !status?.connectionUpdate}
              onClick={() =>
                void act(() => api.updateSoftwareConnection(app), "settings")
              }
            >
              {busy ? "正在下载…" : "下载更新"}
            </Button>
          </>
        }
      >
        {alert}
        <p>更新将在重新启动 Pudding 后生效。</p>
        {status?.connectionUpdate && (
          <dl className="software-download-summary">
            <dt>版本</dt>
            <dd>{status.connectionUpdate.version}</dd>
            <dt>下载大小</dt>
            <dd>{megabytes(status.connectionUpdate.bytes)}</dd>
          </dl>
        )}
      </Dialog>
      <Dialog
        open={view === "history"}
        compact
        className="extensions-dialog software-dialog"
        title={`${product.name} 历史版本`}
        onClose={back}
        footer={<Button onClick={back}>返回软件详情</Button>}
      >
        {alert}
        <table className="software-releases" aria-label="历史版本">
          <thead>
            <tr>
              <th scope="col">版本</th>
              <th scope="col">发布日期</th>
              <th scope="col">资料大小</th>
              <th scope="col">操作</th>
            </tr>
          </thead>
          <tbody>
            {status?.packages.map((item, index) => (
              <tr key={`${item.id}-${index}`}>
                <th scope="row">
                  {item.version}
                  {index === 0 && (
                    <span className="muted software-latest">最新版</span>
                  )}
                  {progress(item)}
                </th>
                <td>
                  <time dateTime={item.publishedAt}>{item.publishedAt}</time>
                </td>
                <td>{megabytes(item.bytes)}</td>
                <td>{sourceAction(item, true)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Dialog>
      <Dialog
        open={view === "confirm"}
        compact
        className="extensions-dialog software-dialog"
        title="下载分析资料"
        onClose={back}
        footer={
          <>
            <Button onClick={back}>返回</Button>
            <Button
              variant="primary"
              disabled={busy || !selected}
              onClick={() =>
                selected &&
                void act(
                  () => api.downloadSoftwareSource(app, selected.id),
                  fromHistory ? "history" : "detail",
                )
              }
            >
              下载
            </Button>
          </>
        }
      >
        {alert}
        <p>AI 可以结合源码和日志排查报错，读取源码可能增加模型费用。</p>
        {selected && (
          <dl className="software-download-summary">
            <dt>软件</dt>
            <dd>{product.name}</dd>
            <dt>版本</dt>
            <dd>{selected.version}</dd>
            <dt>下载大小</dt>
            <dd>{megabytes(selected.bytes)}</dd>
          </dl>
        )}
      </Dialog>
    </>
  );
}
