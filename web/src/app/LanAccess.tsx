import { Button, EmptyState } from "@pudding/ui";
import { BrandIcon } from "@pudding/ui/icons";
import { useEffect, useState, type ReactNode } from "react";
import { useT } from "../i18n";
import { lanSessionEnded, readLanAccess } from "../ipc/lan";
import "./LanAccess.css";

/** 网页先建立浏览器会话，之后才挂载会读取应用数据的界面。 */
export function LanAccess({ children }: { children: ReactNode }) {
  const t = useT();
  const [access, setAccess] = useState<
    Awaited<ReturnType<typeof readLanAccess>> | "loading"
  >("loading");
  const [attempt, retry] = useState(0);

  useEffect(() => {
    const expired = () => setAccess("expired");
    const linked = () => {
      if (!new URLSearchParams(location.hash.slice(1)).has("access")) return;
      setAccess("loading");
      retry((value) => value + 1);
    };
    window.addEventListener(lanSessionEnded, expired);
    window.addEventListener("hashchange", linked);
    return () => {
      window.removeEventListener(lanSessionEnded, expired);
      window.removeEventListener("hashchange", linked);
    };
  }, []);

  useEffect(() => {
    const abort = new AbortController();
    let current = true;
    const timer = window.setTimeout(() => abort.abort(), 8000);
    void readLanAccess(abort.signal).then((result) => {
      if (current) setAccess(result);
      window.clearTimeout(timer);
    });
    return () => {
      current = false;
      window.clearTimeout(timer);
      abort.abort();
    };
  }, [attempt]);

  if (access === "ready") return children;
  return (
    <main className="lan-access" aria-live="polite">
      <EmptyState
        icon={<BrandIcon />}
        title={access === "loading" ? t.common.loading : t.lan.accessTitle}
        description={
          access === "expired"
            ? t.lan.expired
            : access === "offline"
              ? t.lan.offline
              : access === "link"
                ? t.lan.accessHint
                : undefined
        }
      >
        {access === "offline" && (
          <Button
            variant="primary"
            onClick={() => {
              setAccess("loading");
              retry((value) => value + 1);
            }}
          >
            {t.common.retry}
          </Button>
        )}
      </EmptyState>
    </main>
  );
}
