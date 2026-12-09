import { Guide, type GuideStep } from "@pudding/ui/overlay/Guide";
import { useMessage } from "@pudding/ui/overlay/Message";
import { useT } from "../i18n";
import { api } from "../ipc/api";
import { readError } from "../session";

export function usageGuideKey(configPath: string) {
  return `pudding-usage-guide:${configPath}`;
}

export function UsageGuide({
  open,
  interactiveSidebar,
  swipeSidebar = false,
  revealSidebar,
  onClose,
}: {
  open: boolean;
  interactiveSidebar: boolean;
  swipeSidebar?: boolean;
  revealSidebar(): Promise<void>;
  onClose(reason: "complete" | "dismiss"): void;
}) {
  const t = useT();
  const message = useMessage();
  const side = swipeSidebar ? ("bottom" as const) : ("right" as const);
  const steps: GuideStep[] = [
    {
      id: "sidebar",
      element: '[data-usage-guide="sidebar"]',
      title: t.usageGuide.sidebar,
      description: swipeSidebar
        ? t.usageGuide.sidebarSwipeText
        : t.usageGuide.sidebarText,
      interactive: interactiveSidebar,
      side,
    },
    {
      id: "tasks",
      element: '[data-usage-guide="tasks"]',
      title: t.nav.tasks,
      description: t.usageGuide.tasksText,
      side,
    },
    {
      id: "schedules",
      element: '[data-usage-guide="schedules"]',
      title: t.nav.schedules,
      description: t.usageGuide.schedulesText,
      side,
    },
    {
      id: "extensions",
      element: '[data-usage-guide="extensions"]',
      title: t.usageGuide.extensions,
      description: t.usageGuide.extensionsText,
      side,
    },
    {
      id: "settings",
      element: '[data-usage-guide="settings"]',
      title: t.account.settings,
      description: t.usageGuide.settingsText,
      side: swipeSidebar ? "top" : "right",
      align: swipeSidebar ? "start" : "end",
    },
  ];
  return (
    <Guide
      open={open}
      steps={steps}
      onNext={async (step) => {
        if (step.id === "sidebar") await revealSidebar();
        if (step.id === "settings") {
          try {
            await api.completeUsageGuide();
          } catch (reason) {
            message.error(readError(reason));
            return false;
          }
        }
        return true;
      }}
      labels={{
        previous: t.aiSetup.previous,
        next: t.aiSetup.next,
        done: t.usageGuide.done,
        dismiss: t.usageGuide.dismiss,
      }}
      onClose={onClose}
    />
  );
}
