import type { LibraryRenderer } from "loom-frame";
import { renderer as uiRenderer } from "../packages/ui/preview/renderer";
import { ContextMeter } from "../web/src/components/chat/ContextMeter";

export const renderer: LibraryRenderer = {
  ...uiRenderer,
  render: (args) =>
    args.entry.id === "pudding:context-meter" ? (
      <ContextMeter
        used={Number(args.props.used)}
        window={Number(args.props.window)}
        cacheHit={Number(args.props.cacheHit)}
      />
    ) : (
      uiRenderer.render(args)
    ),
};
