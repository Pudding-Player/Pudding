import type { ButtonHTMLAttributes } from "react";
import { LiquidFill } from "../LiquidFill";
import "./ComposerAction.css";

/** The composer uses the same circular action for sending and interrupting a run. */
export function ComposerAction({
  className,
  children,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type="button"
      {...props}
      className={["send-action", className].filter(Boolean).join(" ")}
      data-liquid-control=""
    >
      <LiquidFill interactive={!props.disabled} />
      {children}
    </button>
  );
}
