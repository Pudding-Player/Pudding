import { Button } from "@pudding/ui";
import { useEffect, useRef, useState } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { api, type ReleaseState } from "../ipc/api";
import { SettingRow } from "@pudding/ui/controls/SettingRow";
import { Toast } from "@pudding/ui/overlay/Toast";
import { useLocale } from "../appearance/locale";
import { readError } from "../session";
import { Select, Switch } from "@pudding/ui";
import "./ReleaseSettings.css";
import { UpdateReadyNotice } from "./UpdateReadyNotice";

const zh = {
  title: "软件更新",
  check: "检查更新",
  checking: "正在检查…",
  current: "当前版本",
  latest: "暂无可用更新。",
  download: "下载更新",
  downloading: "正在下载并校验…",
  downloadBusy: "下载中…",
  restartBusy: "重启中…",
  install: "重启更新",
  installing: "正在准备重启…",
  available: "发现新版本",
  revised: "当前版本有修订",
  later: "稍后",
  verified: "下载完成，校验已通过。安装时将关闭并重启软件。",
  preserve: "更新会保留现有数据。",
  automatic: "后台下载更新",
  route: "更新线路",
  autoRoute: "自动选择",
  ready: (version: string) => `Pudding ${version} 已准备好`,
  restart: "重启更新",
};
const en: typeof zh = {
  title: "Software updates",
  check: "Check for updates",
  checking: "Checking…",
  current: "Current version",
  latest: "No update available.",
  download: "Download update",
  downloading: "Downloading and verifying…",
  downloadBusy: "Downloading…",
  restartBusy: "Restarting…",
  install: "Restart to update",
  installing: "Preparing restart…",
  available: "New version available",
  revised: "A revision is available",
  later: "Later",
  verified: "Download verified. Installing will close and restart the app.",
  preserve: "Your data will be kept.",
  automatic: "Download updates in the background",
  route: "Update source",
  autoRoute: "Automatic",
  ready: (version: string) => `Pudding ${version} is ready`,
  restart: "Restart to update",
};

/** 只读取宿主缓存，网络检查与下载由宿主后台线程负责。 */
function useReleaseState() {
  const [state, setState] = useState<ReleaseState | null>(null);
  useEffect(() => {
    let active = true;
    let timer = 0;
    const refresh = async () => {
      let delay = 15000;
      try {
        const next = await api.releaseState();
        if (!active) return;
        setState(next);
        if (
          next.update?.phase === "downloading" ||
          next.update?.phase === "checking"
        )
          delay = 1500;
      } catch {
        /* 自动读取失败不打断当前操作。 */
      }
      if (active) timer = window.setTimeout(() => void refresh(), delay);
    };
    void refresh();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, []);
  return [state, setState] as const;
}

function ReleaseActions({
  state,
  onState,
  onDismiss,
}: {
  state: ReleaseState;
  onState(state: ReleaseState): void;
  onDismiss?(): void;
}) {
  const locale = useLocale();
  const text = locale === "en" ? en : zh;
  const [phase, setPhase] = useState<"idle" | "downloading" | "installing">(
    "idle",
  );
  const [error, setError] = useState("");
  if (!state.release) return null;
  const release = state.release;
  const notes = release.notes
    .trim()
    .replace(/^#\s+([^\r\n]+)\r?\n+/, (heading, title: string) =>
      [release.version, `v${release.version}`].includes(title.trim())
        ? ""
        : heading,
    );
  const available =
    release.version === state.currentVersion ? text.revised : text.available;
  const size =
    release.size > 0
      ? `${new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(release.size / 1024 / 1024)} MB`
      : "";
  const busy =
    phase !== "idle" ||
    state.update?.phase === "downloading" ||
    state.update?.phase === "checking";
  return (
    <div
      className={`release-actions${onDismiss ? " is-notification" : ""}`}
      aria-busy={busy}
    >
      <div className="release-info">
        <strong>
          {available} · {release.version}
        </strong>
        <span className="release-metadata">
          {text.current} {state.currentVersion}
          {size ? ` · ${size}` : ""}
        </span>
      </div>
      {notes && (
        <div
          className="release-notes"
          tabIndex={0}
          role="region"
          aria-label={text.title}
        >
          <Markdown remarkPlugins={[remarkGfm]}>{notes}</Markdown>
        </div>
      )}
      <p className="release-progress" role="status" aria-live="polite">
        {busy
          ? phase === "installing"
            ? text.installing
            : state.update?.phase === "checking"
              ? text.checking
              : text.downloading
          : state.downloaded
            ? text.verified
            : text.preserve}
      </p>
      {state.update?.phase === "downloading" && state.update.total > 0 && (
        <div className="release-download-progress">
          <div
            role="progressbar"
            aria-label={text.downloading}
            aria-valuemin={0}
            aria-valuemax={state.update.total}
            aria-valuenow={state.update.received}
          >
            <span
              style={{
                transform: `scaleX(${Math.min(1, state.update.received / state.update.total)})`,
              }}
            />
          </div>
          <span>
            {(state.update.received / 1024 / 1024).toFixed(1)} /{" "}
            {(state.update.total / 1024 / 1024).toFixed(1)} MB
          </span>
        </div>
      )}
      {error && (
        <p className="release-error" role="alert">
          {error}
        </p>
      )}
      <div className="release-action-buttons">
        {onDismiss && (
          <Button
            type="button"
            variant="secondary"
            disabled={phase === "installing"}
            onClick={onDismiss}
          >
            {text.later}
          </Button>
        )}
        <Button
          type="button"
          variant="primary"
          disabled={busy}
          onClick={async () => {
            setPhase(state.downloaded ? "installing" : "downloading");
            setError("");
            try {
              if (state.downloaded) {
                await api.releaseInstall();
              } else {
                onState(await api.releaseDownload());
                setPhase("idle");
              }
            } catch (reason) {
              setError(readError(reason));
              setPhase("idle");
            }
          }}
        >
          {busy
            ? phase === "installing"
              ? text.restartBusy
              : state.update?.phase === "checking"
                ? text.checking
                : text.downloadBusy
            : state.downloaded
              ? text.install
              : text.download}
        </Button>
      </div>
    </div>
  );
}

/**
 * 「关于」页的软件更新区：release.state 是唯一数据源，
 * 检查结果与错误走 Toast 浮层，不插入设置列表。
 */
export function ReleaseSettings() {
  const text = useLocale() === "en" ? en : zh;
  const [state, setState] = useReleaseState();
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  return (
    <>
      <section className="settings-group release-settings">
        <h3>{text.title}</h3>
        <SettingRow label={text.automatic}>
          <Switch
            label={text.automatic}
            checked={state?.automaticUpdates !== false}
            disabled={!state}
            onChange={(automatic) => {
              void api
                .releaseConfigureUpdates(state?.route ?? "auto", automatic)
                .then(setState)
                .catch((reason) => setMessage(readError(reason)));
            }}
          />
        </SettingRow>
        <SettingRow label={text.route}>
          <Select
            label={text.route}
            value={state?.route ?? "auto"}
            disabled={!state || state.update?.phase === "downloading"}
            options={[
              { value: "auto", label: text.autoRoute },
              { value: "github", label: "GitHub" },
              { value: "cnb", label: "CNB" },
            ]}
            onChange={(route) => {
              if (route !== "auto" && route !== "github" && route !== "cnb")
                return;
              void api
                .releaseConfigureUpdates(
                  route,
                  state?.automaticUpdates !== false,
                )
                .then(setState)
                .catch((reason) => setMessage(readError(reason)));
            }}
          />
        </SettingRow>
        <SettingRow
          label={text.current}
          hint={state?.currentVersion ?? __APP_VERSION__}
        >
          <Button
            type="button"
            variant="secondary"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              setMessage("");
              try {
                const next = await api.releaseCheck();
                setState(next);
                if (!next.release) setMessage(text.latest);
              } catch (reason) {
                setMessage(readError(reason));
              } finally {
                setBusy(false);
              }
            }}
          >
            {busy ? text.checking : text.check}
          </Button>
        </SettingRow>
        {state && <ReleaseActions state={state} onState={setState} />}
      </section>
      {message && <Toast message={message} onDismiss={() => setMessage("")} />}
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
    // 等前一个 Dialog 的退出动画结束，避免两层遮罩和焦点陷阱叠加。
    const timer = window.setTimeout(() => setReady(true), 300);
    return () => window.clearTimeout(timer);
  }, [paused]);
  const announced = useRef("");
  const [error, setError] = useState("");
  const [restarting, setRestarting] = useState(false);
  useEffect(() => {
    if (!open || paused || !ready || restarting) return;
    const timer = window.setTimeout(() => setOpen(false), 8000);
    return () => window.clearTimeout(timer);
  }, [open, paused, ready, restarting]);
  useEffect(() => {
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
        open={Boolean(state?.release && open && !paused && ready)}
        message={state?.release ? text.ready(state.release.version) : ""}
        action={restarting ? text.restartBusy : text.restart}
        dismiss={text.later}
        busy={restarting}
        onDismiss={() => setOpen(false)}
        onAction={() => {
          setRestarting(true);
          void api.releaseInstall().catch((reason) => {
            setError(readError(reason));
            setRestarting(false);
          });
        }}
      />
      {error && <Toast message={error} onDismiss={() => setError("")} />}
    </>
  );
}
