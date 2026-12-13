import type { TaskInfo, TaskSummary } from "../../ipc/types";
import { isRunning } from "../../session";
export function taskRun(task: TaskSummary, runs: TaskInfo[]) {
  const related = runs.filter(
    (run) =>
      (run.source?.kind === "savedWorkflow" ||
        run.source?.kind === "boundWorkflow") &&
      run.source.workflowId === task.id,
  );
  return (
    related.find(isRunning) ??
    related.find((run) => run.id === task.lastRunId) ??
    related[0]
  );
}
export function taskError(error?: string) {
  if (!error) return "";
  return /bridge|接口|methodId|catalogVersion|程序集|schema/i.test(error)
    ? "操作未完成，请核对任务设置和运行记录。"
    : error;
}
