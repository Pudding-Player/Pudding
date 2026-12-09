import { Button, ScrollArea } from "@pudding/ui";
import { useEffect, useState } from "react";
import { MotionSwitch, SettingsScope, useMessage } from "@pudding/ui";
import "./SettingsPage.css";
import type { Bootstrap } from "../../ipc/types";
import {
  BridgeIcon,
  ModelIcon,
  SettingsIcon,
  BrandIcon,
  HelpIcon,
} from "@pudding/ui/icons";
import { Select } from "@pudding/ui/controls/Select";
import { ThemeSwitch } from "@pudding/ui/controls/ThemeSwitch";
import { ModelsPage } from "./ModelsPage";
import { MemorySettings } from "../memory/MemoryControls";
import { AboutPage } from "./AboutPage";
import { BridgePage } from "../bridge/BridgePage";
import { LanControlSettings } from "./LanControlSettings";
import { isLanPage } from "../../ipc/lan";
/** 更新弹窗的指南链接要跳到的设置页（跨页面打开）。 */
export type HelpOpen = "models" | "bridge" | "extensions" | "tasks" | "memory";
import { SettingRow } from "@pudding/ui/controls/SettingRow";
import { SlidingTabs } from "@pudding/ui/controls/SlidingTabs";
import { ConfigEditor } from "../../components/bridge/ConfigEditor";
import { api, framelessWindow } from "../../ipc/api";
import { hostPluginEnabled } from "../../ipc/providers";
import { useTheme, writeTheme } from "../../appearance";
import {
  LOCALE_OPTIONS,
  useLocale,
  writeLocale,
  type LocaleId,
} from "../../appearance/locale";
import { useT } from "../../i18n";
import sponsorQr from "../../brand/sponsor-qr.jpg";

type Section = "settings" | "models" | "bridge" | "sponsor" | "about";

export function SettingsPage({
  bootstrap,
  section,
  onSection,
  reload,
  modelGuideRequested,
  onModelGuideStart,
  onModelGuideClose,
}: {
  bootstrap: Bootstrap;
  section: Section;
  onSection(section: Section | HelpOpen): void;
  reload(): Promise<void>;
  modelGuideRequested?: boolean;
  onModelGuideStart?(): void;
  onModelGuideClose?(reason: "complete" | "dismiss"): void;
}) {
  const t = useT();
  const lan = isLanPage();
  const message = useMessage();
  const theme = useTheme();
  const locale = useLocale();
  const [sendKey, setSendKey] = useState(
    () => localStorage.getItem("pudding-send-key") ?? "enter",
  );
  // 托盘开关只在桌面壳里可用，浏览器预览下不显示这个分组。
  const [trayEnabled, setTrayEnabled] = useState<boolean | null>(null);
  useEffect(() => {
    if (!framelessWindow()) return;
    api
      .trayState()
      .then((result) => setTrayEnabled(result.enabled))
      .catch((reason: unknown) =>
        message.error(
          reason instanceof Error ? reason.message : String(reason),
        ),
      );
  }, [message]);
  const [editing, setEditing] = useState(false);
  const [configPath, setConfigPath] = useState(bootstrap.configPath);
  useEffect(() => setConfigPath(bootstrap.configPath), [bootstrap.configPath]);
  useEffect(() => {
    if (bootstrap.configPath || lan) return;
    void api
      .configRead()
      .then((result) => {
        if (result.path) setConfigPath(result.path);
      })
      .catch((reason: unknown) =>
        message.error(
          reason instanceof Error ? reason.message : String(reason),
        ),
      );
  }, [bootstrap.configPath, lan, message]);
  return (
    <SettingsScope className="settings-layout">
      <div className="settings-column">
        <div className="settings-nav">
          <SlidingTabs
            ariaLabel={t.settings.categories}
            value={section}
            onChange={onSection}
            items={[
              {
                id: "settings",
                name: t.settings.general,
                icon: <SettingsIcon className="button-icon" />,
              },
              {
                id: "models",
                name: t.settings.models,
                icon: <ModelIcon className="button-icon" />,
              },
              ...(hostPluginEnabled(bootstrap)
                ? [
                    {
                      id: "bridge" as const,
                      name: t.settings.connections,
                      icon: <BridgeIcon className="button-icon" />,
                    },
                  ]
                : []),
              {
                id: "sponsor",
                name: t.settings.sponsor,
                icon: <BrandIcon className="button-icon" />,
              },
              {
                id: "about",
                name: t.settings.about,
                icon: <HelpIcon className="button-icon" />,
              },
            ]}
          />
        </div>
        <ScrollArea
          className={`settings-scroll-area${section === "models" ? " is-models" : ""}`}
          viewportClassName="settings-content"
          role="region"
          aria-label={t.account.settings}
          tabIndex={section === "models" ? undefined : 0}
        >
          <MotionSwitch
            viewKey={section}
            kind="panel"
            className="settings-panel"
          >
            {section === "models" ? (
              <ModelsPage
                bootstrap={bootstrap}
                reload={reload}
                guideRequested={modelGuideRequested}
                onGuideStart={onModelGuideStart}
                onGuideClose={onModelGuideClose}
              />
            ) : section === "bridge" ? (
              <BridgePage bootstrap={bootstrap} reload={reload} />
            ) : section === "sponsor" ? (
              <SponsorNote />
            ) : section === "about" ? (
              <AboutPage />
            ) : (
              <div className="settings-general">
                <h2>{t.settings.general}</h2>
                <section className="settings-group">
                  <SettingRow label={t.settings.theme}>
                    <ThemeSwitch theme={theme} onChange={writeTheme} />
                  </SettingRow>
                  <SettingRow label={t.settings.language}>
                    <Select
                      label={t.settings.language}
                      value={locale}
                      options={LOCALE_OPTIONS}
                      onChange={(value) => writeLocale(value as LocaleId)}
                    />
                  </SettingRow>
                </section>
                <section className="settings-group">
                  <h3>{t.settings.dialogHeading}</h3>
                  <SettingRow label={t.settings.sendKey}>
                    <Select
                      label={t.settings.sendKey}
                      value={sendKey}
                      options={[
                        { value: "enter", label: t.settings.sendKeyEnter },
                        {
                          value: "modifier",
                          label: t.settings.sendKeyModifier,
                        },
                      ]}
                      onChange={(value) => {
                        setSendKey(value);
                        localStorage.setItem("pudding-send-key", value);
                      }}
                    />
                  </SettingRow>
                </section>
                <MemorySettings onManage={() => onSection("memory")} />
                {window.__PUDDING_DESKTOP__ && <LanControlSettings />}
                {trayEnabled !== null ? (
                  <section className="settings-group">
                    <h3>{t.settings.tray}</h3>
                    <SettingRow
                      label={t.settings.trayIcon}
                      hint={t.settings.trayIconHint}
                    >
                      <Select
                        label={t.settings.trayIcon}
                        value={trayEnabled ? "show" : "hide"}
                        options={[
                          { value: "show", label: t.settings.trayShow },
                          { value: "hide", label: t.settings.trayHide },
                        ]}
                        onChange={(value) => {
                          const next = value === "show";
                          setTrayEnabled(next);
                          api.traySetEnabled(next).catch((reason: unknown) => {
                            setTrayEnabled(!next);
                            message.error(
                              reason instanceof Error
                                ? reason.message
                                : String(reason),
                            );
                          });
                        }}
                      />
                    </SettingRow>
                  </section>
                ) : null}
                {!lan && (
                  <section className="settings-group">
                    <h3>{t.settings.configHeading}</h3>
                    <SettingRow label={t.settings.configFile} hint={configPath}>
                      <Button variant="subtle" onClick={() => setEditing(true)}>
                        {t.configEditor.editConfig}
                      </Button>
                    </SettingRow>
                  </section>
                )}
              </div>
            )}
          </MotionSwitch>
        </ScrollArea>
      </div>
      {!lan && (
        <ConfigEditor
          path={configPath}
          open={editing}
          onClose={() => setEditing(false)}
          onSaved={reload}
          onPath={setConfigPath}
        />
      )}
    </SettingsScope>
  );
}

function SponsorNote() {
  const t = useT();
  return (
    <aside className="settings-sponsor">
      <h2>{t.settings.sponsor}</h2>
      <p>{t.settings.sponsorNote}</p>
      <img
        className="settings-sponsor-qr"
        src={sponsorQr}
        alt={t.settings.qrLabel}
        width={168}
        height={162}
      />
    </aside>
  );
}
