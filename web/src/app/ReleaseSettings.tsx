import { Button, Select, SettingRow, Switch } from "@pudding/ui";
import { useCssPresence } from "@pudding/ui/motion";
import { useErrorMessage, useMessage } from "@pudding/ui/overlay/Message";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { api, type ReleaseState } from "../ipc/api";
import { useLocale } from "../appearance/locale";
import { readError } from "../session";
import { UpdateReadyNotice } from "./UpdateReadyNotice";
import "./ReleaseSettings.css";

const zh = {
  title: "软件更新",
  check: "检查更新",
  checking: "正在检查更新…",
  checkBusy: "检查中…",
  loading: "正在读取更新状态…",
  unchecked: "尚未检查更新",
  current: "当前版本",
  latest: "已是最新版本",
  download: "下载更新",
  downloading: "正在后台下载更新",
  downloadBusy: "下载中…",
  restartBusy: "重启中…",
  installing: "正在准备重启…",
  available: "发现新版本",
  prepared: "更新已准备好",
  failed: "暂时无法完成更新",
  retry: "重试",
  later: "稍后",
  automatic: "静默更新",
  automaticHint: "后台下载更新，下次打开时自动使用新版。",
  route: "下载线路",
  routeHint: "自动选择 GitHub 或 CNB 中更快的线路。",
  autoRoute: "自动选择",
  channel: "更新渠道",
  stable: "正式版",
  test: "测试版",
  stableHint: "接收经过验证的正式版本。",
  testHint: "提前体验新功能，可能存在不稳定情况。",
  nextOpen: (version: string) => "下次打开时将自动使用 " + version,
  manualReady: (version: string) => "新版本 " + version + "，可重启完成更新",
  version: (version: string) => "新版本 " + version,
  downloadedLater: "下载完成后，下次打开时自动使用新版。",
  manualDownload: "可以继续使用，下载完成后再重启。",
  lastChecked: "上次检查：",
  ready: (version: string, automatic: boolean) =>
    automatic
      ? "Pudding " + version + " 已准备好，下次打开时自动使用新版"
      : "Pudding " + version + " 已准备好",
  restart: "重启更新",
};
const en: typeof zh = {
  title: "Software updates",
  check: "Check for updates",
  checking: "Checking for updates…",
  checkBusy: "Checking…",
  loading: "Loading update status…",
  unchecked: "Updates have not been checked",
  current: "Current version",
  latest: "You’re up to date",
  download: "Download update",
  downloading: "Downloading in the background",
  downloadBusy: "Downloading…",
  restartBusy: "Restarting…",
  installing: "Preparing restart…",
  available: "New version available",
  prepared: "Update ready",
  failed: "Unable to complete the update",
  retry: "Retry",
  later: "Later",
  automatic: "Silent updates",
  automaticHint:
    "Download in the background and use the new version next time you open the app.",
  route: "Download source",
  routeHint: "Automatically choose the faster source between GitHub and CNB.",
  autoRoute: "Automatic",
  channel: "Update channel",
  stable: "Stable",
  test: "Test",
  stableHint: "Receive verified stable releases.",
  testHint: "Try new features early. These releases may be unstable.",
  nextOpen: (version: string) =>
    "Version " + version + " will be used next time you open the app",
  manualReady: (version: string) =>
    "Version " + version + " is ready. Restart to update.",
  version: (version: string) => "New version " + version,
  downloadedLater:
    "Once downloaded, the new version will be used next time you open the app.",
  manualDownload:
    "You can keep working and restart after the download finishes.",
  lastChecked: "Last checked: ",
  ready: (version: string, automatic: boolean) =>
    automatic
      ? "Pudding " + version + " is ready for the next time you open the app"
      : "Pudding " + version + " is ready",
  restart: "Restart to update",
};

type ReleaseSnapshot = { value: ReleaseState | null; error: string };
let releaseSnapshot: ReleaseSnapshot = { value: null, error: "" };
const releaseListeners = new Set<() => void>();
let releasePoll: number | undefined;
let releaseRevision = 0;

function commitRelease(next: ReleaseSnapshot) {
  if (JSON.stringify(next) === JSON.stringify(releaseSnapshot)) return;
  releaseSnapshot = next;
  releaseListeners.forEach((listener) => listener());
}

function scheduleReleaseRead() {
  window.clearTimeout(releasePoll);
  releasePoll = undefined;
  if (!releaseListeners.size || document.hidden) return;
  const phase = releaseSnapshot.value?.update?.phase;
  releasePoll = window.setTimeout(() => void readReleaseState(), phase === "downloading" || phase === "checking" ? 1500 : 30000);
}

async function readReleaseState() {
  if (!releaseListeners.size || document.hidden) return;
  const revision = ++releaseRevision;
  try {
    const value = await api.releaseState();
    if (revision === releaseRevision) commitRelease({ value, error: "" });
  } catch (reason) {
    if (revision === releaseRevision) commitRelease({ value: releaseSnapshot.value, error: readError(reason) });
  } finally {
    if (revision === releaseRevision) scheduleReleaseRead();
  }
}

function publishReleaseState(value: ReleaseState) {
  releaseRevision++;
  commitRelease({ value, error: "" });
  scheduleReleaseRead();
}

function onReleaseVisibility() {
  if (document.hidden) scheduleReleaseRead();
  else void readReleaseState();
}

function subscribeReleaseState(listener: () => void) {
  releaseListeners.add(listener);
  if (releaseListeners.size === 1) {
    void readReleaseState();
    document.addEventListener("visibilitychange", onReleaseVisibility);
  }
  return () => {
    releaseListeners.delete(listener);
    if (!releaseListeners.size) {
      releaseRevision++;
      window.clearTimeout(releasePoll);
      document.removeEventListener("visibilitychange", onReleaseVisibility);
    }
  };
}

/** 关于页与全局更新提示共用同一个宿主轮询。 */
function useReleaseState() {
  const snapshot = useSyncExternalStore(subscribeReleaseState, () => releaseSnapshot);
  return [snapshot.value, publishReleaseState, snapshot.error] as const;
}

/** 关于页只保留一个更新状态区，不展示更新记录或状态图标。 */
export function ReleaseSettings() {
  const locale = useLocale();
  const text = locale === "en" ? en : zh;
  const [state, setState, loadError] = useReleaseState();
  const [action, setAction] = useState<
    "checking" | "downloading" | "installing" | null
  >(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const message = useMessage();
  const release = state?.release;
  const phase = action ?? state?.update?.phase ?? "idle";
  const busy = ["checking", "downloading", "installing"].includes(phase);
  const failure = error || state?.update?.error || loadError;
  useErrorMessage(busy ? null : failure);
  const automatic = state?.automaticUpdates !== false;
  const downloading = phase === "downloading";
  const ready = Boolean(state?.downloaded && release);
  const progress = useRef<HTMLDivElement>(null);
  const showProgress = useCssPresence(downloading, progress);
  // 退场时保留最后一次进度，避免折叠动画中读到新状态的零值。
  const lastProgress = useRef({ received: 0, total: 0 });
  if (downloading && state?.update) lastProgress.current = state.update;
  const { received, total } = lastProgress.current;
  const percent =
    total > 0 ? Math.min(100, Math.round((received / total) * 100)) : 0;
  const checked = state?.lastChecked ? new Date(state.lastChecked) : null;
  const title =
    phase === "installing"
      ? text.installing
      : phase === "checking"
        ? text.checking
        : downloading
          ? text.downloading
          : failure
            ? text.failed
            : ready
              ? text.prepared
              : release
                ? text.available
                : !state
                  ? text.loading
                  : state.lastChecked
                    ? text.latest
                    : text.unchecked;
  const detail =
    ready && release
        ? automatic
          ? text.nextOpen(release.version)
          : text.manualReady(release.version)
        : release
          ? text.version(release.version)
          : text.current + " " + (state?.currentVersion ?? __APP_VERSION__);
  const caption = downloading
    ? automatic
      ? text.downloadedLater
      : text.manualDownload
    : !busy &&
        checked &&
        !Number.isNaN(checked.getTime()) &&
        !release &&
        !failure
      ? text.lastChecked +
        new Intl.DateTimeFormat(locale === "en" ? "en" : "zh-CN", {
          month: "numeric",
          day: "numeric",
          hour: "2-digit",
          minute: "2-digit",
        }).format(checked)
      : "";

  const configure = async (
    route: NonNullable<ReleaseState["route"]>,
    enabled: boolean,
    channel: ReleaseState["channel"],
  ) => {
    setSaving(true);
    message.dismiss();
    try {
      setState(await api.releaseConfigureUpdates(route, enabled, channel));
      setError("");
    } catch (reason) {
      message.error(readError(reason));
    } finally {
      setSaving(false);
    }
  };
  const perform = async () => {
    setError("");
    setAction(ready ? "installing" : release ? "downloading" : "checking");
    try {
      if (ready) {
        await api.releaseInstall();
      } else {
        setState(await (release ? api.releaseDownload() : api.releaseCheck()));
        setAction(null);
      }
    } catch (reason) {
      setError(readError(reason));
      setAction(null);
    }
  };

  return (
    <>
      <section className="settings-group release-settings">
        <h3>{text.title}</h3>
        <div className="release-status" aria-busy={busy}>
          <div className="release-status-top">
            <div
              className="release-status-copy"
              role="status"
              aria-live="polite"
            >
              <strong>{title}</strong>
              <p>{detail}</p>
            </div>
            <Button
              type="button"
              variant={ready && !failure ? "primary" : "secondary"}
              disabled={busy || saving || (!state && !loadError)}
              onClick={() => void perform()}
            >
              {phase === "installing"
                ? text.restartBusy
                : downloading
                  ? text.downloadBusy
                  : phase === "checking"
                    ? text.checkBusy
                    : failure
                      ? text.retry
                      : ready
                        ? text.restart
                        : release
                          ? text.download
                          : text.check}
            </Button>
          </div>
          {showProgress && (
            <div
              ref={progress}
              className="release-progress-reveal"
              data-open={downloading}
            >
              <div>
                <div className="release-download-progress">
                  <div className="release-download-meta">
                    <span>
                      {(received / 1024 / 1024).toFixed(1)} MB /{" "}
                      {(total / 1024 / 1024).toFixed(1)} MB
                    </span>
                    <span>{percent}%</span>
                  </div>
                  <div
                    role="progressbar"
                    aria-label={text.downloading}
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={percent}
                  >
                    <span
                      style={{ transform: "scaleX(" + percent / 100 + ")" }}
                    />
                  </div>
                </div>
              </div>
            </div>
          )}
          {caption && <p className="release-status-caption">{caption}</p>}
        </div>
        <div className="release-preferences">
          <SettingRow
            label={text.channel}
            hint={state?.channel === "test" ? text.testHint : text.stableHint}
          >
            <Select
              label={text.channel}
              value={state?.channel ?? "stable"}
              disabled={!state || saving || busy}
              options={[
                { value: "stable", label: text.stable },
                { value: "test", label: text.test },
              ]}
              onChange={(channel) => {
                if (state && (channel === "stable" || channel === "test"))
                  void configure(state.route ?? "auto", automatic, channel);
              }}
            />
          </SettingRow>
          <SettingRow
            label={text.route}
            hint={
              !state?.route || state.route === "auto"
                ? text.routeHint
                : undefined
            }
          >
            <Select
              label={text.route}
              value={state?.route ?? "auto"}
              disabled={!state || saving || busy}
              options={[
                { value: "auto", label: text.autoRoute },
                { value: "github", label: "GitHub" },
                { value: "cnb", label: "CNB" },
              ]}
              onChange={(route) => {
                if (
                  state &&
                  (route === "auto" || route === "github" || route === "cnb")
                )
                  void configure(route, automatic, state.channel);
              }}
            />
          </SettingRow>
          <SettingRow label={text.automatic} hint={text.automaticHint}>
            <Switch
              label={text.automatic}
              checked={automatic}
              disabled={!state || saving || busy}
              onChange={(enabled) => {
                if (state)
                  void configure(state.route ?? "auto", enabled, state.channel);
              }}
            />
          </SettingRow>
        </div>
      </section>
    </>
  );
}
export function ReleaseNotifications({ paused = false }: { paused?: boolean }) {
  const text = useLocale() === "en" ? en : zh;
  const [state] = useReleaseState();
  const [open, setOpen] = useState(false);
  const [ready, setReady] = useState(!paused);
  useEffect(() => {
    if (paused) {
      setReady(false);
      return;
    }
    let live = true;
    const outgoing = [...document.querySelectorAll('.sd-dialog-layer[data-visible="false"]')];
    const animation = outgoing.flatMap((layer) => layer.getAnimations({ subtree: true }))
      .filter((motion) => Number.isFinite(motion.effect?.getComputedTiming().endTime));
    void Promise.allSettled(animation.map((motion) => motion.finished)).then(() => {
      if (live) setReady(true);
    });
    return () => { live = false; };
  }, [paused]);
  const announced = useRef("");
  const message = useMessage();
  const [restarting, setRestarting] = useState(false);
  useEffect(() => {
    if (!open || paused || !ready || restarting) return;
    const timer = window.setTimeout(() => setOpen(false), 8000);
    return () => window.clearTimeout(timer);
  }, [open, paused, ready, restarting]);
  useEffect(() => {
    if (!state?.downloaded) setOpen(false);
    if (
      !state?.downloaded ||
      !state.release ||
      announced.current ===
        `${state.release.channel}:${state.release.version}:${state.release.sha256}`
    )
      return;
    announced.current = `${state.release.channel}:${state.release.version}:${state.release.sha256}`;
    setOpen(true);
  }, [state]);
  return (
    <>
      <UpdateReadyNotice
        open={Boolean(
          state?.downloaded && state.release && open && !paused && ready,
        )}
        message={
          state?.release
            ? text.ready(
                state.release.version,
                state.automaticUpdates !== false,
              )
            : ""
        }
        action={restarting ? text.restartBusy : text.restart}
        dismiss={text.later}
        busy={restarting}
        onDismiss={() => setOpen(false)}
        onAction={() => {
          setRestarting(true);
          void api.releaseInstall().catch((reason) => {
            message.error(readError(reason));
            setRestarting(false);
          });
        }}
      />
    </>
  );
}
