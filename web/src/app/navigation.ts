import { useCallback, useReducer } from "react";
import type { Page } from "../App";

type Destination = {
  page: Page;
  conversationId?: string | undefined;
  extensionsTab: "skills" | "plugins";
};

type History = {
  entries: Destination[];
  index: number;
};

type Action =
  | { type: "visit"; destination: Partial<Destination>; replace: boolean }
  | { type: "step"; offset: -1 | 1 }
  | { type: "exitSettings" }
  | { type: "delete"; conversationId: string };

const initial: History = {
  entries: [{ page: "chat", extensionsTab: "skills" }],
  index: 0,
};

const settingsPages = new Set<Page>([
  "settings",
  "models",
  "bridge",
  "sponsor",
  "about",
]);

export function isSettingsPage(page: Page) {
  return settingsPages.has(page);
}

function sameDestination(a: Destination, b: Destination) {
  return (
    a.page === b.page &&
    a.conversationId === b.conversationId &&
    a.extensionsTab === b.extensionsTab
  );
}

function reduce(history: History, action: Action): History {
  const { entries, index } = history;
  switch (action.type) {
    case "visit": {
      const current = entries[index]!;
      const destination = { ...current, ...action.destination };
      if (sameDestination(current, destination)) return history;
      const visited = entries.slice(0, action.replace ? index : index + 1);
      if (!visited.length || !sameDestination(visited.at(-1)!, destination)) {
        visited.push(destination);
      }
      return { entries: visited, index: visited.length - 1 };
    }
    case "step": {
      const next = index + action.offset;
      return next >= 0 && next < entries.length
        ? { entries, index: next }
        : history;
    }
    case "exitSettings": {
      const current = entries[index]!;
      if (!isSettingsPage(current.page)) return history;
      // 关闭整次设置访问，同时保留进入前的页面和会话。
      let origin = index - 1;
      while (origin >= 0 && isSettingsPage(entries[origin]!.page)) origin--;
      return origin >= 0
        ? { entries: entries.slice(0, origin + 1), index: origin }
        : { entries: [{ ...current, page: "chat" }], index: 0 };
    }
    case "delete": {
      if (
        !entries.some((item) => item.conversationId === action.conversationId)
      )
        return history;
      const visited: Destination[] = [];
      let current = 0;
      entries.forEach((item, entryIndex) => {
        const destination =
          item.conversationId === action.conversationId
            ? { ...item, conversationId: undefined }
            : item;
        if (!visited.length || !sameDestination(visited.at(-1)!, destination)) {
          visited.push(destination);
        }
        if (entryIndex === index) current = visited.length - 1;
      });
      return { entries: visited, index: current };
    }
  }
}

export function useAppNavigation() {
  const [history, dispatch] = useReducer(reduce, initial);
  const visit = useCallback(
    (destination: Partial<Destination>, replace = false) => {
      dispatch({ type: "visit", destination, replace });
    },
    [],
  );
  const step = useCallback((offset: -1 | 1) => {
    dispatch({ type: "step", offset });
  }, []);
  const exitSettings = useCallback(
    () => dispatch({ type: "exitSettings" }),
    [],
  );
  const forget = useCallback((conversationId: string) => {
    dispatch({ type: "delete", conversationId });
  }, []);
  return {
    destination: history.entries[history.index]!,
    canGoBack: history.index > 0,
    canGoForward: history.index + 1 < history.entries.length,
    visit,
    step,
    exitSettings,
    forget,
  };
}
