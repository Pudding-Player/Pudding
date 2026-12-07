import { Button } from "@pudding/ui";
import { useEffect, useState, useRef } from "react";
import { api } from "../../ipc/api";
import { Dialog } from "@pudding/ui/overlay/Dialog";
import { TextField } from "@pudding/ui/controls/TextField";
import { useT } from "../../i18n";
import { useMessage } from "@pudding/ui/overlay/Message";
import { readError } from "../../session";

export function ConfigEditor({
  path,
  open,
  onClose,
  onSaved,
  onPath,
}: {
  path: string;
  open: boolean;
  onClose(): void;
  onSaved(): Promise<void>;
  onPath?(path: string): void;
}) {
  const t = useT();
  const [filePath, setFilePath] = useState(path);
  const [content, setContent] = useState("");
  const message = useMessage();
  const pathChanged = useRef(onPath);
  pathChanged.current = onPath;
  const [loaded, setLoaded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [showSaving, setShowSaving] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!saving) return;
    const timer = window.setTimeout(() => setShowSaving(true), 160);
    return () => window.clearTimeout(timer);
  }, [saving]);

  useEffect(() => {
    if (!open) return;
    let current = true;
    message.dismiss();
    setLoaded(false);
    void api
      .configRead()
      .then((result) => {
        if (!current) return;
        setContent(result.content);
        setFilePath(result.path);
        if (result.path) pathChanged.current?.(result.path);
        setLoaded(true);
      })
      .catch((error: unknown) => {
        if (!current) return;
        message.error(readError(error), {
          label: t.common.retry,
          onAction: () => setAttempt((value) => value + 1),
        });
      });
    return () => {
      current = false;
      message.dismiss();
    };
  }, [open, attempt, message, t.common.retry]);

  const save = async () => {
    if (saving || !loaded) return;
    setSaving(true);
    message.dismiss();
    try {
      await api.configWrite(content);
      await onSaved();
      onClose();
    } catch (error) {
      message.error(
        error instanceof Error ? error.message : t.configEditor.saveFailed,
      );
    } finally {
      setSaving(false);
      setShowSaving(false);
    }
  };

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={t.configEditor.editConfig}
      subtitle={filePath || path}
      footer={
        <>
          <Button type="button" variant="subtle" onClick={onClose}>
            {t.common.cancel}
          </Button>
          <Button
            type="button"
            variant="primary"
            disabled={showSaving || !loaded}
            aria-busy={saving || undefined}
            onClick={() => void save()}
          >
            {showSaving ? t.configEditor.saving : t.common.save}
          </Button>
        </>
      }
    >
      <TextField
        multiline
        aria-label={t.configEditor.fileContent}
        spellCheck={false}
        value={loaded ? content : ""}
        readOnly={!loaded || saving}
        onChange={(event) => setContent(event.target.value)}
      />
    </Dialog>
  );
}
