import type { ButtonHTMLAttributes } from "react";
import { LiquidFill } from "./LiquidFill";

export type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "runtime" | "subtle";
};

/** 沿用产品的四种操作按钮，保留原生表单提交语义。 */
export function Button({
  variant = "secondary",
  className,
  children,
  ...props
}: ButtonProps) {
  const primary = variant === "primary";
  return (
    <button
      {...props}
      className={[`${variant}-action`, className].filter(Boolean).join(" ")}
      data-liquid-control={primary ? "" : undefined}
    >
      {primary && <LiquidFill interactive={!props.disabled} />}
      {children}
    </button>
  );
}

export function IconButton({
  className,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      {...props}
      className={["icon-button", className].filter(Boolean).join(" ")}
    />
  );
}
