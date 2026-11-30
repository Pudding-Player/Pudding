import { useLayoutEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { Button, IconButton } from "@pudding/ui";
import { CloseIcon } from "@pudding/ui/icons";
import { usePresence } from "@pudding/ui/motion";
import "./UpdateReadyNotice.css";

/** 完成提示位于内容区下角，不占用设置导航；不获取焦点或锁住页面。 */
export function UpdateReadyNotice({
  open,
  message,
  action,
  dismiss,
  busy,
  onAction,
  onDismiss,
}: {
  open: boolean;
  message: string;
  action: string;
  dismiss: string;
  busy: boolean;
  onAction(): void;
  onDismiss(): void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const lastMessage = useRef(message);
  if (open) lastMessage.current = message;
  const present = usePresence(open, host, {
    y: 6,
    scale: 0.985,
    duration: 240,
  });
  useLayoutEffect(() => {
    const node = host.current;
    if (!node || !present) return;
    node.showPopover();
    return () => {
      if (node.matches(":popover-open")) node.hidePopover();
    };
  }, [present]);
  if (!present) return null;
  return createPortal(
    <div
      ref={host}
      popover="manual"
      className="update-ready-notice"
      role="status"
      aria-live="polite"
      inert={!open}
    >
      <span>{open ? message : lastMessage.current}</span>
      <Button variant="primary" disabled={busy || !open} onClick={onAction}>
        {action}
      </Button>
      <IconButton
        aria-label={dismiss}
        title={dismiss}
        disabled={busy || !open}
        onClick={onDismiss}
      >
        <CloseIcon />
      </IconButton>
    </div>,
    document.body,
  );
}
