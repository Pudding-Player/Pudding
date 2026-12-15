import { useMessage } from "@pudding/ui/overlay/Message";
import { useEffect, useRef, useState } from "react";
import { Button, Dialog, IconButton, MotionSwitch } from "@pudding/ui";
import { ConfirmDialog } from "@pudding/ui/overlay/ConfirmDialog";
import { Switch } from "@pudding/ui/controls/Switch";
import { api } from "../../ipc/api";
import { PluginActions } from "./PluginActions";
import type {
  PluginInfo,
  SoftwarePreferences,
  SoftwareSource,
  SoftwareSupportStatus,
} from "../../ipc/types";
import { pluginError, pluginCopy } from "../../ipc/plugin-display";
import { PluginIcon, TrashIcon } from "@pudding/ui/icons";
import "./SoftwareSupportDialog.css";

function megabytes(bytes: number) {
  return `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 }).format(bytes / 1_000_000)} MB`;
}

export function SoftwareSupportDialog({
  plugin,
  open = true,
  settingsOnly = false,
  onClose,
  onRefresh,
  onRemove,
}: {
  plugin: PluginInfo;
  open?: boolean;
  settingsOnly?: boolean;
  onClose(): void;
  onRefresh(): Promise<void>;
  onRemove?(): void;
}) {
  const product = plugin.manifest;
  const app = product.id;
  const enabled = plugin.configuredEnabled ?? plugin.status === "enabled";
  const [status, setStatus] = useState<SoftwareSupportStatus>();
  const [view, setView] = useState<
    "detail" | "settings" | "history" | "confirm" | "update"
  >(settingsOnly ? "settings" : "detail");
  const [fromHistory, setFromHistory] = useState(false);
  const [selected, setSelected] = useState<SoftwareSource>();
  const [removeTarget, setRemoveTarget] = useState<SoftwareSource>();
  const [preferences, setPreferences] = useState<SoftwarePreferences>();
  const returnToHistoryLink = useRef(false);
  const historyLink = useRef<HTMLButtonElement>(null);
  const [busy, setBusy] = useState(false);
  const [loadError, setLoadError] = useState("");
  const message = useMessage();
  const current =
    status?.packages.find((item) => item.current) ??
    status?.packages.find((item) => item.repository);
  const showHistory = (status?.packages.length ?? 0) > (current ? 1 : 0);
  const hasSource = status?.packages.some((item) => item.installed);
  const sourceEnabled = status?.sourceEnabled !== false;
  const downloading =
    status?.packages.some((item) => item.download?.state === "downloading") ??
    false;
  const icon = plugin.icon ? (
    <img className="software-icon" alt="" src={plugin.icon} />
  ) : (
    <PluginIcon className="software-icon" />
  );

  useEffect(() => {
    if (view !== "detail" || !returnToHistoryLink.current) return;
    const frame = requestAnimationFrame(() => {
      historyLink.current?.focus();
      returnToHistoryLink.current = false;
    });
    return () => cancelAnimationFrame(frame);
  }, [view]);

  useEffect(() => {
    if (!open) return;
    setView(settingsOnly ? "settings" : "detail");
    setPreferences(undefined);
    setRemoveTarget(undefined);
    setStatus(undefined);
    setLoadError("");
    let active = true;
    api
      .softwareSupport(app)
      .then((value) => {
        if (!active) return;
        setLoadError("");
        setStatus(value);
        if (settingsOnly) setPreferences(value.preferences);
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
        if (active) setLoadError(pluginError(reason));
      });
    return () => {
      active = false;
    };
  }, [app, open, settingsOnly]);

  useEffect(() => {
    if (!open || !downloading) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const tick = async () => {
      try {
        const value = await api.softwareSupport(app);
        if (active) {
          setLoadError("");
          setStatus(value);
        }
      } catch (reason) {
        if (active) setLoadError(pluginError(reason));
      } finally {
        if (active) timer = setTimeout(tick, 950);
      }
    };
    timer = setTimeout(tick, 950);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [app, downloading, open]);

  async function act(
    action: () => Promise<unknown>,
    next?: typeof view,
    fallback?: string,
  ) {
    if (busy) return;
    setBusy(true);
    message.dismiss();
    try {
      await action();
      if (settingsOnly && next === "detail") {
        onClose();
        return;
      }
      if (next) setView(next);
      try {
        setStatus(await api.softwareSupport(app));
        setLoadError("");
      } catch (reason) {
        setLoadError(pluginError(reason));
      }
    } catch (reason) {
      message.error(pluginError(reason, fallback));
    } finally {
      setBusy(false);
    }
  }

  function sourceAction(item: SoftwareSource, history = false) {
    if (item.installed)
      return (
        <span className="software-source-local">
          {history && <span className="muted">已下载</span>}
          <IconButton
            type="button"
            className="software-source-delete"
            aria-label={`删除 ${item.version} 源码`}
            title="删除本地源码"
            disabled={busy}
            onClick={() => setRemoveTarget(item)}
          >
            <TrashIcon className="button-icon" />
          </IconButton>
        </span>
      );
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
          message.dismiss();
          setView("confirm");
        }}
      >
        {item.download?.state === "failed" ||
        item.download?.state === "cancelled"
          ? "重试下载"
          : history
            ? "下载"
            : item.updateAvailable
              ? "更新源码"
              : "下载源码"}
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
    message.dismiss();
    if (settingsOnly) return onClose();
    if (view === "history") returnToHistoryLink.current = true;
    setView(view === "confirm" && fromHistory ? "history" : "detail");
  };
  const connection = status?.connected ? "已连接" : "未连接";
  const connect = () =>
    act(
      async () => {
        await api.connectSoftware(app);
        await onRefresh();
      },
      "detail",
      "连接失败，请确认软件已打开后重试。",
    );
  const openSettings = () => {
    setPreferences(status?.preferences);
    message.dismiss();
    setView("settings");
  };
  const content = {
    detail: (
      <>
        {status?.managedConnection === false ? (
          <section className="software-row" aria-labelledby={`${app}-bridge`}>
            <div>
              <h3 id={`${app}-bridge`}>插件连接</h3>
              <p className="muted">
                {!enabled
                  ? "插件已停用"
                  : status.pluginLoaded
                    ? connection
                    : "请先打开软件，再重新连接。"}
              </p>
            </div>
            {enabled && (
              <Button
                disabled={busy}
                onClick={() =>
                  void act(async () => {
                    await api.reloadExtensions();
                    await onRefresh();
                  })
                }
              >
                重新连接
              </Button>
            )}
          </section>
        ) : (
          <section
            className="software-row"
            aria-labelledby={`${app}-connection`}
          >
            <div>
              <div className="software-title">
                <h3 id={`${app}-connection`}>软件连接</h3>
                {status?.hostVersion && (
                  <span className="tag">{status.hostVersion}</span>
                )}
              </div>
              <p className="muted">
                {status
                  ? connection
                  : loadError
                    ? "连接状态读取失败"
                    : "正在检查连接…"}
              </p>
            </div>
            <div className="software-actions">
              <Button
                disabled={busy || !enabled}
                onClick={() => void connect()}
              >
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
        )}
        {(current || showHistory) && (
          <section
            className="software-materials"
            aria-labelledby={`${app}-materials`}
          >
            <div className="software-row">
              <div className="software-source-copy">
                <div className="software-title">
                  <h3 id={`${app}-materials`}>软件源码</h3>
                  {current && <span className="tag">{current.version}</span>}
                  {showHistory && (
                    <button
                      ref={historyLink}
                      className="software-history-link"
                      type="button"
                      aria-haspopup="dialog"
                      onClick={() => {
                        message.dismiss();
                        setView("history");
                      }}
                    >
                      其他版本
                    </button>
                  )}
                </div>
                <p className="muted">
                  {!sourceEnabled
                    ? hasSource
                      ? "已关闭源码查阅，文件保留在本机。"
                      : "已关闭源码查阅。"
                    : !enabled
                      ? "启用插件后，AI 可查阅已下载的源码。"
                      : current?.installed || current?.updateAvailable
                        ? "源码已下载，可用于核对接口和排查报错。"
                        : "下载后，AI 可查阅源码，了解功能用法、核对接口或排查报错。"}
                </p>
              </div>
              <div className="software-actions">
                {(hasSource || !sourceEnabled) && (
                  <div className="software-source-access">
                    <span>允许 AI 查阅</span>
                    <Switch
                      label="允许 AI 查阅源码"
                      checked={sourceEnabled}
                      disabled={busy}
                      onChange={(checked) =>
                        void act(() => api.setSourceEnabled(app, checked))
                      }
                    />
                  </div>
                )}
                {current && sourceAction(current)}
              </div>
            </div>
            {current && progress(current)}
            {current?.download?.state === "failed" && (
              <p role="status" className="muted">
                {pluginError(
                  current.download.message,
                  "下载失败，请稍后重试。",
                )}
              </p>
            )}
          </section>
        )}
      </>
    ),
    settings: (
      <>
        {settingsOnly && !preferences && (
          <p className="muted" role="status">
            {loadError || "正在读取连接设置…"}
          </p>
        )}
        {preferences &&
          (
            [
              {
                title: "启动 Pudding 时",
                fields: [
                  {
                    id: "autoConnect",
                    label: "自动连接",
                    note: "打开 Pudding 时尝试连接此软件。",
                  },
                ],
              },
              {
                title: "连接时",
                fields: [
                  {
                    id: "launch",
                    label: "软件未运行时启动",
                    note: "手动连接和自动连接都使用此设置。",
                  },
                  {
                    id: "launchSilently",
                    label: "后台启动",
                    note: "由 Pudding 启动时不显示软件窗口。",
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
          )
            .filter(
              (group) =>
                group.fields[0].id !== "launch" ||
                status?.supportsLaunch !== false,
            )
            .map((group) => (
              <section key={group.title} className="software-preferences">
                <h3>{group.title}</h3>
                {group.fields
                  .filter(
                    ({ id }) =>
                      id !== "launchSilently" ||
                      typeof preferences.launchSilently === "boolean",
                  )
                  .map(({ id, label, note }) => (
                    <div className="software-row" key={id}>
                      <div>
                        <strong>{label}</strong>
                        <p className="muted">{note}</p>
                      </div>
                      <Switch
                        label={label}
                        checked={preferences[id] === true}
                        disabled={
                          busy ||
                          (id === "launchSilently" && !preferences.launch)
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
          <p>插件更新已下载，重新启动 Pudding 后生效。</p>
        ) : (
          status?.connectionUpdate && (
            <div className="software-row software-update">
              <strong>插件有可用更新</strong>
              <Button
                disabled={busy}
                onClick={() => {
                  message.dismiss();
                  setView("update");
                }}
              >
                查看更新
              </Button>
            </div>
          )
        )}
      </>
    ),
    update: (
      <>
        <p>更新将在重新启动 Pudding 后生效。</p>
        {status?.connectionUpdate && (
          <dl className="software-download-summary">
            <dt>版本</dt>
            <dd>{status.connectionUpdate.version}</dd>
            <dt>下载大小</dt>
            <dd>{megabytes(status.connectionUpdate.bytes)}</dd>
          </dl>
        )}
      </>
    ),
    history: (
      <>
        <table className="software-releases" aria-label="源码版本">
          <thead>
            <tr>
              <th scope="col">版本</th>
              <th scope="col">发布日期</th>
              <th scope="col">下载大小</th>
              <th scope="col">操作</th>
            </tr>
          </thead>
          <tbody>
            {status?.packages.map((item, index) => (
              <tr key={`${item.id}-${index}`}>
                <th scope="row">
                  {item.version}
                  {item.current && (
                    <span className="muted software-latest">当前版本</span>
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
      </>
    ),
    confirm: (
      <>
        {selected && (
          <div className="software-row software-source-summary">
            <div className="software-source-copy">
              <div className="software-title">
                <h3>{product.name}</h3>
                <span className="tag">{selected.version}</span>
              </div>
              {selected.repository && (
                <p className="muted" title={selected.hosts?.join(" / ")}>
                  {selected.repository}
                </p>
              )}
            </div>
            {selected.revision && (
              <span className="tag">提交 {selected.revision.slice(0, 8)}</span>
            )}
          </div>
        )}
        <p>
          源码保存在本机。AI 按需读取的片段会发给当前模型，可能增加使用费用。
        </p>
      </>
    ),
  };
  const footer = {
    detail: null,
    settings: (
      <>
        <Button type="button" onClick={back}>
          {settingsOnly ? "取消" : "返回"}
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
    ),
    update: (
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
    ),
    history: <Button onClick={back}>返回软件详情</Button>,
    confirm: (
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
          下载 {selected && megabytes(selected.bytes)}
        </Button>
      </>
    ),
  };
  const title = {
    detail: product.name,
    settings: product.name + " 连接设置",
    update: product.name + " 连接更新",
    history: product.name + " 源码版本",
    confirm: "下载软件源码",
  };
  const close = () => {
    if (busy) return;
    if (view === "detail") onClose();
    else if (view === "update") setView("settings");
    else back();
  };
  return (
    <>
      <Dialog
        open={open}
        compact
        className="extensions-dialog software-dialog"
        title={title[view]}
        titleIcon={
          <>
            {icon}
            {view === "detail" && !busy && onRemove && (
              <PluginActions plugin={plugin} onRemove={onRemove} />
            )}
          </>
        }
        description={
          view === "detail" && product.description
            ? pluginCopy(product.description)
            : undefined
        }
        dismissible={!busy}
        onClose={close}
        footer={footer[view]}
      >
        <MotionSwitch viewKey={view} kind="panel" className="software-view">
          {content[view]}
        </MotionSwitch>
      </Dialog>
      <ConfirmDialog
        open={open && !!removeTarget}
        title="删除本地源码"
        confirmLabel="删除源码"
        busy={busy}
        busyLabel="正在删除…"
        onClose={() => setRemoveTarget(undefined)}
        onConfirm={() => {
          if (!removeTarget) return;
          const id = removeTarget.id;
          void act(async () => {
            await api.removeSoftwareSource(app, id);
            setRemoveTarget(undefined);
          });
        }}
      >
        <p>
          删除 {product.name} 的 {removeTarget?.version}{" "}
          源码？软件、插件和设置都会保留，需要时可重新下载。
        </p>
      </ConfirmDialog>
    </>
  );
}
