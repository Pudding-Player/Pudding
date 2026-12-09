import { ProductUiProvider } from "./appearance/UiProvider";
import { Component, StrictMode, type ErrorInfo, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { ContextMenu } from "./components/shell/ContextMenu";
import { DesktopReady } from "./components/shell/DesktopReady";
import { WindowResizeHandles } from "./components/shell/TitleBar";
import { framelessWindow } from "./ipc/api";
import { initAnalytics } from "./app/analytics";
import { LanAccess } from "./app/LanAccess";
import { isLanPage } from "./ipc/lan";
import { installTouchViewport } from "./appearance/touch-viewport";
import {
  Button,
  EmptyState,
  MessageProvider,
  useErrorMessage,
} from "@pudding/ui";
import { AlertIcon } from "@pudding/ui/icons";
import "@pudding/ui/styles.css";
import "@pudding/ui/motion.css";
import "./appearance/touch-viewport.css";

installTouchViewport();
if (!isLanPage()) initAnalytics();

function RenderFailure({ error }: { error: Error }) {
  useErrorMessage(error.message);
  return (
    <main className="fatal-error">
      <EmptyState icon={<AlertIcon />} title="界面载入失败">
        <Button variant="primary" onClick={() => window.location.reload()}>
          重试
        </Button>
      </EmptyState>
    </main>
  );
}

class ErrorBoundary extends Component<
  { children: ReactNode },
  { error?: Error }
> {
  public override state: { error?: Error } = {};

  public static getDerivedStateFromError(error: Error) {
    return { error };
  }

  public override componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Pudding render failed", error, info);
  }

  public override render() {
    if (this.state.error) {
      return <RenderFailure error={this.state.error} />;
    }
    return this.props.children;
  }
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ProductUiProvider>
      <MessageProvider>
        {framelessWindow() && <WindowResizeHandles />}
        <ErrorBoundary>
          {isLanPage() ? (
            <LanAccess>
              <App />
            </LanAccess>
          ) : (
            <App />
          )}
        </ErrorBoundary>
        <ContextMenu />
        <DesktopReady />
      </MessageProvider>
    </ProductUiProvider>
  </StrictMode>,
);
