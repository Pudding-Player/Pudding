import { FormField } from "@pudding/ui";
import { Button, Badge, Guide, type GuideStep } from "@pudding/ui";
import { useEffect, useRef, useState } from "react";
import { api } from "../../ipc/api";
import { readError } from "../../session";
import { Toast } from "@pudding/ui/overlay/Toast";
import { ConfirmDialog } from "@pudding/ui/overlay/ConfirmDialog";
import { PlusIcon, TrashIcon } from "@pudding/ui/icons";
import { Select } from "@pudding/ui/controls/Select";
import { MotionSwitch } from "@pudding/ui/controls/MotionSwitch";
import { DisclosureChevron } from "@pudding/ui/controls/DisclosureChevron";
import type { Bootstrap, ModelInfo } from "../../ipc/types";
import {
  MODEL_PRESETS,
  DEFAULT_CONTEXT_WINDOW,
  suggestedContextWindow,
  matchPreset,
  normalizeEndpoint,
  presetById,
  presetLabel,
  type ModelAuthMode,
  type ModelPreset,
} from "../../models/presets";
import "./ModelsPage.css";
import { useT, type Text } from "../../i18n";
import { useLocale, type LocaleId } from "../../appearance/locale";
import { presetName } from "../../models/presets";

const protocols = (t: Text) => [
  { value: "openai-responses", label: "OpenAI Responses" },
  { value: "openai-chat", label: t.models.protocolOpenaiChat },
  { value: "anthropic-messages", label: "Anthropic" },
  { value: "gemini", label: "Google Gemini" },
  { value: "ollama-chat", label: "Ollama" },
];

const authModes = (t: Text) => [
  { value: "auto", label: t.models.authAuto },
  { value: "apiKey", label: t.models.apiKey },
  { value: "bearer", label: "Bearer" },
];

const presetOptions = (locale: LocaleId) =>
  MODEL_PRESETS.map((preset) => ({
    value: preset.id,
    label: presetName(preset, locale),
  }));

type ModelForm = {
  id: string;
  preset: string;
  name: string;
  protocol: string;
  model: string;
  baseUrl: string;
  apiKey: string;
  timeoutMs: number;
  contextWindow: number;
  contextWindowManual: boolean;
  maxOutputTokens: number;
  auth: ModelAuthMode;
  promptCache: boolean;
};

function emptyForm(id = `model-${Date.now()}`): ModelForm {
  return {
    id,
    preset: "",
    name: "",
    protocol: "",
    model: "",
    baseUrl: "",
    apiKey: "",
    timeoutMs: 120000,
    contextWindow: DEFAULT_CONTEXT_WINDOW,
    contextWindowManual: false,
    maxOutputTokens: 8192,
    auth: "auto",
    promptCache: true,
  };
}

function fromPreset(
  preset: ModelPreset,
  locale: LocaleId,
  id = `model-${Date.now()}`,
): ModelForm {
  return {
    id,
    preset: preset.id,
    // 新建/切换预设的默认名按当前语言显示；已存模型名与用户草稿不走这里。
    name: preset.id === "custom" ? "" : presetName(preset, locale),
    protocol: preset.protocol,
    model: "",
    baseUrl: preset.baseUrl,
    apiKey: "",
    timeoutMs: preset.timeoutMs,
    contextWindow:
      preset.id === "ollama" ? preset.contextWindow : DEFAULT_CONTEXT_WINDOW,
    contextWindowManual: false,
    maxOutputTokens: preset.maxOutputTokens,
    auth: preset.auth,
    promptCache: true,
  };
}

function formFor(model?: ModelInfo): ModelForm {
  if (!model) return emptyForm();
  return {
    id: model.id,
    preset: matchPreset(model),
    name: model.name,
    protocol: model.protocol,
    model: model.model,
    baseUrl: model.baseUrl,
    apiKey: model.apiKey ?? "",
    timeoutMs: model.timeoutMs ?? 120000,
    contextWindow: model.contextWindow ?? DEFAULT_CONTEXT_WINDOW,
    contextWindowManual: true,
    maxOutputTokens: model.maxOutputTokens ?? 8192,
    auth: model.auth ?? "auto",
    promptCache: model.promptCache !== false,
  };
}

function contextSuggestion(form: ModelForm, reported: Record<string, number>) {
  const fallback =
    form.preset === "ollama"
      ? presetById("ollama")!.contextWindow
      : DEFAULT_CONTEXT_WINDOW;
  return suggestedContextWindow(form.model, reported, fallback);
}

export function ModelsPage({
  bootstrap,
  reload,
  guideRequested,
  onGuideStart,
  onGuideClose,
}: {
  bootstrap: Bootstrap;
  reload(): Promise<void>;
  guideRequested?: boolean | undefined;
  onGuideStart?: (() => void) | undefined;
  onGuideClose?: ((reason: "complete" | "dismiss") => void) | undefined;
}) {
  const t = useT();
  const locale = useLocale();
  const [selectedId, setSelectedId] = useState(
    () =>
      bootstrap.models.find((model) => model.active)?.id ??
      bootstrap.models[0]?.id ??
      "new",
  );
  const selected = bootstrap.models.find((model) => model.id === selectedId);
  const [form, setForm] = useState<ModelForm>(() => formFor(selected));
  const drafts = useRef(new Map<string, ModelForm>());
  const [catalog, setCatalog] = useState<string[]>([]);
  const [contextWindows, setContextWindows] = useState<Record<string, number>>(
    {},
  );
  const [advanced, setAdvanced] = useState(false);
  const [showKey, setShowKey] = useState(false);
  const [busy, setBusy] = useState(false);
  const [listing, setListing] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [askingDelete, setAskingDelete] = useState(false);
  const [guideOpen, setGuideOpen] = useState(false);
  // 教程只借用表单展示示例，结束后原样恢复用户尚未保存的编辑内容。
  const beforeGuide = useRef<{
    selectedId: string;
    form: ModelForm;
    catalog: string[];
    contextWindows: Record<string, number>;
    advanced: boolean;
    showKey: boolean;
  } | null>(null);
  const creating = selectedId === "new";
  const preset = presetById(form.preset);
  const needsKey = preset?.needsKey !== false;
  const dirty =
    creating ||
    form.apiKey !== (selected?.apiKey ?? "") ||
    (selected != null &&
      (form.name !== selected.name ||
        form.protocol !== selected.protocol ||
        form.model !== selected.model ||
        form.baseUrl !== selected.baseUrl ||
        form.timeoutMs !== (selected.timeoutMs ?? 120000) ||
        form.contextWindow !==
          (selected.contextWindow ?? DEFAULT_CONTEXT_WINDOW) ||
        form.maxOutputTokens !== (selected.maxOutputTokens ?? 8192) ||
        form.auth !== (selected.auth ?? "auto") ||
        form.promptCache !== (selected.promptCache !== false)));
  const resetEditor = (id: string, next: ModelForm) => {
    setSelectedId(id);
    setForm(next);
    setCatalog([]);
    setContextWindows({});
    setAdvanced(false);
    setShowKey(false);
    setError("");
    setNotice("");
  };
  const choose = (id: string) => {
    drafts.current.set(selectedId, form);
    const model = bootstrap.models.find((item) => item.id === id);
    resetEditor(id, drafts.current.get(id) ?? formFor(model));
  };
  const add = () => {
    if (creating) {
      const fresh = formFor();
      drafts.current.set("new", fresh);
      resetEditor("new", fresh);
      return;
    }
    choose("new");
  };
  const startGuide = () => {
    if (guideOpen || busy || listing) return;
    beforeGuide.current = {
      selectedId,
      form,
      catalog,
      contextWindows,
      advanced,
      showKey,
    };
    resetEditor("new", {
      ...emptyForm("tutorial-example"),
      preset: "custom",
      name: t.aiSetup.exampleName,
      protocol: "openai-chat",
      baseUrl: "https://api.example.com/v1",
      apiKey: "sk-tutorial-example",
      model: "example-model",
    });
    setCatalog(["example-model"]);
    setGuideOpen(true);
    onGuideStart?.();
  };
  useEffect(() => {
    if (guideRequested) startGuide();
  }, [guideRequested]);
  const updateForm = (next: (draft: ModelForm) => ModelForm) =>
    setForm((current) => {
      const updated = next(current);
      drafts.current.set(selectedId, updated);
      return updated;
    });
  const applyPreset = (presetId: string) => {
    const next = presetById(presetId);
    setCatalog([]);
    setContextWindows({});
    if (!next) {
      updateForm((draft) => ({ ...emptyForm(draft.id), apiKey: draft.apiKey }));
      return;
    }
    updateForm((draft) => ({
      ...fromPreset(next, locale, draft.id),
      apiKey: draft.apiKey,
    }));
  };
  const change = (
    key: "name" | "protocol" | "model" | "baseUrl" | "apiKey",
    value: string,
  ) =>
    updateForm((draft) => ({
      ...draft,
      [key]: value,
      ...(key === "model" && !draft.contextWindowManual
        ? {
            contextWindow: contextSuggestion(
              { ...draft, model: value },
              contextWindows,
            ),
          }
        : {}),
    }));
  const fetchModels = async () => {
    if (guideOpen) return;
    setListing(true);
    setError("");
    setNotice("");
    try {
      const matched =
        preset != null &&
        normalizeEndpoint(form.baseUrl) === normalizeEndpoint(preset.baseUrl);
      const result = await api.listModels({
        ...(creating ? {} : { id: form.id }),
        protocol: form.protocol,
        baseUrl: form.baseUrl,
        apiKey: form.apiKey,
        auth: form.auth,
        ...(matched && preset.modelsUrl ? { modelsUrl: preset.modelsUrl } : {}),
      });
      const models = result.models.filter(Boolean);
      setCatalog(models);
      const reported = result.contextWindows ?? {};
      setContextWindows(reported);
      if (!models.length) {
        setNotice(t.models.noModels);
        return;
      }
      updateForm((draft) => {
        const model =
          !draft.model || !models.includes(draft.model)
            ? models[0]!
            : draft.model;
        return {
          ...draft,
          model,
          ...(!draft.contextWindowManual
            ? {
                contextWindow: contextSuggestion({ ...draft, model }, reported),
              }
            : {}),
        };
      });
      setNotice(t.models.fetched(models.length));
    } catch (reason) {
      setError(readError(reason));
    } finally {
      setListing(false);
    }
  };
  const save = async (): Promise<boolean> => {
    if (guideOpen) return false;
    if (
      !form.name.trim() ||
      !form.protocol ||
      !form.baseUrl.trim() ||
      !form.model.trim()
    ) {
      setError(t.models.required);
      return false;
    }
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const { contextWindowManual: _manual, ...modelInput } = form;
      await api.saveModel(modelInput);
      await reload();
      setSelectedId(form.id);
      drafts.current.delete(selectedId);
      const saved = { ...form, contextWindowManual: true };
      drafts.current.set(form.id, saved);
      setForm(saved);
      setNotice(t.models.saved);
      return true;
    } catch (reason) {
      setError(readError(reason));
      return false;
    } finally {
      setBusy(false);
    }
  };
  const completeTutorial = async (): Promise<boolean> => {
    setBusy(true);
    try {
      await api.completeAiSetup();
      await reload();
      return true;
    } catch (reason) {
      setError(readError(reason));
      return false;
    } finally {
      setBusy(false);
    }
  };
  const modelOptions = Array.from(
    new Set([form.model, ...catalog].filter(Boolean)),
  ).map((id) => ({ value: id, label: id }));
  const guideSteps: GuideStep[] = [
    {
      id: "provider",
      element: '[data-ai-guide="provider"]',
      title: t.aiSetup.providerTitle,
      description: t.aiSetup.providerText,
      side: "left",
    },
    {
      id: "endpoint",
      element: '[data-ai-guide="endpoint"]',
      title: t.aiSetup.endpointTitle,
      description: t.aiSetup.endpointText,
      side: "left",
    },
    {
      id: "key",
      element: '[data-ai-guide="key"]',
      title: t.aiSetup.keyTitle,
      description: t.aiSetup.keyText,
      side: "left",
    },
    {
      id: "model",
      element: '[data-ai-guide="model"]',
      title: t.aiSetup.modelTitle,
      description: t.aiSetup.modelText,
      side: "left",
    },
    {
      id: "save",
      element: '[data-ai-guide="save"]',
      title: t.aiSetup.saveTitle,
      description: t.aiSetup.saveText,
      side: "top",
      align: "end",
    },
  ];
  return (
    <div className="model-settings">
      <header className="model-page-head" inert={guideOpen}>
        <h2>{t.settings.models}</h2>
        <div className="model-page-actions">
          <Button
            variant="subtle"
            type="button"
            disabled={busy || listing || guideOpen}
            onClick={startGuide}
          >
            {t.aiSetup.guide}
          </Button>
          <Button
            variant="secondary"
            type="button"
            onClick={add}
            disabled={busy}
          >
            <PlusIcon className="button-icon" />
            {t.models.addModel}
          </Button>
        </div>
      </header>
      <div className="model-workspace" inert={guideOpen}>
        <nav className="model-list" aria-label={t.models.configured}>
          {creating && (
            <button
              type="button"
              className="model-item is-active"
              aria-current="true"
              onClick={() => choose("new")}
            >
              <span>
                <strong>{form.name.trim() || t.models.new}</strong>
                <small>{t.models.unsaved}</small>
              </span>
            </button>
          )}
          {bootstrap.models.map((model) => (
            <button
              key={model.id}
              type="button"
              className={`model-item${model.id === selectedId ? " is-active" : ""}`}
              aria-current={model.id === selectedId ? "true" : undefined}
              onClick={() => choose(model.id)}
            >
              <span>
                <strong>{model.name}</strong>
                <small>
                  {presetLabel(model, locale)}
                  {model.model ? ` · ${model.model}` : ""}
                </small>
              </span>
              {model.active && <Badge active>{t.models.default}</Badge>}
            </button>
          ))}
          {!bootstrap.models.length && !creating && (
            <p className="model-list-empty">{t.models.noModelsYet}</p>
          )}
        </nav>
        <MotionSwitch
          viewKey={selectedId}
          kind="panel"
          className="model-editor"
        >
          <form
            className="model-form"
            inert={guideOpen}
            noValidate={guideOpen}
            onSubmit={(event) => {
              event.preventDefault();
              if (!guideOpen) void save();
            }}
          >
            <div className="model-form-scroll" data-select-boundary="true">
              <header className="model-form-head">
                <h3>
                  {guideOpen
                    ? t.aiSetup.exampleName
                    : creating
                      ? t.models.addModel
                      : (selected?.name ?? t.settings.models)}
                </h3>
                {dirty && !guideOpen && <Badge>{t.models.unsaved}</Badge>}
                {selected?.active && (
                  <Badge active>{t.models.defaultModel}</Badge>
                )}
              </header>
              {error && (
                <Toast message={error} onDismiss={() => setError("")} />
              )}
              {notice && (
                <Toast message={notice} onDismiss={() => setNotice("")} />
              )}
              <section className="form-section">
                <div className="model-guide-fields" data-ai-guide="provider">
                  <FormField label={<>{t.models.provider}</>}>
                    <Select
                      label={t.models.provider}
                      placeholder={t.models.pickProvider}
                      value={form.preset}
                      options={presetOptions(locale)}
                      onChange={applyPreset}
                    />
                  </FormField>
                  {(preset?.platformUrl || preset?.keyUrl) && (
                    <div className="model-provider-links">
                      {preset?.platformUrl && (
                        <a
                          className="model-provider-link"
                          href={preset.platformUrl}
                          target="_blank"
                          rel="noreferrer"
                        >
                          {t.models.developerPlatform}
                        </a>
                      )}
                      {preset?.keyUrl && (
                        <a
                          className="model-provider-link"
                          href={preset.keyUrl}
                          target="_blank"
                          rel="noreferrer"
                        >
                          {t.models.getKey}
                        </a>
                      )}
                    </div>
                  )}
                  <FormField label={<>{t.models.nameLabel}</>}>
                    <input
                      required
                      value={form.name}
                      placeholder={t.models.providerExample}
                      onChange={(event) => change("name", event.target.value)}
                    />
                  </FormField>
                </div>
                <div className="model-guide-fields" data-ai-guide="endpoint">
                  <FormField label={<>{t.models.protocol}</>}>
                    <Select
                      label={t.models.protocol}
                      placeholder={t.models.pickProtocol}
                      value={form.protocol}
                      options={protocols(t)}
                      onChange={(value) => change("protocol", value)}
                    />
                  </FormField>
                  <FormField label={<>{t.models.apiAddr}</>}>
                    <input
                      type="url"
                      required
                      placeholder="https://api.example.com/v1"
                      value={form.baseUrl}
                      onChange={(event) =>
                        change("baseUrl", event.target.value)
                      }
                    />
                  </FormField>
                </div>
                {needsKey && (
                  <FormField label={<>API Key</>} data-ai-guide="key">
                    <div className="key-field">
                      <input
                        type={showKey ? "text" : "password"}
                        autoComplete="off"
                        aria-label={t.models.apiKey}
                        required={creating}
                        placeholder={
                          selected
                            ? t.models.apiKeyKeep
                            : t.models.keyPlaceholderNew
                        }
                        value={form.apiKey}
                        onChange={(event) =>
                          change("apiKey", event.target.value)
                        }
                      />
                      <button
                        type="button"
                        className="key-reveal"
                        aria-label={
                          showKey ? t.models.hideKey : t.models.showKey
                        }
                        aria-pressed={showKey}
                        onClick={() => setShowKey((shown) => !shown)}
                      >
                        {showKey ? (
                          <svg viewBox="0 0 24 24" aria-hidden="true">
                            <path
                              d="M12 5C5.5 5 1.7 11.2 1.6 11.5a1 1 0 0 0 0 .9C1.7 12.8 5.5 19 12 19s10.3-6.2 10.4-6.6a1 1 0 0 0 0-.9C22.3 11.2 18.5 5 12 5Zm0 11.5A4.5 4.5 0 1 1 16.5 12 4.5 4.5 0 0 1 12 16.5Z"
                              fill="currentColor"
                            />
                            <circle
                              cx="12"
                              cy="12"
                              r="2.6"
                              fill="currentColor"
                            />
                          </svg>
                        ) : (
                          <svg viewBox="0 0 24 24" aria-hidden="true">
                            <path
                              d="M12 5C5.5 5 1.7 11.2 1.6 11.5a1 1 0 0 0 0 .9l1.8-.9C4.7 9.9 7.8 7 12 7s7.3 2.9 8.6 4.5c-.4.5-1.2 1.5-2.4 2.4l1.3 1.5c1.8-1.4 2.8-3.1 2.9-3.4a1 1 0 0 0 0-.9C22.3 11.2 18.5 5 12 5Z"
                              fill="currentColor"
                            />
                            <path
                              d="M4.3 3 3 4.3l16.7 16.7 1.3-1.3Z"
                              fill="currentColor"
                            />
                            <path
                              d="M8.1 9.3A4.4 4.4 0 0 0 12 16.4c1.2 0 2.3-.5 3.1-1.2l-1.4-1.4A2.5 2.5 0 0 1 9.5 10.7Z"
                              fill="currentColor"
                            />
                          </svg>
                        )}
                      </button>
                    </div>
                  </FormField>
                )}
                <div className="model-field" data-ai-guide="model">
                  <span>{t.models.modelLabel}</span>
                  <div className="model-pick">
                    {catalog.length ? (
                      <Select
                        label={t.models.modelLabel}
                        placeholder={t.models.pickModel}
                        value={form.model}
                        options={modelOptions}
                        onChange={(value) => change("model", value)}
                      />
                    ) : (
                      <input
                        required
                        aria-label={t.models.modelLabel}
                        placeholder={preset?.model || t.models.name}
                        value={form.model}
                        onChange={(event) =>
                          change("model", event.target.value)
                        }
                      />
                    )}
                    <Button
                      type="button"
                      variant="secondary"
                      disabled={
                        listing ||
                        busy ||
                        !form.protocol ||
                        !form.baseUrl.trim()
                      }
                      onClick={() => void fetchModels()}
                    >
                      {listing ? t.models.fetching : t.models.fetchModels}
                    </Button>
                  </div>
                </div>
              </section>
              <section className="form-section model-advanced">
                <button
                  type="button"
                  className="model-advanced-toggle"
                  aria-expanded={advanced}
                  onClick={() => setAdvanced((open) => !open)}
                >
                  <DisclosureChevron expanded={advanced} />
                  {t.models.advanced}
                </button>
                <div
                  className={`model-advanced-body${advanced ? "" : " is-collapsed"}`}
                  inert={!advanced}
                >
                  <div className="model-advanced-inner">
                    <h4>{t.models.connection}</h4>
                    {(form.protocol === "anthropic-messages" ||
                      form.protocol === "gemini") && (
                      <>
                        <Select
                          label={t.models.auth}
                          value={form.auth}
                          options={authModes(t)}
                          onChange={(value) =>
                            updateForm((draft) => ({
                              ...draft,
                              auth: value as ModelForm["auth"],
                            }))
                          }
                        />
                      </>
                    )}
                    <FormField label={<>{t.models.timeoutLabel}</>}>
                      <input
                        type="number"
                        min={1}
                        max={600}
                        required
                        value={form.timeoutMs / 1000}
                        onChange={(event) =>
                          updateForm((draft) => ({
                            ...draft,
                            timeoutMs: Number(event.target.value) * 1000,
                          }))
                        }
                      />
                    </FormField>
                    <h4>{t.models.window}</h4>
                    <div className="form-grid">
                      <FormField label={<>{t.models.contextLabel}</>}>
                        <input
                          type="number"
                          min={8192}
                          max={2000000}
                          required
                          value={form.contextWindow}
                          onChange={(event) =>
                            updateForm((draft) => ({
                              ...draft,
                              contextWindow: Number(event.target.value),
                              contextWindowManual: true,
                            }))
                          }
                        />
                      </FormField>
                      <FormField label={<>{t.models.maxOutputLabel}</>}>
                        <input
                          type="number"
                          min={256}
                          max={128000}
                          required
                          value={form.maxOutputTokens}
                          onChange={(event) =>
                            updateForm((draft) => ({
                              ...draft,
                              maxOutputTokens: Number(event.target.value),
                            }))
                          }
                        />
                      </FormField>
                    </div>
                  </div>
                </div>
              </section>
            </div>
            <footer className="detail-actions" data-ai-guide="save">
              {selected && !selected.active && (
                <Button
                  type="button"
                  variant="secondary"
                  disabled={busy}
                  onClick={() => {
                    setBusy(true);
                    void api
                      .useModel(selected.id)
                      .then(reload)
                      .catch((reason) => setError(readError(reason)))
                      .finally(() => setBusy(false));
                  }}
                >
                  {t.models.setDefaultModel}
                </Button>
              )}
              {selected && (
                <Button
                  type="button"
                  variant="secondary"
                  disabled={busy}
                  onClick={() => setAskingDelete(true)}
                >
                  <TrashIcon className="button-icon" />
                  {t.models.deleteConfig}
                </Button>
              )}
              <Button variant="primary" disabled={busy}>
                {busy ? t.models.saving : t.common.save}
              </Button>
            </footer>
          </form>
        </MotionSwitch>
      </div>
      <ConfirmDialog
        open={askingDelete}
        title={t.models.delete}
        confirmLabel={t.models.delete}
        busy={busy}
        onClose={() => setAskingDelete(false)}
        onConfirm={() => {
          if (!selected) return;
          setBusy(true);
          void api
            .deleteModel(selected.id)
            .then(async (result) => {
              drafts.current.delete(selected.id);
              await reload();
              const next =
                bootstrap.models.find(
                  (model) =>
                    model.id === result.activeModel && model.id !== selected.id,
                ) ?? bootstrap.models.find((model) => model.id !== selected.id);
              resetEditor(next?.id ?? "new", formFor(next));
              setAskingDelete(false);
              setNotice(t.models.deleted);
            })
            .catch((reason) => setError(readError(reason)))
            .finally(() => setBusy(false));
        }}
      >
        <p>{t.models.deleteConfigConfirm(selected?.name ?? "")}</p>
        <p>
          {bootstrap.models.some((model) => model.id !== selected?.id)
            ? t.models.deleteFallbackNote
            : t.models.deleteLastNote}
        </p>
      </ConfirmDialog>
      <Guide
        dismissible={false}
        open={guideOpen}
        steps={guideSteps}
        nextDisabled={busy}
        onNext={(_step, index) =>
          index === guideSteps.length - 1 ? completeTutorial() : true
        }
        labels={{
          previous: t.aiSetup.previous,
          next: t.aiSetup.next,
          done: t.aiSetup.done,
        }}
        onClose={(reason) => {
          setGuideOpen(false);
          const previous = beforeGuide.current;
          if (previous) {
            resetEditor(previous.selectedId, previous.form);
            setCatalog(previous.catalog);
            setContextWindows(previous.contextWindows);
            setAdvanced(previous.advanced);
            setShowKey(previous.showKey);
            beforeGuide.current = null;
          }
          onGuideClose?.(reason);
        }}
      />
    </div>
  );
}
