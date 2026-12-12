import { useState } from "react";
import { MotionSwitch, ScheduleMenu } from "@pudding/ui";
import {
  CheckIcon,
  ChevronIcon,
  RefreshIcon,
  TrashIcon,
} from "@pudding/ui/icons";
import { api } from "../../ipc/api";
import type { PluginInfo, PluginRelease } from "../../ipc/types";
import { useT } from "../../i18n";

type CheckState =
  | { kind: "idle" | "checking" | "current" | "failed" }
  | { kind: "available"; release: PluginRelease };

function PluginUpdate({
  id,
  version,
  onClose,
}: {
  id: string;
  version: string;
  onClose(): void;
}) {
  const t = useT();
  const [state, setState] = useState<CheckState>({ kind: "idle" });
  const checking = state.kind === "checking";
  const check = async () => {
    if (checking) return;
    if (state.kind === "available") {
      window.open(state.release.releaseUrl, "_blank", "noopener,noreferrer");
      onClose();
      return;
    }
    setState({ kind: "checking" });
    try {
      const release = await api.checkPluginVersion(id);
      setState(release ? { kind: "available", release } : { kind: "current" });
    } catch {
      setState({ kind: "failed" });
    }
  };
  const labels = {
    idle: t.extensions.checkVersion,
    checking: t.extensions.checkingVersion,
    current: t.extensions.noUpdate,
    failed: t.extensions.checkFailed,
    available: t.extensions.viewRelease,
  };
  const Icon =
    state.kind === "current"
      ? CheckIcon
      : state.kind === "available"
        ? ChevronIcon
        : RefreshIcon;
  const detail =
    state.kind === "failed"
      ? t.common.retry
      : state.kind === "available"
        ? state.release.version
        : version;
  return (
    <MotionSwitch className="plugin-update" viewKey={state.kind} kind="panel">
      <button
        type="button"
        role="menuitem"
        aria-busy={checking}
        disabled={checking}
        onClick={() => void check()}
      >
        <Icon
          className={
            state.kind === "available"
              ? "plugin-release-chevron"
              : "button-icon"
          }
        />
        <span aria-live="polite">{labels[state.kind]}</span>
        <span className="muted" title={detail}>
          {detail}
        </span>
      </button>
    </MotionSwitch>
  );
}

export function PluginActions({
  plugin,
  onRemove,
}: {
  plugin: PluginInfo;
  onRemove(): void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const { id, name, version } = plugin.manifest;
  const enabled = plugin.configuredEnabled ?? plugin.status === "enabled";
  const removable = !plugin.bundled && !plugin.host;
  if (!removable && !plugin.hasVersionSource) return null;
  return (
    <div className="plugin-actions">
      <ScheduleMenu
        open={open}
        label={t.taskCard.moreActions(name)}
        point={null}
        onToggle={() => setOpen(!open)}
        onClose={() => setOpen(false)}
      >
        {plugin.hasVersionSource && (
          <PluginUpdate
            key={`${id}:${version}`}
            id={id}
            version={version}
            onClose={() => setOpen(false)}
          />
        )}
        {removable && (
          <button
            type="button"
            role="menuitem"
            className="plugin-remove"
            disabled={enabled}
            onClick={() => {
              setOpen(false);
              onRemove();
            }}
          >
            <TrashIcon className="button-icon" />
            {t.extensions.remove}
            {enabled && (
              <span className="muted">{t.extensions.disableFirst}</span>
            )}
          </button>
        )}
      </ScheduleMenu>
    </div>
  );
}
