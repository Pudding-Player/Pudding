import type { ShortcutBinding } from "../../ipc/types";

/** 卡片展示绑定的目标名称，按顿号或逗号拆分并去重。 */
export function taskTargets(
  binding: ShortcutBinding | null | undefined,
): string[] {
  if (!binding) return [];
  const names = binding.targetName.split(/[、，,]/u);
  return [...new Set(names.map((name) => name.trim()).filter(Boolean))];
}

/** 「执行内容」有序列表：按公开绑定的步骤顺序，不做猜测。 */
export function taskPlan(
  binding: ShortcutBinding | null | undefined,
): string[] {
  if (!binding) return [];
  if (binding.steps?.length) {
    return binding.steps.map((step) =>
      step.waitSeconds != null
        ? `等待 ${step.waitSeconds} 秒`
        : step.title || binding.targetName,
    );
  }
  return [binding.targetName];
}
