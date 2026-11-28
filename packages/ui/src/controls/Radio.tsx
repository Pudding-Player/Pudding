import type { InputHTMLAttributes } from "react";
import { LiquidFill } from "../LiquidFill";
import "./Radio.css";

/** Retains native radio grouping, keyboard interaction and form values. */
export function Radio({
  className,
  ...props
}: Omit<InputHTMLAttributes<HTMLInputElement>, "type">) {
  return (
    <span className={["app-radio", className].filter(Boolean).join(" ")}>
      <input {...props} type="radio" />
      <span className="app-radio-disc" data-liquid-surface="" aria-hidden="true">
        <LiquidFill interactive={false} />
      </span>
    </span>
  );
}
