import { ExtensionList, ExtensionRow } from "@pudding/ui";
import { SearchField, EmptyState, FormField } from "@pudding/ui";
import { Button, Dialog } from "@pudding/ui";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import "./ExtensionsPage.css";
import { api, canPickImportDirectory } from "../../ipc/api";
import { useErrorMessage, useMessage } from "@pudding/ui/overlay/Message";
import { ConfirmDialog } from "@pudding/ui/overlay/ConfirmDialog";
import { PluginIcon, PlusIcon } from "@pudding/ui/icons";
import { readError } from "../../session";
import type { Bootstrap, PluginVersionResult } from "../../ipc/types";
import { MotionSwitch } from "@pudding/ui/controls/MotionSwitch";
import { SlidingTabs } from "@pudding/ui/controls/SlidingTabs";
import { providerOfTool } from "../../ipc/providers";
import { useT } from "../../i18n";
import { skillLabel } from "../../components/chat/SkillMenu";
import { PageListBody } from "../../components/shell/PageListBody";
import { SoftwareSupportDialog } from "./SoftwareSupportDialog";
import { PluginActions } from "./PluginActions";

function pluginGlyph(icon?: string) {
  return icon ? (
    <img className="software-icon" src={icon} alt="" />
  ) : (
    <PluginIcon />
  );
}

type VersionCheck =
  | { state: "checking" }
  | { state: "complete"; plugins: PluginVersionResult[] }
  | { state: "failed"; message: string };

export function ExtensionsPage({
  bootstrap,
  reload,
  tab = "skills",
  onTab,
  onOpenHost,
}: {
  bootstrap: Bootstrap;
  reload(): Promise<void>;
  tab?: "skills" | "plugins";
  onTab?(tab: "skills" | "plugins"): void;
  onOpenHost?(): void;
}) {
  const t = useT();
  const [uncontrolled, setUncontrolled] = useState<"skills" | "plugins">(tab);
  const currentTab = onTab ? tab : uncontrolled;
  const importFormId = useId();
  const importLabel =
    currentTab === "skills"
      ? t.extensions.importSkills
      : t.extensions.importPlugins;
  const setTab = (value: "skills" | "plugins") => {
    if (onTab) onTab(value);
    else setUncontrolled(value);
  };
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState("");
  const [softwareId, setSoftwareId] = useState("");
  const [softwareOpen, setSoftwareOpen] = useState(false);
  const [install, setInstall] = useState(false);
  const [importPaths, setImportPaths] = useState({ plugins: "", skills: "" });
  const path = importPaths[currentTab];
  const setPath = (value: string) =>
    setImportPaths((paths) => ({ ...paths, [currentTab]: value }));
  const [picking, setPicking] = useState(false);
  const [busy, setBusy] = useState(false);
  const message = useMessage();
  const [pendingRemove, setPendingRemove] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const [showVersions, setShowVersions] = useState(false);
  const [versionCheck, setVersionCheck] = useState<VersionCheck | null>(null);
  const [toggling, setToggling] = useState<Map<string, boolean>>(
    () => new Map(),
  );
  const pending = useRef(new Set<string>());
  const browse = async () => {
    if (picking || busy) return;
    setPicking(true);
    message.dismiss();
    try {
      const directory = await api.pickImportDirectory(currentTab, path);
      if (directory) setPath(directory);
    } catch (reason) {
      message.error(readError(reason));
    } finally {
      setPicking(false);
    }
  };
  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    message.dismiss();
    try {
      await action();
      await reload();
      return true;
    } catch (reason) {
      message.error(readError(reason));
      return false;
    } finally {
      setBusy(false);
    }
  };
  const checkVersions = async () => {
    setShowVersions(true);
    setVersionCheck({ state: "checking" });
    try {
      const { plugins } = await api.checkPluginVersions();
      setVersionCheck({ state: "complete", plugins });
    } catch (reason) {
      setVersionCheck({ state: "failed", message: readError(reason) });
    }
  };
  const canCheckVersions =
    currentTab === "plugins" &&
    bootstrap.plugins.some((plugin) => plugin.hasVersionSource);

  const items =
    currentTab === "skills"
      ? bootstrap.skills.map((skill) => ({
          id: skill.name,
          name: skillLabel(skill),
          description: skill.description,
          enabled: skill.enabled !== false,
          available: skill.available !== false,
          unavailableReason: skill.unavailableReason ?? "",
          meta:
            skill.source === "product"
              ? t.extensions.bundled
              : skill.source === "user"
                ? t.extensions.local
                : skill.source,
          detail: skill.instructions ?? "",
          error: "",
          host: false,
          bundled: false,
          icon: "",
          softwareSupport: false,
        }))
      : bootstrap.plugins.map((plugin) => ({
          id: plugin.manifest.id,
          name: plugin.manifest.name,
          description: plugin.manifest.description ?? "",
          enabled: plugin.configuredEnabled ?? plugin.status === "enabled",
          available: plugin.status === "enabled",
          unavailableReason: plugin.error ?? "",
          meta: plugin.host ? t.extensions.bundled : plugin.manifest.version,
          detail: plugin.host
            ? ""
            : bootstrap.tools
                .filter(
                  (tool) =>
                    providerOfTool(tool.name, tool.source) ===
                    plugin.manifest.id,
                )
                .map((tool) => tool.description || tool.name)
                .join("\n\n"),
          error: plugin.error ?? "",
          host: plugin.host === true,
          bundled: plugin.bundled === true || plugin.host === true,
          icon: plugin.icon,
          softwareSupport: plugin.softwareSupport === true,
        }));
  const filtered = items.filter((item) =>
    (item.name + item.id + item.description)
      .toLowerCase()
      .includes(query.toLowerCase()),
  );
  const current = items.find((item) => item.id === selected);
  const toggle = async (id: string, enabled: boolean) => {
    const key = `${currentTab}:${id}`;
    if (pending.current.has(key)) return;
    pending.current.add(key);
    setToggling((current) => new Map(current).set(key, enabled));
    message.dismiss();
    try {
      if (currentTab === "skills") await api.setSkillEnabled(id, enabled);
      else await api.setPluginEnabled(id, enabled);
      await reload();
    } catch (reason) {
      message.error(readError(reason));
    } finally {
      pending.current.delete(key);
      setToggling((current) => {
        const next = new Map(current);
        next.delete(key);
        return next;
      });
    }
  };
  useEffect(() => {
    let cancelled = false;
    const scan = () => {
      void api
        .reloadExtensions()
        .then(() => (cancelled ? undefined : reload()))
        .catch((reason) => {
          if (!cancelled) message.error(readError(reason));
        });
    };
    scan();
    const onVisible = () => {
      if (document.visibilityState === "visible") scan();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      cancelled = true;
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [reload]);
  useErrorMessage(open && !install ? current?.error : undefined, current?.id);
  // 与宿主的加载顺序一致，同 ID 只使用先登记的插件。
  const pluginById = (id: string) =>
    bootstrap.plugins.find((plugin) => plugin.manifest.id === id);
  const softwarePlugin = pluginById(softwareId);
  const software =
    softwarePlugin?.softwareSupport === true
      ? {
          plugin: {
            id: softwarePlugin.manifest.id,
            name: softwarePlugin.manifest.name,
            description: softwarePlugin.manifest.description,
            ...(softwarePlugin.icon ? { icon: softwarePlugin.icon } : {}),
          },
          bundled:
            softwarePlugin.bundled === true || softwarePlugin.host === true,
          enabled:
            softwarePlugin.configuredEnabled ??
            softwarePlugin.status === "enabled",
        }
      : undefined;

  let footer: ReactNode = null;
  if (install) {
    footer = (
      <Button
        type="submit"
        form={importFormId}
        variant="primary"
        disabled={busy || picking || !path.trim()}
      >
        {importLabel}
      </Button>
    );
  } else if (
    currentTab === "skills" &&
    current?.enabled &&
    !current.available
  ) {
    footer = (
      <Button
        type="button"
        variant="secondary"
        onClick={() => {
          setOpen(false);
          setTab("plugins");
        }}
      >
        查看插件
      </Button>
    );
  } else if (currentTab === "plugins" && current) {
    if (current.host && current.enabled) {
      footer = (
        <Button
          type="button"
          variant="secondary"
          onClick={() => {
            setOpen(false);
            onOpenHost?.();
          }}
        >
          打开设置
        </Button>
      );
    }
  }

  return (
    <div className="list-page extensions-page">
      <div className="page-title">
        <h2>{t.extensions.installed}</h2>
        <div className="extension-page-actions">
          {canCheckVersions && (
            <Button
              variant="secondary"
              disabled={versionCheck?.state === "checking"}
              onClick={() => void checkVersions()}
            >
              {t.extensions.checkVersions}
            </Button>
          )}
          <Button
            variant="secondary"
            onClick={() => {
              setInstall(true);
              message.dismiss();
              setOpen(true);
            }}
          >
            <PlusIcon className="button-icon" />
            {importLabel}
          </Button>
        </div>
      </div>
      <div className="list-toolbar page-list-toolbar">
        <SlidingTabs
          ariaLabel={t.extensions.kind}
          value={currentTab}
          onChange={(value) => {
            setTab(value);
            setQuery("");
            message.dismiss();
          }}
          items={[
            {
              id: "skills",
              name: t.extensions.skills,
              extra: (
                <span className="sd-tabs-count">{bootstrap.skills.length}</span>
              ),
            },
            {
              id: "plugins",
              name: t.extensions.plugins,
              extra: (
                <span className="sd-tabs-count">
                  {bootstrap.plugins.length}
                </span>
              ),
            },
          ]}
        />
        <SearchField
          aria-label={t.extensions.search}
          placeholder={t.common.search}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      </div>
      <PageListBody key={currentTab} label={t.extensions.kind}>
        <MotionSwitch
          viewKey={currentTab}
          kind="panel"
          className="extensions-list-content"
        >
          {filtered.length ? (
            <ExtensionList>
              {filtered.map((item) => (
                <ExtensionRow
                  key={item.id}
                  name={item.name}
                  meta={item.meta}
                  description={item.description}
                  icon={pluginGlyph(item.icon)}
                  error={item.error}
                  flag={
                    item.enabled && !item.available && item.unavailableReason
                      ? "当前未生效"
                      : ""
                  }
                  enabled={
                    toggling.get(`${currentTab}:${item.id}`) ?? item.enabled
                  }
                  disabled={toggling.has(`${currentTab}:${item.id}`)}
                  onOpen={() => {
                    if (currentTab === "plugins" && item.softwareSupport) {
                      setSoftwareId(item.id);
                      setSoftwareOpen(true);
                      return;
                    }
                    setSelected(item.id);
                    setInstall(false);
                    message.dismiss();
                    setOpen(true);
                  }}
                  onChange={(enabled) => void toggle(item.id, enabled)}
                />
              ))}
            </ExtensionList>
          ) : (
            <EmptyState
              icon={<PluginIcon />}
              title={
                <>
                  {query
                    ? t.extensions.noMatch
                    : currentTab === "skills"
                      ? t.extensions.noSkills
                      : t.extensions.noPlugins}
                </>
              }
            ></EmptyState>
          )}
        </MotionSwitch>
      </PageListBody>
      {software && (
        <SoftwareSupportDialog
          key={software.plugin.id}
          plugin={software.plugin}
          open={softwareOpen}
          enabled={software.enabled}
          onClose={() => setSoftwareOpen(false)}
          onRefresh={reload}
          {...(!software.bundled && {
            onRemove: () => {
              setSoftwareOpen(false);
              setPendingRemove(software.plugin.id);
            },
          })}
        />
      )}
      <Dialog
        open={open}
        compact
        className="extensions-dialog extension-entry-dialog"
        dismissible={!picking}
        onClose={() => setOpen(false)}
        title={install ? importLabel : (current?.name ?? "")}
        titleIcon={
          !install &&
          currentTab === "plugins" &&
          current && (
            <>
              {current.icon && pluginGlyph(current.icon)}
              {!busy && !current.bundled && (
                <PluginActions
                  name={current.name}
                  enabled={current.enabled}
                  onRemove={() => {
                    setOpen(false);
                    setPendingRemove(current.id);
                  }}
                />
              )}
            </>
          )
        }
        footer={footer}
      >
        {install ? (
          <form
            id={importFormId}
            className="form-section"
            onSubmit={(event) => {
              event.preventDefault();
              if (picking || busy || !path.trim()) return;
              void run(() =>
                currentTab === "skills"
                  ? api.installSkill(path.trim())
                  : api.installPlugin(path.trim()),
              ).then((ok) => {
                if (ok) {
                  setPath("");
                  setOpen(false);
                }
              });
            }}
          >
            <div className="extension-import-path">
              <FormField
                label={
                  currentTab === "skills"
                    ? t.extensions.skillsDir
                    : t.extensions.pluginsDir
                }
              >
                <input
                  placeholder={t.extensions.dirHint}
                  value={path}
                  disabled={picking || busy}
                  onChange={(event) => setPath(event.target.value)}
                />
              </FormField>
              {canPickImportDirectory() && (
                <Button
                  type="button"
                  disabled={picking || busy}
                  onClick={() => void browse()}
                >
                  {t.extensions.browseFolder}
                </Button>
              )}
            </div>
            {currentTab === "skills" && (
              <p className="field-help">
                所选目录须包含
                SKILL.md。导入后保存到本机技能目录，可在此启用或停用。
              </p>
            )}
          </form>
        ) : (
          current && (
            <>
              <p>{current.description}</p>
              {currentTab === "skills" ? (
                <section className="page-block">
                  <h3>{t.extensions.commandsHeading}</h3>
                  <pre>{current.detail || t.extensions.nothing}</pre>
                </section>
              ) : current.host ? (
                <p className="muted">随产品提供，不能移除。</p>
              ) : (
                <section className="page-block">
                  <h3>{t.extensions.toolsHeading}</h3>
                  <pre>{current.detail || t.extensions.nothing}</pre>
                </section>
              )}
            </>
          )
        )}
      </Dialog>
      <Dialog
        open={showVersions}
        compact
        className="extensions-dialog"
        title={t.extensions.pluginVersions}
        onClose={() => setShowVersions(false)}
      >
        <MotionSwitch viewKey={versionCheck?.state ?? "checking"} kind="panel">
          {versionCheck?.state === "checking" ? (
            <p role="status">{t.extensions.checkingVersions}</p>
          ) : versionCheck?.state === "failed" ? (
            <p role="alert">{versionCheck.message}</p>
          ) : versionCheck?.state === "complete" &&
            versionCheck.plugins.length ? (
            <ul className="extension-version-list">
              {versionCheck.plugins.map((plugin) => (
                <li key={plugin.id} className="extension-version-row">
                  <div className="extension-glyph">
                    {pluginGlyph(pluginById(plugin.id)?.icon)}
                  </div>
                  <div className="extension-version-description">
                    <strong>{plugin.name}</strong>
                    <p className="muted">
                      {t.extensions.installedVersion(plugin.installedVersion)}
                    </p>
                    <p className="muted">
                      {plugin.error ??
                        (plugin.availableVersion
                          ? t.extensions.availableVersion(
                              plugin.availableVersion,
                            )
                          : t.extensions.noUpdate)}
                    </p>
                  </div>
                  {plugin.releaseUrl && (
                    <a
                      href={plugin.releaseUrl}
                      target="_blank"
                      rel="noreferrer"
                    >
                      {t.extensions.viewRelease}
                    </a>
                  )}
                </li>
              ))}
            </ul>
          ) : (
            <p>{t.extensions.noVersionSource}</p>
          )}
        </MotionSwitch>
      </Dialog>
      <ConfirmDialog
        open={pendingRemove != null}
        title={t.extensions.remove}
        confirmLabel={t.extensions.remove}
        busy={busy}
        onClose={() => setPendingRemove(null)}
        onConfirm={() => {
          const id = pendingRemove;
          if (!id) return;
          void run(() => api.removePlugin(id)).then((ok) => {
            if (ok) setPendingRemove(null);
          });
        }}
      >
        <p>
          {t.extensions.removeNote(
            items.find((item) => item.id === pendingRemove)?.name ?? "",
          )}
        </p>
      </ConfirmDialog>
    </div>
  );
}
