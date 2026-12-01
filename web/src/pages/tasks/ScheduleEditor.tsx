import { useCallback } from "react";
import { ScheduleEditor as ScheduleEditorView } from "@pudding/ui/scheduling/ScheduleEditor";
import type { ScheduleAction as EditorAction } from "@pudding/ui/scheduling/types";
import {
  scheduler,
  type Schedule,
  type ScheduleAction,
  type ScheduleBinding,
} from "../../ipc/scheduler";
import type { TaskSummary } from "../../ipc/types";

/** 调度服务与组件库之间的适配，组件库只处理文案、时间与任务编排。 */
function editorAction(action: ScheduleAction): EditorAction<ScheduleBinding> {
  if (!action.binding && action.publishedRevision === undefined) {
    throw new Error(`「${action.title}」缺少可执行的任务版本`);
  }
  return {
    ...action,
    binding: action.binding ?? {
      kind: "shortcut",
      shortcutId: action.id,
      expectedPublishedRevision: action.publishedRevision!,
    },
  };
}

export function ScheduleEditor({
  open,
  schedule,
  initialTask,
  onClose,
  onSaved,
  enable,
}: {
  open: boolean;
  schedule: Schedule | null;
  initialTask?: TaskSummary | undefined;
  onClose(): void;
  onSaved(): Promise<void>;
  enable(): Promise<void>;
}) {
  const loadActions = useCallback(
    async (
      query: string,
      offset: number,
      category: "shortcuts" | "defaults",
    ) => {
      const result = await scheduler.actions(query, offset, category);
      return {
        ...result,
        items: result.items
          .filter((action) => action.available)
          .map(editorAction),
      };
    },
    [],
  );
  const initialAction = initialTask?.publishedRevision
    ? editorAction({
        id: initialTask.id,
        title: initialTask.name,
        content: initialTask.description,
        publishedRevision: initialTask.publishedRevision,
        available: true,
      })
    : undefined;
  return (
    <ScheduleEditorView
      open={open}
      schedule={schedule}
      initialAction={initialAction}
      onClose={onClose}
      loadActions={loadActions}
      onSave={async (value) => {
        await scheduler.preview(value);
        await enable();
        const result = schedule
          ? await scheduler.update(schedule, value)
          : await scheduler.create(value);
        if (result.registration !== "verified" || result.error) {
          throw new Error(result.error || "定时任务注册尚未完成，请核对后重试");
        }
        await onSaved();
      }}
    />
  );
}
