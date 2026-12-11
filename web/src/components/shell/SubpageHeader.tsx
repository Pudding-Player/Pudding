import { IconButton } from "@pudding/ui";
import { ChevronIcon } from "@pudding/ui/icons";
import type { ReactNode } from "react";
import { useT } from "../../i18n";
import "./SubpageHeader.css";

/** 子页返回安置于正文标题行。 */
export function SubpageHeader({
  title,
  onBack,
  actions,
}: {
  title: string;
  onBack(): void;
  actions?: ReactNode;
}) {
  const t = useT();
  return (
    <header className="page-title subpage-header">
      <div className="subpage-heading">
        <IconButton
          type="button"
          className="subpage-back"
          title={t.titlebar.back}
          aria-label={t.titlebar.back}
          onClick={onBack}
        >
          <ChevronIcon className="button-icon" />
        </IconButton>
        <h2>{title}</h2>
      </div>
      {actions}
    </header>
  );
}
