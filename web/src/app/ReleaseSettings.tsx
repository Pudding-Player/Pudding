import { Button, Select, SettingRow, Switch } from "@pudding/ui";
import { Dialog } from "@pudding/ui/overlay/Dialog";
import { useErrorMessage, useMessage } from "@pudding/ui/overlay/Message";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { api, type ReleaseState } from "../ipc/api";
import { useLocale } from "../appearance/locale";
import { readError } from "../session";
import { useTimestampFormatter } from "../timestamps";
import { isLanPage } from "../ipc/lan";
import { useT } from "../i18n";
import { UpdateReadyNotice } from "./UpdateReadyNotice";
import "./ReleaseSettings.css";

const zh = {
  title: "软件更新",
  check: "检查更新",
  current: "当前版本",
  availableVersion: "可用版本",
  progress: "软件更新进度",
  download: "下载更新",
  restartBusy: "重启中…",
  later: "稍后",
  automatic: "静默更新",
  automaticHint: "后台下载更新，下次打开时自动使用新版。",
  route: "下载线路",
  autoRoute: "自动选择",
  autoRouteHint: "自动选择会使用 GitHub 和 CNB 中较快的线路。",
  githubRouteHint: "如果你是一名魔法师，选择此路线",
  cnbRouteHint: "国内环境的首要选择",
  channel: "更新渠道",
  stable: "正式版",
  test: "测试版",
  stableHint: "接收经过验证的正式版本。",
  testHint: "提前体验新功能，可能存在不稳定情况。",
  nextOpen: (version: string) => "下次打开时将自动使用 " + version,
  manualReady: (version: string) => "新版本 " + version + "，可重启完成更新",
  downloadedLater: "下载完成后，下次打开时自动使用新版。",
  manualDownload: "可以继续使用，下载完成后再重启。",
  lastChecked: "上次检查",
  ready: (version: string, automatic: boolean) =>
    automatic
      ? "Pudding " + version + " 已准备好，下次打开时自动使用新版"
      : "Pudding " + version + " 已准备好",
  restart: "重启更新",
};
const en: typeof zh = {
  title: "Software updates",
  check: "Check for updates",
  current: "Current version",
  availableVersion: "Available version",
  progress: "Software update progress",
  download: "Download update",
  restartBusy: "Restarting…",
  later: "Later",
  automatic: "Silent updates",
  automaticHint:
    "Download in the background and use the new version next time you open the app.",
  route: "Download source",
  autoRoute: "Automatic",
  autoRouteHint: "Automatic uses the faster source between GitHub and CNB.",
  githubRouteHint: "If you’re a wizard, choose this route.",
  cnbRouteHint: "First choice for networks in mainland China.",
  channel: "Update channel",
  stable: "Stable",
  test: "Test",
  stableHint: "Receive verified stable releases.",
  testHint: "Try new features early. These releases may be unstable.",
  nextOpen: (version: string) =>
    "Version " + version + " will be used next time you open the app",
  manualReady: (version: string) =>
    "Version " + version + " is ready. Restart to update.",
  downloadedLater:
    "Once downloaded, the new version will be used next time you open the app.",
  manualDownload:
    "You can keep working and restart after the download finishes.",
  lastChecked: "Last checked",
  ready: (version: string, automatic: boolean) =>
    automatic
      ? "Pudding " + version + " is ready for the next time you open the app"
      : "Pudding " + version + " is ready",
  restart: "Restart to update",
};

type ReleaseSnapshot = {
  value: ReleaseState | null;
  error: string;
  reviewing: boolean;
};
let releaseSnapshot: ReleaseSnapshot = {
  value: null,
  error: "",
  reviewing: false,
};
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
  releasePoll = window.setTimeout(
    () => void readReleaseState(),
    phase === "downloading" || phase === "checking" ? 1500 : 30000,
  );
}

async function readReleaseState() {
  if (!releaseListeners.size || document.hidden) return;
  const revision = ++releaseRevision;
  try {
    const value = await api.releaseState();
    if (revision === releaseRevision)
      commitRelease({ ...releaseSnapshot, value, error: "" });
  } catch (reason) {
    if (revision === releaseRevision)
      commitRelease({ ...releaseSnapshot, error: readError(reason) });
  } finally {
    if (revision === releaseRevision) scheduleReleaseRead();
  }
}

function publishReleaseState(value: ReleaseState) {
  releaseRevision++;
  commitRelease({ ...releaseSnapshot, value, error: "" });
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
  const snapshot = useSyncExternalStore(
    subscribeReleaseState,
    () => releaseSnapshot,
  );
  return [
    snapshot.value,
    publishReleaseState,
    snapshot.error,
    snapshot.reviewing,
  ] as const;
}

type ReleaseAction = "checking" | "downloading" | "installing";

function releaseKey(release: NonNullable<ReleaseState["release"]>) {
  return `${release.channel}:${release.version}:${release.sha256}`;
}

/** 版本与检查时间始终占据相同的行，下载和重启操作在独立弹窗里确认。 */
export function ReleaseSettings() {
  const locale = useLocale();
  const t = useT();
  const lan = isLanPage();
  const formatTime = useTimestampFormatter();
  const text = locale === "en" ? en : zh;
  const [state, setState, loadError] = useReleaseState();
  const [action, setAction] = useState<ReleaseAction | null>(null);
  const [reviewedRelease, setReviewedRelease] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const message = useMessage();
  const release = state?.release;
  const reviewOpen = Boolean(
    release && reviewedRelease === releaseKey(release),
  );
  useLayoutEffect(() => {
    if (!reviewOpen) return;
    // 下载完成后只保留一个重启入口，弹窗退出后再恢复浮层。
    commitRelease({ ...releaseSnapshot, reviewing: true });
    return () => commitRelease({ ...releaseSnapshot, reviewing: false });
  }, [reviewOpen]);
  useEffect(() => {
    if (!reviewOpen && reviewedRelease) setReviewedRelease(null);
  }, [reviewOpen, reviewedRelease]);
  const phase = action ?? state?.update?.phase ?? "idle";
  const busy = ["checking", "downloading", "installing"].includes(phase);
  const loading = !state && !loadError;
  const checkDisabled = busy || saving || loading;
  useErrorMessage(busy ? null : error || state?.update?.error || loadError);
  const automatic = state?.automaticUpdates !== false;
  const selectedRoute = state?.route ?? "auto";
  const routeHints = {
    auto: text.autoRouteHint,
    github: text.githubRouteHint,
    cnb: text.cnbRouteHint,
  };
  const ready = Boolean(state?.downloaded && release);
  const hasActivity = loading || busy;
  const progress = useRef<number | undefined>(undefined);
  // 进度条淡出时保留最后的数值，避免在隐藏前跳回零。
  if (hasActivity) {
    const update = state?.update;
    progress.current =
      phase === "downloading" &&
      update?.phase === "downloading" &&
      update.total > 0
        ? Math.min(100, Math.round((update.received / update.total) * 100))
        : undefined;
  }
  const currentVersion = state?.currentVersion ?? __APP_VERSION__;
  const availableVersion = release?.version ?? "—";
  const checkedTime = formatTime(state?.lastChecked) || "—";
  const downloadHint = automatic ? text.downloadedLater : text.manualDownload;
  const readyHint = release
    ? automatic
      ? text.nextOpen(release.version)
      : text.manualReady(release.version)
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
  const perform = async (operation: ReleaseAction) => {
    if (checkDisabled) return;
    setError("");
    setAction(operation);
    try {
      if (operation === "installing") {
        await api.releaseInstall();
      } else {
        if (operation === "downloading") setReviewedRelease(null);
        setState(
          await (operation === "downloading"
            ? api.releaseDownload()
            : api.releaseCheck()),
        );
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
        <div className="release-status">
          <div className="release-status-top">
            <div className="release-status-copy">
              <strong className="release-status-field">
                <span>{text.current}</span>
                <bdi className="release-status-value" title={currentVersion}>
                  {currentVersion}
                </bdi>
              </strong>
              <p className="release-status-field" aria-live="polite">
                <span>{text.availableVersion}</span>
                <button
                  type="button"
                  className="release-status-value release-version-action"
                  aria-label={`${text.availableVersion} ${availableVersion}`}
                  aria-haspopup="dialog"
                  data-available={Boolean(release)}
                  title={availableVersion}
                  disabled={!release || checkDisabled}
                  onClick={() =>
                    release && setReviewedRelease(releaseKey(release))
                  }
                >
                  {availableVersion}
                </button>
              </p>
            </div>
            <Button
              type="button"
              aria-disabled={checkDisabled}
              aria-busy={phase === "checking"}
              onClick={() => void perform("checking")}
            >
              {text.check}
            </Button>
          </div>
          <p
            className="release-status-field release-status-caption"
            aria-live="polite"
          >
            <span>{text.lastChecked}</span>
            <bdi className="release-status-value" title={checkedTime}>
              {checkedTime}
            </bdi>
          </p>
          <div
            className="release-status-progress"
            role="progressbar"
            aria-label={text.progress}
            aria-valuenow={progress.current}
            aria-hidden={!hasActivity}
            data-active={hasActivity}
            data-determinate={progress.current !== undefined}
          >
            <span
              style={{ transform: `scaleX(${(progress.current ?? 0) / 100})` }}
            />
          </div>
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
                  void configure(selectedRoute, automatic, channel);
              }}
            />
          </SettingRow>
          <SettingRow
            label={text.route}
            hint={
              <span className="release-route-hints" aria-live="polite">
                {Object.entries(routeHints).map(([route, hint]) => (
                  <span key={route} aria-hidden={route !== selectedRoute}>
                    {hint}
                  </span>
                ))}
              </span>
            }
          >
            <Select
              label={text.route}
              value={selectedRoute}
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
                  void configure(selectedRoute, enabled, state.channel);
              }}
            />
          </SettingRow>
        </div>
      </section>
      <Dialog
        title={text.title}
        description={`${text.availableVersion} ${availableVersion}`}
        open={reviewOpen}
        onClose={() => setReviewedRelease(null)}
        dismissible={phase !== "installing"}
        compact
        footer={
          <>
            <Button
              type="button"
              disabled={phase === "installing"}
              onClick={() => setReviewedRelease(null)}
            >
              {text.later}
            </Button>
            {(!ready || !lan) && (
              <Button
                type="button"
                variant="primary"
                disabled={checkDisabled}
                aria-busy={phase === "installing"}
                onClick={() =>
                  void perform(ready ? "installing" : "downloading")
                }
              >
                {ready ? text.restart : text.download}
              </Button>
            )}
          </>
        }
      >
        <p className="release-dialog-hint">
          {ready ? (lan ? t.lan.updateOnDesktop : readyHint) : downloadHint}
        </p>
      </Dialog>
    </>
  );
}
export function ReleaseNotifications({
  paused: appPaused = false,
}: {
  paused?: boolean;
}) {
  const text = useLocale() === "en" ? en : zh;
  const [state, , , reviewing] = useReleaseState();
  const paused = appPaused || reviewing;
  const [open, setOpen] = useState(false);
  const [ready, setReady] = useState(!paused);
  useEffect(() => {
    if (paused) {
      setReady(false);
      return;
    }
    let live = true;
    const outgoing = [
      ...document.querySelectorAll('.sd-dialog-layer[data-visible="false"]'),
    ];
    const animation = outgoing
      .flatMap((layer) => layer.getAnimations({ subtree: true }))
      .filter((motion) =>
        Number.isFinite(motion.effect?.getComputedTiming().endTime),
      );
    void Promise.allSettled(animation.map((motion) => motion.finished)).then(
      () => {
        if (live) setReady(true);
      },
    );
    return () => {
      live = false;
    };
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
      announced.current === releaseKey(state.release)
    )
      return;
    announced.current = releaseKey(state.release);
    setOpen(true);
  }, [state]);
  return (
    <>
      <UpdateReadyNotice
        open={Boolean(
          !isLanPage() &&
          state?.downloaded &&
          state.release &&
          open &&
          !paused &&
          ready,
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
