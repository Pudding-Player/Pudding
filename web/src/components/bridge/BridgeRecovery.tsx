import { Button, IconButton, SearchField } from "@pudding/ui";
import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../ipc/api";
import { readError } from "../../session";
import { Dialog } from "@pudding/ui/overlay/Dialog";
import { useMessage } from "@pudding/ui/overlay/Message";
import { SlidingTabs } from "@pudding/ui/controls/SlidingTabs";
import { Checkbox } from "@pudding/ui/controls/Checkbox";
import { ChevronIcon } from "@pudding/ui/icons";
import type { RecoveryRecord, RecoveryPreview } from "../../ipc/types";
import { useT, type Text } from "../../i18n";
import { useLocale, type LocaleId } from "../../appearance/locale";
import { formatTimestamp, useTimestampFormatter } from "../../timestamps";
import "./BridgeRecovery.css";

const fields = (record: RecoveryRecord) =>
  record.fields ?? record.paths.map((path) => ({ path, label: path }));
const isChange = (record: RecoveryRecord) => record.kind === "change";
const title = (record: RecoveryRecord, t: Text, locale: LocaleId) => {
  const r = t.bridgeRecovery;
  if (record.kind === "unavailable") return r.unreadableBackup;
  const items = fields(record);
  if (isChange(record) && items.length)
    return (
      items
        .slice(0, 2)
        .map((field) => field.label)
        .join(locale === "en" ? ", " : "、") +
      // 英语“+N more”用被省略的字段数，中文“等 N 项”用总数。
      (items.length > 2
        ? ` ${t.bridge.backupItemsCount(
            locale === "en" ? items.length - 2 : items.length,
          )}`
        : "")
    );
  return record.operation === "offline-restore"
    ? r.preRestoreFullBackup
    : r.fullConfigBackup;
};
function valueText(value: unknown, t: Text) {
  const r = t.bridgeRecovery;
  return value === null || value === undefined
    ? r.notSet
    : value === ""
      ? r.emptyString
      : typeof value === "boolean"
        ? value
          ? r.on
          : r.off
        : typeof value === "object"
          ? JSON.stringify(value, null, 2)
          : String(value);
}
export function BridgeRecovery({
  providerId,
  onBack,
}: {
  providerId: string;
  onBack(): void;
}) {
  const t = useT();
  const locale = useLocale();
  const formatTime = useTimestampFormatter();
  const when = (value: string | undefined) =>
    formatTime(value) || t.bridgeRecovery.whenUnknown;
  const [records, setRecords] = useState<RecoveryRecord[]>([]);
  const [runningTargets, setRunningTargets] = useState<string[]>([]);
  const [loading, setLoading] = useState(true);
  const message = useMessage();
  const previewMessage = useMessage();
  const resultMessage = useMessage();
  const [tab, setTab] = useState<"changes" | "backups">("changes");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<RecoveryRecord>();
  const [mode, setMode] = useState<"fields" | "full">("fields");
  const [paths, setPaths] = useState<string[]>([]);
  const [preview, setPreview] = useState<RecoveryPreview>();
  const [previewing, setPreviewing] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [generation, setGeneration] = useState(0);
  const sequence = useRef(0);
  const listSequence = useRef(0);
  const refresh = useCallback(async () => {
    const current = ++listSequence.current;
    setLoading(true);
    message.dismiss();
    try {
      const result = await api.bridgeRecovery(providerId);
      if (current !== listSequence.current) return;
      setRecords(result.records);
      setRunningTargets(result.runningTargets ?? []);
      return result.records;
    } catch (reason) {
      if (current === listSequence.current) message.error(readError(reason));
    } finally {
      if (current === listSequence.current) setLoading(false);
    }
  }, [message, providerId]);
  // 换提供方时丢掉上一家的记录、选中项和在途结果。
  useEffect(() => {
    setSelected(undefined);
    setPreview(undefined);
    setQuery("");
    sequence.current++;
    void refresh();
    const visible = () => {
      if (document.visibilityState === "visible") void refresh();
    };
    document.addEventListener("visibilitychange", visible);
    return () => {
      listSequence.current++;
      document.removeEventListener("visibilitychange", visible);
    };
  }, [refresh]);
  const targets = JSON.stringify([
    ...new Set(
      records
        .map((record) => record.statusKey)
        .filter((path): path is string => Boolean(path)),
    ),
  ]);
  useEffect(() => {
    if (targets === "[]") return;
    let disposed = false;
    let timer = 0;
    const poll = async () => {
      if (document.visibilityState === "visible") {
        try {
          const status = await api.bridgeRecoveryStatus(
            providerId,
            JSON.parse(targets),
          );
          if (!disposed)
            setRunningTargets((previous) =>
              JSON.stringify(previous) === JSON.stringify(status.runningTargets)
                ? previous
                : status.runningTargets,
            );
        } catch {
          /* The explicit refresh exposes errors; transient status reads preserve the last state. */
        }
      }
      if (!disposed) timer = window.setTimeout(poll, 3000);
    };
    timer = window.setTimeout(poll, 3000);
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [targets, providerId]);
  const selectedRunning = Boolean(
    selected?.statusKey && runningTargets.includes(selected.statusKey),
  );
  useEffect(() => {
    if (!selected) return;
    const current = ++sequence.current;
    setPreview(undefined);
    previewMessage.dismiss();
    if (mode === "fields" && !paths.length) {
      setPreviewing(false);
      return;
    }
    setPreviewing(true);
    const timer = window.setTimeout(() => {
      void api
        .previewBridgeRecovery(providerId, selected, mode, paths)
        .then((value) => {
          if (current === sequence.current) setPreview(value);
        })
        .catch((reason) => {
          if (current === sequence.current)
            previewMessage.error(readError(reason));
        })
        .finally(() => {
          if (current === sequence.current) setPreviewing(false);
        });
    }, 150);
    return () => {
      clearTimeout(timer);
      sequence.current++;
    };
  }, [
    selected,
    mode,
    paths,
    generation,
    selectedRunning,
    previewMessage,
    providerId,
  ]);
  const open = (record: RecoveryRecord) => {
    setSelected(record);
    setMode(isChange(record) && fields(record).length ? "fields" : "full");
    setPaths([]);
    setPreview(undefined);
    previewMessage.dismiss();
  };
  const close = () => {
    if (restoring) return;
    sequence.current++;
    previewMessage.dismiss();
    setSelected(undefined);
    setPreview(undefined);
  };
  const matches = Boolean(
    preview &&
    preview.mode === mode &&
    JSON.stringify([...preview.paths].sort()) ===
      JSON.stringify([...paths].sort()),
  );
  const restore = async () => {
    if (!preview || !matches || !preview.canApply || previewing || restoring)
      return;
    setRestoring(true);
    previewMessage.dismiss();
    try {
      const result = await api.restoreBridgeConfig(providerId, preview);
      if (!result.restored)
        throw new Error(t.bridgeRecovery.restoreUnconfirmed);
      setSelected(undefined);
      setPreview(undefined);
      const records = await refresh();
      const undo = records?.find(
        (record) =>
          record.changeId === result.recoveryChangeId &&
          record.canPreview !== false,
      );
      resultMessage.success(
        result.online
          ? t.bridgeRecovery.restoredOnline
          : t.bridgeRecovery.restoredOffline,
        undo
          ? {
              action: {
                label: t.bridgeRecovery.viewUndoRestore,
                onAction: () => open(undo),
              },
            }
          : undefined,
      );
    } catch (reason) {
      previewMessage.error(readError(reason));
      setPreview(undefined);
    } finally {
      setRestoring(false);
    }
  };
  const changes = records.filter(isChange);
  const backups = records.filter((record) => !isChange(record));
  const search = query.trim().toLowerCase();
  const visible = (tab === "changes" ? changes : backups).filter((record) => {
    if (!search) return true;
    const date = record.createdAt;
    // 完整日期与旧界面的本地日期格式也可搜索。
    const legacyDate = date
      ? new Date(date).toLocaleString(locale === "en" ? "en-US" : "zh-CN")
      : "";
    const terms = [
      title(record, t, locale),
      when(date),
      formatTimestamp(date, null),
      legacyDate,
    ];
    return terms.join(" ").toLowerCase().includes(search);
  });
  return (
    <div className="bridge-recovery">
      <div className="page-title">
        <div className="recovery-heading">
          <IconButton
            className="recovery-back"
            title={t.titlebar.back}
            aria-label={t.titlebar.back}
            onClick={onBack}
          >
            <ChevronIcon className="button-icon" />
          </IconButton>
          <h2>{t.bridge.recoveryHeading}</h2>
        </div>
        <Button
          variant="secondary"
          disabled={loading || restoring}
          onClick={() => void refresh()}
        >
          {loading
            ? t.bridgeRecovery.loadingShort
            : t.bridgeRecovery.refreshRecords}
        </Button>
      </div>
      <div className="list-toolbar">
        <SlidingTabs
          ariaLabel={t.bridgeRecovery.scopeTabs}
          value={tab}
          onChange={setTab}
          items={[
            {
              id: "changes",
              name: t.bridgeRecovery.tabChanges,
              extra: <span>{changes.length}</span>,
            },
            {
              id: "backups",
              name: t.bridgeRecovery.tabBackups,
              extra: <span>{backups.length}</span>,
            },
          ]}
        />
        <SearchField
          aria-label={t.bridgeRecovery.searchRecords}
          placeholder={t.bridgeRecovery.searchPlaceholder}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      </div>
      {visible.length ? (
        <div className="recovery-list">
          {visible.map((record) => (
            <article className="recovery-row" key={record.changeId}>
              <div>
                <strong>{title(record, t, locale)}</strong>
                <small>
                  {when(record.createdAt)} ·{" "}
                  {record.operation === "setting-restore"
                    ? t.bridgeRecovery.preRestoreSetting
                    : isChange(record)
                      ? t.bridgeRecovery.changesCount(fields(record).length)
                      : t.bridgeRecovery.fullSnapshot}
                </small>
                {record.configPath && (
                  <small
                    className="recovery-location"
                    title={record.configPath}
                  >
                    {record.configPath}
                  </small>
                )}
                {record.reason && <p>{record.reason}</p>}
              </div>
              <Button
                variant="secondary"
                disabled={record.canPreview === false || restoring}
                onClick={() => open(record)}
              >
                {t.bridgeRecovery.viewAndRestore}
              </Button>
            </article>
          ))}
        </div>
      ) : (
        !loading && (
          <p className="empty-note">
            {query
              ? t.bridgeRecovery.noMatch
              : tab === "changes"
                ? t.bridgeRecovery.emptyChanges
                : t.bridgeRecovery.emptyBackups}
          </p>
        )
      )}
      <Dialog
        open={Boolean(selected)}
        onClose={close}
        title={
          mode === "fields"
            ? t.bridgeRecovery.restoreSelectedTitle
            : t.bridgeRecovery.restoreFullTitle
        }
        subtitle={
          selected
            ? `${when(selected.createdAt)} · ${title(selected, t, locale)}`
            : ""
        }
        className="recovery-preview-dialog"
        footer={
          <>
            <span className="recovery-preview-status">
              {previewing
                ? t.bridgeRecovery.verifying
                : mode === "fields" && paths.length >= 20
                  ? t.bridgeRecovery.maxPerRestore
                  : ""}
            </span>
            <Button variant="subtle" disabled={restoring} onClick={close}>
              {t.common.cancel}
            </Button>
            <Button
              variant="primary"
              disabled={
                restoring ||
                previewing ||
                !matches ||
                !preview?.canApply ||
                !preview?.restoreArguments
              }
              onClick={() => void restore()}
            >
              {restoring
                ? t.bridge.restoring
                : mode === "full"
                  ? t.bridgeRecovery.restoreFullAction
                  : t.bridgeRecovery.restoreCount(paths.length)}
            </Button>
          </>
        }
      >
        {selected && isChange(selected) && fields(selected).length ? (
          <div className="recovery-mode">
            <Button
              variant="subtle"
              aria-pressed={mode === "fields"}
              disabled={restoring}
              onClick={() => setMode("fields")}
            >
              {t.bridgeRecovery.modeFields}
            </Button>
            <Button
              variant="subtle"
              aria-pressed={mode === "full"}
              disabled={restoring}
              onClick={() => setMode("full")}
            >
              {t.bridgeRecovery.modeFull}
            </Button>
          </div>
        ) : null}
        {selected?.configPath && (
          <p className="recovery-target">
            {t.bridgeRecovery.restoreTo(selected.configPath)}
          </p>
        )}
        {mode === "full" && (
          <p className="recovery-full-warning">
            {t.bridgeRecovery.fullWarning}
          </p>
        )}
        {preview?.reason && (
          <p className="recovery-blocker" role="status">
            {preview.reason}
          </p>
        )}
        {selected && (
          <div className="recovery-differences">
            {(mode === "fields"
              ? fields(selected)
              : (preview?.differences ?? [])
            ).map((field) => {
              const row = preview?.differences.find(
                (item) => item.path === field.path,
              );
              const checked = paths.includes(field.path);
              return (
                <section className="recovery-difference" key={field.path}>
                  <div className="recovery-difference-title">
                    {mode === "fields" ? (
                      <Checkbox
                        checked={checked}
                        disabled={restoring || (!checked && paths.length >= 20)}
                        onChange={(next) =>
                          setPaths((current) =>
                            next
                              ? [...current, field.path]
                              : current.filter((path) => path !== field.path),
                          )
                        }
                        label={field.label}
                      />
                    ) : (
                      <strong>{field.label}</strong>
                    )}
                    {row && (mode === "full" || checked) && (
                      <span>
                        {!row.changed
                          ? t.bridgeRecovery.noChange
                          : row.related
                            ? t.bridgeRecovery.relatedChange
                            : row.laterChanged
                              ? t.bridgeRecovery.willOverwriteLater
                              : t.bridgeRecovery.willRestore}
                      </span>
                    )}
                  </div>
                  {row && (mode === "full" || checked) && (
                    <div className="recovery-values">
                      <div>
                        <small>{t.bridgeRecovery.currentValue}</small>
                        <pre>{valueText(row.current, t)}</pre>
                      </div>
                      <div>
                        <small>{t.bridgeRecovery.restoreValue}</small>
                        <pre>{valueText(row.restore, t)}</pre>
                      </div>
                    </div>
                  )}
                </section>
              );
            })}
          </div>
        )}
        {selected && (mode === "full" || paths.length > 0) && (
          <button
            className="subtle-action recovery-repreview"
            disabled={previewing || restoring}
            onClick={() => setGeneration((value) => value + 1)}
          >
            {t.bridgeRecovery.refreshPreview}
          </button>
        )}
      </Dialog>
    </div>
  );
}
