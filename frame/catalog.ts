import type { Entry } from "loom-frame";
import { catalog as uiCatalog } from "../packages/ui/preview/catalog.ts";

export const catalog: Entry[] = [
  ...uiCatalog.map((entry) => ({
    ...entry,
    source: "packages/ui/" + entry.source,
  })),
  {
    id: "pudding:context-meter",
    name: "ContextMeter",
    label: "上下文用量",
    kind: "basic",
    group: "消息",
    source: "web/src/components/chat/ContextMeter.tsx",
    package: "",
    description: "主程序的模型上下文用量。",
    props: { used: 110400, window: 128000, cacheHit: 96000 },
    fields: ["used", "window", "cacheHit"].map((key) => ({
      key,
      label: key,
      kind: "number",
      min: 0,
    })),
  },
];
