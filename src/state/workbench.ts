import type { DraftKind } from "../components/RequestEditor";
import type { ResponseState } from "../components/ResponsePanel";
import {
  clone,
  createEmptyRequest,
  findFolderInCollection,
  findRequestContext,
  findRequestInCollection,
  formatJsonText,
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
  PersistedTabRef,
  Request,
  RequestResultDto,
  WorkspaceSession,
} from "../types";

export const MAX_RESPONSE_HISTORY = 10;
const MAX_SNAPSHOT_BODY_CHARS = 512 * 1024;

export interface ResponseSnapshot {
  id: string;
  sequence: number;
  capturedAtMs: number;
  status: number;
  statusText: string;
  durationMs: number;
  bodyLen: number;
  headersLen: number;
  contentType?: string | null;
  url: string;
  bodyText: string;
}

export function createResponseSnapshot(
  result: RequestResultDto,
  sequence: number,
  capturedAtMs: number = Date.now(),
): ResponseSnapshot | null {
  const response = result.response;
  if (!response) return null;

  let bodyText = response.body_text ?? "";
  if (bodyText.length <= MAX_SNAPSHOT_BODY_CHARS) {
    try {
      if (response.body_json !== undefined && response.body_json !== null) {
        bodyText = formatJsonText(bodyText);
      } else if ((response.content_type ?? "").toLowerCase().includes("json") && bodyText.trim()) {
        bodyText = formatJsonText(bodyText);
      }
    } catch {
      // Keep raw body text if formatting fails.
    }
  } else {
    bodyText = `${bodyText.slice(0, MAX_SNAPSHOT_BODY_CHARS)}\n…（快照已截断，仅保留前 512 KB 用于内存对比）`;
  }

  return {
    id: response.response_id || `snap:${newId()}`,
    sequence,
    capturedAtMs,
    status: response.status,
    statusText: response.status_text,
    durationMs: response.duration_ms,
    bodyLen: response.body_len,
    headersLen: response.headers_len ?? 0,
    contentType: response.content_type ?? null,
    url: response.url,
    bodyText,
  };
}

export function pushResponseSnapshot(
  history: ResponseSnapshot[],
  result: RequestResultDto,
  capturedAtMs: number = Date.now(),
): ResponseSnapshot[] {
  const nextSeq = history.length > 0 ? history[0].sequence + 1 : 1;
  const snapshot = createResponseSnapshot(result, nextSeq, capturedAtMs);
  if (!snapshot) return history;
  return [snapshot, ...history].slice(0, MAX_RESPONSE_HISTORY);
}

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
  pinned: boolean;
  curlWarnings: CurlWarning[];
  curlBlocked: boolean;
  response: ResponseState;
  responseHistory: ResponseSnapshot[];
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
  pinned: boolean;
}

export interface EnvironmentTab {
  id: string;
  kind: "environment";
  entityKey: string;
  environmentId: string;
  draft: Environment;
  dirty: boolean;
  pinned: boolean;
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
    pinned: false,
    curlWarnings: [],
    curlBlocked: false,
    response: IDLE_RESPONSE,
    responseHistory: [],
  };
}

export function createCollectionRequestTab(
  collection: Collection,
  request: Request & { type?: string },
  pinned = false,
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
    pinned,
    curlWarnings: [],
    curlBlocked: false,
    response: IDLE_RESPONSE,
    responseHistory: [],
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
    pinned: false,
    curlWarnings: [],
    curlBlocked: false,
    response: IDLE_RESPONSE,
    responseHistory: [],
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
    pinned: false,
    curlWarnings: result.warnings ?? [],
    curlBlocked: result.blocked || (result.warnings?.length ?? 0) > 0,
    response: IDLE_RESPONSE,
    responseHistory: [],
  };
}

export function createCollectionTab(collection: Collection, pinned = false): ContainerTab {
  return {
    id: `tab:${newId()}`,
    kind: "container",
    entityKey: `collection:${collection.id}`,
    target: "collection",
    collectionId: collection.id,
    folderId: null,
    value: clone(collection),
    dirty: false,
    pinned,
  };
}

export function createFolderTab(
  collection: Collection,
  folder: Folder,
  pinned = false,
): ContainerTab {
  return {
    id: `tab:${newId()}`,
    kind: "container",
    entityKey: `folder:${folder.id}`,
    target: "folder",
    collectionId: collection.id,
    folderId: folder.id,
    value: clone(itemToFolder(folder)),
    dirty: false,
    pinned,
  };
}

export function createEnvironmentTab(environment: Environment, pinned = false): EnvironmentTab {
  return {
    id: `tab:${newId()}`,
    kind: "environment",
    entityKey: `environment:${environment.id}`,
    environmentId: environment.id,
    draft: clone(environment),
    dirty: false,
    pinned,
  };
}

function partitionPinnedFirst(tabs: WorkbenchTab[]): WorkbenchTab[] {
  const pinned: WorkbenchTab[] = [];
  const normal: WorkbenchTab[] = [];
  for (const tab of tabs) {
    if (tab.pinned) pinned.push(tab);
    else normal.push(tab);
  }
  return [...pinned, ...normal];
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

export function getTabTooltip(tab: WorkbenchTab, collections: Collection[]): string {
  const title = getTabTitle(tab);
  if (tab.kind === "request") {
    const urlPart = tab.draft.url.trim() ? ` · ${tab.draft.url.trim()}` : "";
    if (tab.collectionId) {
      const col = collections.find((c) => c.id === tab.collectionId);
      if (col) {
        const ctx = findRequestContext(col, tab.draft.id);
        if (ctx) {
          return `${tab.draft.method} ${ctx.path}${urlPart}`;
        }
        return `${tab.draft.method} ${col.name} / ${title}${urlPart}`;
      }
    }
    const sourceLabel =
      tab.source === "history" ? "历史草稿" : tab.source === "curl" ? "cURL 草稿" : "临时请求";
    return `${tab.draft.method} ${title}（${sourceLabel}）${urlPart}`;
  }
  if (tab.kind === "container") {
    const col = collections.find((c) => c.id === tab.collectionId);
    if (tab.target === "collection") {
      return `集合 / ${title}`;
    }
    return col ? `${col.name} / ${title}` : `文件夹 / ${title}`;
  }
  return `环境 / ${title}`;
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
    tabs: partitionPinnedFirst([...state.tabs, tab]),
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

export function togglePinTab(state: WorkbenchState, tabId: string): WorkbenchState {
  const index = state.tabs.findIndex((tab) => tab.id === tabId);
  if (index < 0) return state;
  const updated = state.tabs.map((tab) =>
    tab.id === tabId ? { ...tab, pinned: !tab.pinned } : tab,
  );
  return {
    ...state,
    tabs: partitionPinnedFirst(updated),
  };
}

export function reorderTabs(
  state: WorkbenchState,
  fromTabId: string,
  toTabId: string,
  position: "before" | "after" = "before",
): WorkbenchState {
  if (fromTabId === toTabId) return state;
  const fromIndex = state.tabs.findIndex((tab) => tab.id === fromTabId);
  const toIndex = state.tabs.findIndex((tab) => tab.id === toTabId);
  if (fromIndex < 0 || toIndex < 0) return state;

  const moving = state.tabs[fromIndex];
  const remaining = state.tabs.filter((tab) => tab.id !== fromTabId);
  const targetIdxInRemaining = remaining.findIndex((tab) => tab.id === toTabId);
  if (targetIdxInRemaining < 0) return state;

  const insertAt = position === "after" ? targetIdxInRemaining + 1 : targetIdxInRemaining;
  remaining.splice(insertAt, 0, moving);
  return {
    ...state,
    tabs: partitionPinnedFirst(remaining),
  };
}

export function duplicateRequestTab(state: WorkbenchState, tabId: string): WorkbenchState {
  const sourceIndex = state.tabs.findIndex((tab) => tab.id === tabId);
  if (sourceIndex < 0) return state;
  const source = state.tabs[sourceIndex];
  if (source.kind !== "request") return state;

  const clonedDraft = clone(source.draft);
  clonedDraft.id = newId();
  const baseName = clonedDraft.name.trim() || "未命名请求";
  clonedDraft.name = `${baseName} 副本`;

  const copy: RequestTab = {
    id: `tab:${newId()}`,
    kind: "request",
    entityKey: null,
    draft: clonedDraft,
    collectionId: null,
    source: "new",
    dirty: false,
    pinned: false,
    curlWarnings: [],
    curlBlocked: false,
    response: IDLE_RESPONSE,
    responseHistory: [],
  };

  const nextTabs = state.tabs.slice();
  nextTabs.splice(sourceIndex + 1, 0, copy);
  return {
    tabs: partitionPinnedFirst(nextTabs),
    activeTabId: copy.id,
  };
}

export function getCloseTargetIds(
  state: WorkbenchState,
  scope: CloseTabScope,
  anchorTabId?: string | null,
): string[] {
  const targetId = anchorTabId ?? state.activeTabId;
  switch (scope) {
    case "all":
      return state.tabs.filter((tab) => !tab.pinned).map((tab) => tab.id);
    case "single":
      return targetId && state.tabs.some((tab) => tab.id === targetId) ? [targetId] : [];
    case "others":
      return targetId
        ? state.tabs
            .filter((tab) => tab.id !== targetId && !tab.pinned)
            .map((tab) => tab.id)
        : [];
    case "right": {
      if (!targetId) return [];
      const index = state.tabs.findIndex((tab) => tab.id === targetId);
      if (index < 0) return [];
      return state.tabs
        .slice(index + 1)
        .filter((tab) => !tab.pinned)
        .map((tab) => tab.id);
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

export function tabToPersistedRef(tab: WorkbenchTab): PersistedTabRef | null {
  if (tab.kind === "request") {
    if (!tab.collectionId) return null;
    return {
      kind: "request",
      entity_id: tab.draft.id,
      collection_id: tab.collectionId,
      pinned: tab.pinned,
    };
  }
  if (tab.kind === "container") {
    if (tab.target === "collection") {
      return {
        kind: "collection",
        entity_id: tab.collectionId,
        collection_id: null,
        pinned: tab.pinned,
      };
    }
    if (!tab.folderId) return null;
    return {
      kind: "folder",
      entity_id: tab.folderId,
      collection_id: tab.collectionId,
      pinned: tab.pinned,
    };
  }
  return {
    kind: "environment",
    entity_id: tab.environmentId,
    collection_id: null,
    pinned: tab.pinned,
  };
}

export function serializeWorkspaceSession(state: WorkbenchState): WorkspaceSession {
  const open_tabs: PersistedTabRef[] = [];
  const seen = new Set<string>();
  for (const tab of state.tabs) {
    const ref = tabToPersistedRef(tab);
    if (!ref) continue;
    const dedupeKey = `${ref.kind}:${ref.entity_id}`;
    if (seen.has(dedupeKey)) continue;
    seen.add(dedupeKey);
    open_tabs.push(ref);
  }
  const active = getActiveTab(state);
  const activeRef = active ? tabToPersistedRef(active) : null;
  const active_tab_key = activeRef ? `${activeRef.kind}:${activeRef.entity_id}` : null;
  return { open_tabs, active_tab_key };
}

export function restoreWorkspaceSession(
  session: WorkspaceSession | null | undefined,
  collections: Collection[],
  environments: Environment[],
): WorkbenchState {
  if (!session || !Array.isArray(session.open_tabs) || session.open_tabs.length === 0) {
    return createWorkbenchState();
  }

  const tabs: WorkbenchTab[] = [];
  const seen = new Set<string>();

  for (const ref of session.open_tabs) {
    const entityKey = `${ref.kind}:${ref.entity_id}`;
    if (seen.has(entityKey)) continue;

    if (ref.kind === "request") {
      const col = ref.collection_id
        ? collections.find((c) => c.id === ref.collection_id)
        : collections.find((c) => Boolean(findRequestInCollection(c, ref.entity_id)));
      if (!col) continue;
      const req = findRequestInCollection(col, ref.entity_id);
      if (!req) continue;
      seen.add(entityKey);
      tabs.push(createCollectionRequestTab(col, req, Boolean(ref.pinned)));
    } else if (ref.kind === "collection") {
      const col = collections.find((c) => c.id === ref.entity_id);
      if (!col) continue;
      seen.add(entityKey);
      tabs.push(createCollectionTab(col, Boolean(ref.pinned)));
    } else if (ref.kind === "folder") {
      const col = ref.collection_id
        ? collections.find((c) => c.id === ref.collection_id)
        : collections.find((c) => Boolean(findFolderInCollection(c, ref.entity_id)));
      if (!col) continue;
      const folder = findFolderInCollection(col, ref.entity_id);
      if (!folder) continue;
      seen.add(entityKey);
      tabs.push(createFolderTab(col, folder, Boolean(ref.pinned)));
    } else if (ref.kind === "environment") {
      const env = environments.find((e) => e.id === ref.entity_id);
      if (!env) continue;
      seen.add(entityKey);
      tabs.push(createEnvironmentTab(env, Boolean(ref.pinned)));
    }
  }

  const ordered = partitionPinnedFirst(tabs);
  if (ordered.length === 0) {
    return createWorkbenchState();
  }

  const activeMatch = session.active_tab_key
    ? ordered.find((tab) => tab.entityKey === session.active_tab_key)
    : null;
  return {
    tabs: ordered,
    activeTabId: activeMatch ? activeMatch.id : ordered[0].id,
  };
}
