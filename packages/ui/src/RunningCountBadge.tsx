import type { HTMLAttributes } from "react";
import { LiquidFill } from "./LiquidFill";
import "./running-count-badge.css";

/** Shows the count beside the running tasks navigation item. */
export function RunningCountBadge({
  className,
  children,
  ...props
}: HTMLAttributes<HTMLSpanElement>) {
  return (
    <span
      {...props}
      className={["app-nav-badge", className].filter(Boolean).join(" ")}
      data-liquid-surface=""
    >
      <LiquidFill interactive={false} />
      {children}
    </span>
  );
}
