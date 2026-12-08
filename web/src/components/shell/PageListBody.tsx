import type { ReactNode } from "react";
import { ScrollArea } from "@pudding/ui";
import "./page-list.css";

export function PageListBody({
  label,
  className,
  children,
}: {
  label: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <ScrollArea
      className="list-page-scroll"
      viewportClassName="list-page-viewport"
      role="region"
      aria-label={label}
    >
      <div className={["list-page-body", className].filter(Boolean).join(" ")}>
        {children}
      </div>
    </ScrollArea>
  );
}
