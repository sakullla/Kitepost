import type { DraftKind } from "../components/RequestEditor";
import type { ResponseState } from "../components/ResponsePanel";
import {
  clone,
  createEmptyRequest,
  findFolderInCollection,
  findRequestInCollection,
  itemToFolder,
  itemToRequest,
  newId,
} from "../lib";
import type {
  Collection,
  CurlImportDto,
  CurlWarning,
  Environment,
  Folder,
  HistoryEntry,
  Request,
} from "../types";

export const IDLE_RESPONSE: ResponseState = {
  loading: false,
  result: null,
  error: null,
  locallyCancelled: false,
};

export interface RequestTab {
  id: string;
  kind: "request";
  entityKey: string | null;
  draft: Request;
  collectionId: string | null;
  source: DraftKind;
  dirty: boolean;
  curlWarnings: CurlWarning[];
  curlBlocked: boolean;
  response: ResponseState;
}

export interface ContainerTab {
  id: string;
  kind: "container";
  entityKey: string;
  target: "collection" | "folder";
  collectionId: string;
  folderId: string | null;
  value: Collection | Folder;
  dirty: boolean;
}

export interface EnvironmentTab {
  id: string;
  kind: "environment";
  entityKey: string;
  environmentId: string;
  draft: Environment;
  dirty: boolean;
}

export type WorkbenchTab = RequestTab | ContainerTab | EnvironmentTab;

export interface WorkbenchState {
  tabs: WorkbenchTab[];
  activeTabId: string | null;
}

export type CloseTabScope = "single" | "others" | "right" | "all";

export function createWorkbenchState(): WorkbenchState {
  return { tabs: [], activeTabId: null };
}

export function createNewRequestTab(name = "未命名请求"): RequestTab {
  return {
    id: `tab:${newId()}`,
    kind: "request",
    entityKey: null,
    draft: createEmptyRequest(name),
    collectionId: null,
    source: "new",
    dirty: false,
    curlWarnings: [],
    curlBlocked: false,
    response: IDLE_RESPONSE,
  };
}

export function createCollectionRequestTab(
  collection: Collection,
  request: Request & { type?: string },
): RequestTab {
  const clean = itemToRequest(request);
  return {
    id: `tab:${newId()}`,
    kind: "request",
    entityKey: `request:${clean.id}`,
    draft: clone(clean),
    collectionId: collection.id,
    source: "collection",
    dirty: false,
    curlWarnings: [],
    curlBlocked: false,
    response: IDLE_RESPONSE,
  };
}

export function createHistoryRequestTab(entry: HistoryEntry): RequestTab {
  const draft = clone(entry.request);
  draft.id = newId();
  return {
    id: `tab:${newId()}`,
    kind: "request",
    entityKey: `history:${entry.id}`,
    draft,
    collectionId: null,
    source: "history",
    dirty: false,
    curlWarnings: [],
    curlBlocked: false,
    response: IDLE_RESPONSE,
  };
}

export function createCurlRequestTab(result: CurlImportDto): RequestTab {
  return {
    id: `tab:${newId()}`,
    kind: "request",
    entityKey: null,
    draft: clone(result.request),
    collectionId: null,
    source: "curl",
    dirty: false,
    curlWarnings: result.warnings ?? [],
    curlBlocked: result.blocked || (result.warnings?.length ?? 0) > 0,
    response: IDLE_RESPONSE,
  };
}

export function createCollectionTab(collection: Collection): ContainerTab {
  return {
    id: `tab:${newId()}`,
    kind: "container",
    entityKey: `collection:${collection.id}`,
    target: "collection",
    collectionId: collection.id,
    folderId: null,
    value: clone(collection),
    dirty: false,
  };
}

export function createFolderTab(collection: Collection, folder: Folder): ContainerTab {
  return {
    id: `tab:${newId()}`,
    kind: "container",
    entityKey: `folder:${folder.id}`,
    target: "folder",
    collectionId: collection.id,
    folderId: folder.id,
    value: clone(itemToFolder(folder)),
    dirty: false,
  };
}

export function createEnvironmentTab(environment: Environment): EnvironmentTab {
  return {
    id: `tab:${newId()}`,
    kind: "environment",
    entityKey: `environment:${environment.id}`,
    environmentId: environment.id,
    draft: clone(environment),
    dirty: false,
  };
}

export function getActiveTab(state: WorkbenchState): WorkbenchTab | null {
  if (!state.activeTabId) return null;
  return state.tabs.find((tab) => tab.id === state.activeTabId) ?? null;
}

export function getTabTitle(tab: WorkbenchTab): string {
  switch (tab.kind) {
    case "request":
      return tab.draft.name.trim() || "未命名请求";
    case "container":
      return (
        tab.value.name.trim() ||
        (tab.target === "collection" ? "未命名集合" : "未命名文件夹")
      );
    case "environment":
      return tab.draft.name.trim() || "未命名环境";
  }
}

export function openOrActivateTab(
  state: WorkbenchState,
  tab: WorkbenchTab,
): WorkbenchState {
  if (tab.entityKey) {
    const existing = state.tabs.find((item) => item.entityKey === tab.entityKey);
    if (existing) {
      return {
        ...state,
        activeTabId: existing.id,
      };
    }
  }
  return {
    tabs: [...state.tabs, tab],
    activeTabId: tab.id,
  };
}

export function activateTab(
  state: WorkbenchState,
  tabId: string | null,
): WorkbenchState {
  if (tabId === null) {
    return { ...state, activeTabId: null };
  }
  if (!state.tabs.some((tab) => tab.id === tabId)) {
    return state;
  }
  return { ...state, activeTabId: tabId };
}

export function cycleTab(state: WorkbenchState, delta: 1 | -1): WorkbenchState {
  if (state.tabs.length === 0) return state;
  const currentIndex = state.activeTabId
    ? state.tabs.findIndex((tab) => tab.id === state.activeTabId)
    : -1;
  if (currentIndex < 0) {
    return { ...state, activeTabId: state.tabs[0].id };
  }
  const nextIndex = (currentIndex + delta + state.tabs.length) % state.tabs.length;
  return { ...state, activeTabId: state.tabs[nextIndex].id };
}

export function updateTab(
  state: WorkbenchState,
  tabId: string,
  updater: (tab: WorkbenchTab) => WorkbenchTab,
): WorkbenchState {
  let changed = false;
  const tabs = state.tabs.map((tab) => {
    if (tab.id !== tabId) return tab;
    const next = updater(tab);
    if (next !== tab) changed = true;
    return next;
  });
  return changed ? { ...state, tabs } : state;
}

export function getCloseTargetIds(
  state: WorkbenchState,
  scope: CloseTabScope,
  anchorTabId?: string | null,
): string[] {
  const targetId = anchorTabId ?? state.activeTabId;
  switch (scope) {
    case "all":
      return state.tabs.map((tab) => tab.id);
    case "single":
      return targetId && state.tabs.some((tab) => tab.id === targetId) ? [targetId] : [];
    case "others":
      return targetId
        ? state.tabs.filter((tab) => tab.id !== targetId).map((tab) => tab.id)
        : [];
    case "right": {
      if (!targetId) return [];
      const index = state.tabs.findIndex((tab) => tab.id === targetId);
      if (index < 0) return [];
      return state.tabs.slice(index + 1).map((tab) => tab.id);
    }
  }
}

export function getDirtyTabs(state: WorkbenchState, tabIds: string[]): WorkbenchTab[] {
  const idSet = new Set(tabIds);
  return state.tabs.filter((tab) => idSet.has(tab.id) && tab.dirty);
}

export function removeTabs(
  state: WorkbenchState,
  tabIds: string[],
): { nextState: WorkbenchState; removed: WorkbenchTab[] } {
  const idSet = new Set(tabIds);
  const removed = state.tabs.filter((tab) => idSet.has(tab.id));
  if (removed.length === 0) {
    return { nextState: state, removed: [] };
  }
  const remaining = state.tabs.filter((tab) => !idSet.has(tab.id));
  let nextActiveId = state.activeTabId;
  if (nextActiveId && idSet.has(nextActiveId)) {
    if (remaining.length === 0) {
      nextActiveId = null;
    } else {
      const oldIndex = state.tabs.findIndex((tab) => tab.id === nextActiveId);
      let candidateIndex = Math.min(oldIndex, remaining.length - 1);
      if (candidateIndex < 0) candidateIndex = 0;
      nextActiveId = remaining[candidateIndex].id;
    }
  }
  return {
    nextState: { tabs: remaining, activeTabId: nextActiveId },
    removed,
  };
}

export function pruneDeletedTabs(
  state: WorkbenchState,
  collections: Collection[],
  environments: Environment[],
): { nextState: WorkbenchState; removed: WorkbenchTab[] } {
  const staleIds: string[] = [];
  for (const tab of state.tabs) {
    if (tab.kind === "request") {
      if (!tab.collectionId) continue;
      const collection = collections.find((item) => item.id === tab.collectionId);
      if (!collection || !findRequestInCollection(collection, tab.draft.id)) {
        staleIds.push(tab.id);
      }
    } else if (tab.kind === "container") {
      const collection = collections.find((item) => item.id === tab.collectionId);
      const exists =
        collection &&
        (!tab.folderId || Boolean(findFolderInCollection(collection, tab.folderId)));
      if (!exists) {
        staleIds.push(tab.id);
      }
    } else if (tab.kind === "environment") {
      if (!environments.some((env) => env.id === tab.environmentId)) {
        staleIds.push(tab.id);
      }
    }
  }
  return removeTabs(state, staleIds);
}

export function syncCleanTabsWithWorkspace(
  state: WorkbenchState,
  collections: Collection[],
  environments: Environment[],
): WorkbenchState {
  let changed = false;
  const tabs = state.tabs.map((tab) => {
    if (tab.dirty) return tab;
    if (tab.kind === "environment") {
      const latest = environments.find((env) => env.id === tab.environmentId);
      if (latest) {
        changed = true;
        return { ...tab, draft: clone(latest) };
      }
      return tab;
    }
    if (tab.kind === "container") {
      const collection = collections.find((item) => item.id === tab.collectionId);
      if (!collection) return tab;
      if (tab.target === "collection") {
        changed = true;
        return { ...tab, value: clone(collection) };
      }
      if (tab.folderId) {
        const folder = findFolderInCollection(collection, tab.folderId);
        if (folder) {
          changed = true;
          return { ...tab, value: clone(itemToFolder(folder)) };
        }
      }
      return tab;
    }
    if (tab.kind === "request" && tab.collectionId) {
      const collection = collections.find((item) => item.id === tab.collectionId);
      if (!collection) return tab;
      const latest = findRequestInCollection(collection, tab.draft.id);
      if (latest) {
        changed = true;
        return { ...tab, draft: clone(itemToRequest(latest)) };
      }
    }
    return tab;
  });
  return changed ? { ...state, tabs } : state;
}
