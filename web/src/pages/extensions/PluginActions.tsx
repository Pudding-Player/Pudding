import { useState } from "react";
import { ScheduleMenu } from "@pudding/ui";
import { TrashIcon } from "@pudding/ui/icons";
import { useT } from "../../i18n";

export function PluginActions({
  name,
  enabled,
  onRemove,
}: {
  name: string;
  enabled: boolean;
  onRemove(): void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  return (
    <div className="plugin-actions">
      <ScheduleMenu
        open={open}
        label={t.taskCard.moreActions(name)}
        point={null}
        onToggle={() => setOpen(!open)}
        onClose={() => setOpen(false)}
      >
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
      </ScheduleMenu>
    </div>
  );
}
