import { Guide, type GuideStep } from "@pudding/ui/overlay/Guide";
import { useT } from "../i18n";

export function usageGuideKey(configPath: string) {
  return `pudding-usage-guide:${configPath}`;
}

export function UsageGuide({
  open,
  interactiveSidebar,
  revealSidebar,
  onClose,
}: {
  open: boolean;
  interactiveSidebar: boolean;
  revealSidebar(): Promise<void>;
  onClose(reason: "complete" | "dismiss"): void;
}) {
  const t = useT();
  const steps: GuideStep[] = [
    {
      id: "sidebar",
      element: '[data-usage-guide="sidebar"]',
      title: t.usageGuide.sidebar,
      description: t.usageGuide.sidebarText,
      interactive: interactiveSidebar,
    },
    {
      id: "tasks",
      element: '[data-usage-guide="tasks"]',
      title: t.nav.tasks,
      description: t.usageGuide.tasksText,
      side: "right",
    },
    {
      id: "schedules",
      element: '[data-usage-guide="schedules"]',
      title: t.nav.schedules,
      description: t.usageGuide.schedulesText,
      side: "right",
    },
    {
      id: "extensions",
      element: '[data-usage-guide="extensions"]',
      title: t.usageGuide.extensions,
      description: t.usageGuide.extensionsText,
      side: "right",
    },
    {
      id: "settings",
      element: '[data-usage-guide="settings"]',
      title: t.account.settings,
      description: t.usageGuide.settingsText,
      side: "right",
      align: "end",
    },
  ];
  return (
    <Guide
      open={open}
      steps={steps}
      onNext={async (step) => {
        if (step.id === "sidebar") await revealSidebar();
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
