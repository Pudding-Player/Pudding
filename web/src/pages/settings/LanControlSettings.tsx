import { Button, SettingRow, Switch, useMessage } from "@pudding/ui";
import { useEffect, useRef, useState } from "react";
import { api } from "../../ipc/api";
import type { LanControlState } from "../../ipc/lan";
import { readError } from "../../session";
import { copyText } from "../../clipboard";
import { useT } from "../../i18n";

export function LanControlSettings() {
  const t = useT();
  const message = useMessage();
  const [status, setStatus] = useState<LanControlState | null>(null);
  const [saving, setSaving] = useState(false);
  const pending = useRef(false);
  const revision = useRef(0);
  const lastExpanded = useRef<LanControlState | null>(null);
  const enabled = status?.enabled ?? false;
  if (enabled) lastExpanded.current = status;

  useEffect(() => {
    let current = true;
    let reading = false;
    const refresh = async () => {
      if (pending.current || reading) return;
      reading = true;
      const generation = revision.current;
      try {
        const data = await api.lanState();
        if (current && generation === revision.current) setStatus(data);
      } catch (reason) {
        if (current && !enabled) message.error(readError(reason));
      } finally {
        reading = false;
      }
    };
    void refresh();
    const timer = enabled ? window.setInterval(() => void refresh(), 5000) : undefined;
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [enabled, message]);

  const change = async (value: boolean) => {
    if (pending.current) return;
    pending.current = true;
    revision.current++;
    setSaving(true);
    try {
      setStatus(await api.setLanEnabled(value));
    } catch (reason) {
      message.error(readError(reason));
    } finally {
      pending.current = false;
      setSaving(false);
    }
  };

  const copy = async (address: string) => {
    try {
      await copyText(address);
      message.success(t.lan.copied);
    } catch {
      message.error(t.contextMenu.clipboardFailed);
    }
  };

  const details = lastExpanded.current;
  const accessUrl = details?.accessUrl;
  return (
    <section className="settings-group lan-settings" data-enabled={enabled}>
      <SettingRow label={t.lan.title} hint={t.lan.description}>
        <Switch label={t.lan.title} checked={enabled} disabled={!status || saving} onChange={change} />
      </SettingRow>
      <div className="lan-settings-details" data-open={enabled} aria-hidden={!enabled} inert={!enabled}>
        <div>
          {details && (
            <SettingRow label={t.lan.address} hint={details.address ?? details.error ?? t.lan.preparing}>
              {accessUrl ? (
                <Button variant="secondary" onClick={() => void copy(accessUrl)}>
                  {t.lan.copy}
                </Button>
              ) : (
                <Button variant="secondary" disabled={saving} onClick={() => void change(true)}>
                  {t.common.retry}
                </Button>
              )}
            </SettingRow>
          )}
        </div>
      </div>
    </section>
  );
}
