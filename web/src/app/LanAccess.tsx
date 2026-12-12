import { Button, EmptyState } from "@pudding/ui";
import { BrandIcon } from "@pudding/ui/icons";
import { useT } from "../i18n";
import "./LanAccess.css";

/** 局域网页面直接挂载应用，仅在首次连接失败时提供重试。 */
export function LanAccess({ onRetry }: { onRetry(): void }) {
  const t = useT();
  return (
    <main className="lan-access" aria-live="polite">
      <EmptyState
        icon={<BrandIcon />}
        title={t.lan.accessTitle}
        description={t.lan.offline}
      >
        <Button variant="primary" onClick={onRetry}>
          {t.common.retry}
        </Button>
      </EmptyState>
    </main>
  );
}
