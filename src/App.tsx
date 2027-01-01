import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { tauriBackend, type Backend } from "./backend";
import { CodeSnippetDialog } from "./components/CodeSnippetDialog";
import { CommandPalette } from "./components/CommandPalette";
import { ContainerEditor } from "./components/ContainerEditor";
import { CookieManagerModal } from "./components/CookieManagerModal";
import { CurlImportDialog } from "./components/CurlDialogs";
import { EnvironmentWorkspace } from "./components/EnvironmentWorkspace";
import { ImportExportDialog } from "./components/ImportExportDialog";
import { ConfirmDialog, type Confirmation } from "./components/Modal";
import { RequestEditor } from "./components/RequestEditor";
import { ResponsePanel } from "./components/ResponsePanel";
import { RunPanel, type ExternalRunTrigger } from "./components/RunPanel";
import {
  SettingsModal,
  type SettingsTab,
  type WorkspaceSwitchOutcome,
} from "./components/SettingsModal";
import { Sidebar, type SidebarTab } from "./components/Sidebar";
import { SidebarResizer, SplitPane } from "./components/SplitPane";
import { TabBar } from "./components/TabBar";
import {
  formatShortcut,
  useShortcuts,
} from "./hooks/useShortcuts";
import {
  clone,
  effectiveAuth,
  errorKindLabel,
  findFolderInCollection,
  findRequestContext,
  findRequestInCollection,
  formatTimestamp,
  itemToFolder,
  normalizeError,
  workspaceDisplayName,
} from "./lib";
import {
  getSafePreviewValue,
  resolveScopeMap,
  sourceKindShortLabel,
  type ResolvedVariable,
} from "./variables";
import {
  IDLE_RESPONSE,
  activateTab,
  createCollectionRequestTab,
  createCollectionTab,
  createCurlRequestTab,
  createEnvironmentTab,
  createFolderTab,
  createHistoryRequestTab,
  createNewRequestTab,
  createWorkbenchState,
  cycleTab,
  getActiveTab,
  getCloseTargetIds,
  getDirtyTabs,
  getTabTitle,
  openOrActivateTab,
  pruneDeletedTabs,
  removeTabs,
  syncCleanTabsWithWorkspace,
  updateTab,
  type CloseTabScope,
  type RequestTab,
  type WorkbenchState,
  type WorkbenchTab,
} from "./state/workbench";
import {
  DEFAULT_APP_PREFS,
  DEFAULT_UI_PREFS,
  applyTheme,
  clampSidebarWidth,
  clampSplitRatio,
  getInitialThemeMode,
  nextThemeMode,
  normalizeAppPreferences,
  subscribeSystemTheme,
  themeModeLabel,
  writeCachedThemeMode,
} from "./theme";
import type {
  AppPreferences,
  Collection,
  CurlImportDto,
  Environment,
  Folder,
  HistoryEntry,
  Item,
  KitepostError,
  Request,
  SendRequestArgs,
  Settings,
  SplitDirection,
  ThemeMode,
  UiPreferences,
  UnknownFieldWarning,
  WorkspaceSnapshot,
} from "./types";

interface Notice {
  kind: "info" | "error";
  message: string;
}

function findFolderChain(collection: Collection, folderId: string): Folder[] | null {
  const walk = (items: Item[], chain: Folder[]): Folder[] | null => {
    for (const item of items) {
      if (item.type === "folder") {
        const clean = itemToFolder(item);
        if (item.id === folderId) {
          return [...chain, clean];
        }
        const found = walk(item.items, [...chain, clean]);
        if (found) {
          return found;
        }
      }
    }
    return null;
  };
  return walk(collection.items, []);
}

function effectiveFolderAuth(
  collection: Collection,
  folder: Folder,
): ReturnType<typeof effectiveAuth> {
  if (folder.auth.type !== "inherit") {
    return folder.auth;
  }
  const chain = findFolderChain(collection, folder.id) ?? [];
  for (let i = chain.length - 1; i >= 0; i -= 1) {
    const candidate = chain[i];
    if (candidate.id === folder.id) {
      continue;
    }
    if (candidate.auth.type !== "inherit") {
      return candidate.auth;
    }
  }
  return collection.auth.type === "inherit" ? { type: "none" } : collection.auth;
}

export default function App({ backend = tauriBackend }: { backend?: Backend }) {
  const [collections, setCollections] = useState<Collection[]>([]);
  const [environments, setEnvironments] = useState<Environment[]>([]);
  const [settings, setSettings] = useState<Settings>({});
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [warnings, setWarnings] = useState<UnknownFieldWarning[]>([]);
  const [dataDir, setDataDir] = useState("");
  const [workspaceEpoch, setWorkspaceEpoch] = useState(0);
  const [workspaceLoaded, setWorkspaceLoaded] = useState(false);
  const [initError, setInitError] = useState<KitepostError | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);

  const [appPrefs, setAppPrefs] = useState<AppPreferences>(() => ({
    ...DEFAULT_APP_PREFS,
    ui: {
      ...DEFAULT_UI_PREFS,
      theme: getInitialThemeMode(),
    },
  }));
  const appPrefsRef = useRef<AppPreferences>(appPrefs);
  appPrefsRef.current = appPrefs;

  const [sidebarTab, setSidebarTab] = useState<SidebarTab>("collections");
  const [workbench, setWorkbench] = useState<WorkbenchState>(createWorkbenchState);
  const workbenchRef = useRef<WorkbenchState>(workbench);
  workbenchRef.current = workbench;

  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [runVisible, setRunVisible] = useState(false);
  const [externalRunTrigger, setExternalRunTrigger] = useState<ExternalRunTrigger | null>(null);
  const runTriggerCounterRef = useRef(0);
  const [saving, setSaving] = useState(false);
  const [showImportExport, setShowImportExport] = useState(false);
  const [showCurlImport, setShowCurlImport] = useState(false);
  const [showCurlExport, setShowCurlExport] = useState(false);
  const [showCommandPalette, setShowCommandPalette] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [settingsInitialTab, setSettingsInitialTab] = useState<SettingsTab>("network");
  const [showCookieManager, setShowCookieManager] = useState(false);
  const [showQuickVars, setShowQuickVars] = useState(false);
  const quickVarsRef = useRef<HTMLDivElement>(null);

  const openSettingsModal = useCallback((tab: SettingsTab = "network") => {
    setSettingsInitialTab(tab);
    setShowSettings(true);
  }, []);

  useEffect(() => {
    if (!showQuickVars) return;
    const handlePointerDown = (event: MouseEvent) => {
      if (quickVarsRef.current && !quickVarsRef.current.contains(event.target as Node)) {
        setShowQuickVars(false);
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setShowQuickVars(false);
      }
    };
    window.addEventListener("mousedown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("mousedown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [showQuickVars]);

  const requestSeqRef = useRef(0);
  const activeSendsRef = useRef<Map<string, { seq: number; requestId: string }>>(new Map());
  const savingRef = useRef(false);

  const applyWorkspace = useCallback((snapshot: WorkspaceSnapshot) => {
    setDataDir(snapshot.data_dir);
    setCollections(snapshot.collections);
    setEnvironments(snapshot.environments);
    setSettings(snapshot.settings ?? {});
    setHistory([...(snapshot.history ?? [])].sort((a, b) => b.sent_at_ms - a.sent_at_ms));
    setWarnings(snapshot.warnings ?? []);
    setWorkbench((state) =>
      syncCleanTabsWithWorkspace(state, snapshot.collections, snapshot.environments),
    );
  }, []);

  const reloadSeq = useRef(0);
  const reloadWorkspace = useCallback(async () => {
    const seq = ++reloadSeq.current;
    const snapshot = await backend.getWorkspace();
    if (seq === reloadSeq.current) applyWorkspace(snapshot);
    return snapshot;
  }, [backend, applyWorkspace]);

  // Load workspace and application UI preferences together on startup.
  useEffect(() => {
    let cancelled = false;
    Promise.allSettled([backend.getWorkspace(), backend.getAppPrefs()])
      .then(([workspaceOutcome, prefsOutcome]) => {
        if (cancelled) return;
        if (prefsOutcome.status === "fulfilled") {
          const normalized = normalizeAppPreferences(prefsOutcome.value);
          appPrefsRef.current = normalized;
          setAppPrefs(normalized);
          applyTheme(normalized.ui.theme);
          writeCachedThemeMode(normalized.ui.theme);
        } else {
          applyTheme(appPrefsRef.current.ui.theme);
        }
        if (workspaceOutcome.status === "fulfilled") {
          applyWorkspace(workspaceOutcome.value);
        } else {
          setInitError(normalizeError(workspaceOutcome.reason));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setWorkspaceLoaded(true);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [backend, applyWorkspace]);

  // Sync theme to document root before first paint and follow system color scheme changes.
  useLayoutEffect(() => {
    applyTheme(appPrefs.ui.theme);
    if (appPrefs.ui.theme !== "system") return;
    return subscribeSystemTheme(() => {
      applyTheme("system");
    });
  }, [appPrefs.ui.theme]);

  // Sync editor font size preference to root CSS custom property.
  useLayoutEffect(() => {
    const fontSize = Math.min(22, Math.max(11, Math.round(appPrefs.ui.editor_font_size || 13)));
    document.documentElement.style.setProperty("--editor-font-size", `${fontSize}px`);
  }, [appPrefs.ui.editor_font_size]);

  const updateUiPrefs = useCallback(
    (patch: Partial<UiPreferences>, persist = true) => {
      const current = appPrefsRef.current;
      const nextUi: UiPreferences = {
        ...current.ui,
        ...patch,
        sidebar_width:
          patch.sidebar_width !== undefined
            ? clampSidebarWidth(patch.sidebar_width)
            : current.ui.sidebar_width,
        split_ratio:
          patch.split_ratio !== undefined
            ? clampSplitRatio(patch.split_ratio)
            : current.ui.split_ratio,
      };
      const nextPrefs: AppPreferences = {
        ...current,
        ui: nextUi,
      };
      appPrefsRef.current = nextPrefs;
      setAppPrefs(nextPrefs);
      if (patch.theme !== undefined) {
        applyTheme(nextUi.theme);
        writeCachedThemeMode(nextUi.theme);
      }
      if (persist) {
        void backend.saveAppPrefs(nextPrefs).catch(() => undefined);
      }
    },
    [backend],
  );

  const setThemeMode = useCallback(
    (mode: ThemeMode) => {
      updateUiPrefs({ theme: mode }, true);
    },
    [updateUiPrefs],
  );

  const cycleThemeMode = useCallback(() => {
    updateUiPrefs({ theme: nextThemeMode(appPrefsRef.current.ui.theme) }, true);
  }, [updateUiPrefs]);

  const setSplitDirection = useCallback(
    (direction: SplitDirection) => {
      updateUiPrefs({ split_direction: direction }, true);
    },
    [updateUiPrefs],
  );

  const toggleSplitDirection = useCallback(() => {
    const next: SplitDirection =
      appPrefsRef.current.ui.split_direction === "horizontal" ? "vertical" : "horizontal";
    updateUiPrefs({ split_direction: next }, true);
  }, [updateUiPrefs]);

  const toggleSidebarCollapsed = useCallback(() => {
    updateUiPrefs({ sidebar_collapsed: !appPrefsRef.current.ui.sidebar_collapsed }, true);
  }, [updateUiPrefs]);

  const resetLayout = useCallback(() => {
    updateUiPrefs(
      {
        sidebar_width: DEFAULT_UI_PREFS.sidebar_width,
        split_ratio: DEFAULT_UI_PREFS.split_ratio,
        split_direction: DEFAULT_UI_PREFS.split_direction,
        sidebar_collapsed: false,
      },
      true,
    );
  }, [updateUiPrefs]);

  const activeEnvironmentId = settings.active_environment_id ?? null;
  const activeTab = useMemo(() => getActiveTab(workbench), [workbench]);
  const selectedKey =
    activeTab && activeTab.kind !== "environment" ? activeTab.entityKey : null;

  const reportError = useCallback((error: unknown) => {
    const normalized = normalizeError(error);
    setNotice({ kind: "error", message: `${errorKindLabel(normalized)}：${normalized.message}` });
  }, []);

  const runAction = useCallback(
    async (action: () => Promise<void>, successMessage?: string) => {
      try {
        await action();
        if (successMessage) {
          setNotice({ kind: "info", message: successMessage });
        }
        return true;
      } catch (error) {
        reportError(error);
        return false;
      }
    },
    [reportError],
  );

  // ---------------------------------------------------------------------
  // Tab lifecycle helpers
  // ---------------------------------------------------------------------

  const cleanupRemovedTabs = useCallback(
    (removed: WorkbenchTab[]) => {
      for (const tab of removed) {
        if (tab.kind !== "request") continue;
        const active = activeSendsRef.current.get(tab.id);
        if (active) {
          activeSendsRef.current.delete(tab.id);
          void backend.cancelRequest(active.seq, active.requestId, tab.id).catch(() => undefined);
        }
        const responseId = tab.response.result?.response?.response_id;
        if (responseId) {
          void backend.releaseResponse(responseId).catch(() => undefined);
        }
      }
    },
    [backend],
  );

  const commitCloseTabs = useCallback(
    (tabIds: string[]) => {
      const { nextState, removed } = removeTabs(workbenchRef.current, tabIds);
      if (removed.length === 0) return;
      workbenchRef.current = nextState;
      setWorkbench(nextState);
      cleanupRemovedTabs(removed);
    },
    [cleanupRemovedTabs],
  );

  const requestCloseTabs = useCallback(
    (scope: CloseTabScope, anchorTabId?: string) => {
      const current = workbenchRef.current;
      const targetIds = getCloseTargetIds(current, scope, anchorTabId);
      if (targetIds.length === 0) return;
      const dirtyTabs = getDirtyTabs(current, targetIds);
      if (dirtyTabs.length === 0) {
        commitCloseTabs(targetIds);
        return;
      }
      if (dirtyTabs.length === 1) {
        const title = getTabTitle(dirtyTabs[0]);
        setConfirmation({
          title: "放弃未保存的修改？",
          message: `「${title}」中的修改将丢失。可以取消并先保存。`,
          action: "放弃并关闭",
          proceed: () => commitCloseTabs(targetIds),
        });
      } else {
        const preview = dirtyTabs.slice(0, 3).map(getTabTitle).join("、");
        setConfirmation({
          title: `关闭 ${dirtyTabs.length} 个未保存的标签页？`,
          message: `以下标签页包含未保存修改：${preview}${dirtyTabs.length > 3 ? " 等" : ""}。关闭后修改将丢失。`,
          action: "全部放弃并关闭",
          proceed: () => commitCloseTabs(targetIds),
        });
      }
    },
    [commitCloseTabs],
  );

  const newRequest = useCallback(() => {
    setWorkbench((state) => openOrActivateTab(state, createNewRequestTab("未命名请求")));
  }, []);

  const confirmRemoval = useCallback((name: string, proceed: () => void, children = false) => {
    setConfirmation({
      title: `删除「${name}」？`,
      message: children ? "其中的文件夹和请求也会一并删除，此操作无法撤销。" : "此操作无法撤销。",
      action: "确认删除",
      proceed,
    });
  }, []);

  const openRequest = useCallback(
    (collection: Collection, request: Request & { type?: string }) => {
      setWorkbench((state) =>
        openOrActivateTab(state, createCollectionRequestTab(collection, request)),
      );
    },
    [],
  );

  const openCollection = useCallback((collection: Collection) => {
    setWorkbench((state) => openOrActivateTab(state, createCollectionTab(collection)));
  }, []);

  const openFolder = useCallback((collection: Collection, folder: Folder) => {
    setWorkbench((state) => openOrActivateTab(state, createFolderTab(collection, folder)));
  }, []);

  const openHistoryEntry = useCallback((entry: HistoryEntry) => {
    setWorkbench((state) => openOrActivateTab(state, createHistoryRequestTab(entry)));
  }, []);

  const openEnvironmentTab = useCallback((environment: Environment) => {
    setWorkbench((state) => openOrActivateTab(state, createEnvironmentTab(environment)));
  }, []);

  // ---------------------------------------------------------------------
  // Collections / folders / requests
  // ---------------------------------------------------------------------

  const handleCreateCollection = useCallback(
    async (name: string) => {
      await runAction(async () => {
        await backend.createCollection(name);
        await reloadWorkspace();
      }, `已创建集合「${name}」`);
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleRenameCollection = useCallback(
    async (id: string, name: string) => {
      await runAction(async () => {
        await backend.renameCollection(id, name);
        await reloadWorkspace();
        setWorkbench((state) => ({
          ...state,
          tabs: state.tabs.map((tab) =>
            tab.kind === "container" && tab.target === "collection" && tab.collectionId === id
              ? { ...tab, value: { ...tab.value, name } }
              : tab,
          ),
        }));
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  const refreshAfterDelete = useCallback(async () => {
    const snapshot = await reloadWorkspace();
    const synced = syncCleanTabsWithWorkspace(
      workbenchRef.current,
      snapshot.collections,
      snapshot.environments,
    );
    const { nextState, removed } = pruneDeletedTabs(
      synced,
      snapshot.collections,
      snapshot.environments,
    );
    if (removed.length > 0) {
      workbenchRef.current = nextState;
      setWorkbench(nextState);
      cleanupRemovedTabs(removed);
    }
  }, [cleanupRemovedTabs, reloadWorkspace]);

  const handleDeleteCollection = useCallback(
    async (id: string) => {
      await runAction(async () => {
        await backend.deleteCollection(id);
        await refreshAfterDelete();
      });
    },
    [backend, refreshAfterDelete, runAction],
  );

  const handleCreateFolder = useCallback(
    async (collectionId: string, parentFolderId: string | null, name: string) => {
      await runAction(async () => {
        await backend.createFolder(collectionId, parentFolderId, name);
        await reloadWorkspace();
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleCreateRequest = useCallback(
    async (collectionId: string, parentFolderId: string | null, name: string) => {
      await runAction(async () => {
        const created = await backend.createRequest({
          collection_id: collectionId,
          parent_folder_id: parentFolderId,
          name,
          method: "GET",
          url: "",
        });
        const snapshot = await reloadWorkspace();
        const collection = snapshot.collections.find((item) => item.id === collectionId);
        if (collection) {
          openRequest(collection, created);
        }
      });
    },
    [backend, openRequest, reloadWorkspace, runAction],
  );

  const handleRenameItem = useCallback(
    async (collectionId: string, item: Item, name: string) => {
      await runAction(async () => {
        const latestCollection = await backend.getCollection(collectionId);
        if (item.type === "request") {
          const latest = findRequestInCollection(latestCollection, item.id);
          if (!latest) {
            throw {
              kind: "not_found",
              message: `请求不存在: ${item.id}`,
            } as KitepostError;
          }
          const request = { ...latest, name };
          await backend.saveRequest(collectionId, request);
          setWorkbench((state) => ({
            ...state,
            tabs: state.tabs.map((tab) =>
              tab.kind === "request" &&
              tab.collectionId === collectionId &&
              tab.draft.id === item.id
                ? { ...tab, draft: { ...tab.draft, name } }
                : tab,
            ),
          }));
        } else {
          const latest = findFolderInCollection(latestCollection, item.id);
          if (!latest) {
            throw {
              kind: "not_found",
              message: `文件夹不存在: ${item.id}`,
            } as KitepostError;
          }
          const folder = { ...latest, name };
          await backend.saveFolder(collectionId, folder);
          setWorkbench((state) => ({
            ...state,
            tabs: state.tabs.map((tab) =>
              tab.kind === "container" && tab.target === "folder" && tab.folderId === item.id
                ? { ...tab, value: { ...tab.value, name } }
                : tab,
            ),
          }));
        }
        await reloadWorkspace();
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleDuplicateItem = useCallback(
    async (collectionId: string, itemId: string) => {
      await runAction(async () => {
        await backend.duplicateItem(collectionId, itemId);
        await reloadWorkspace();
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleMoveItem = useCallback(
    async (
      collectionId: string,
      itemId: string,
      targetFolderId: string | null,
      targetIndex: number | null = null,
    ) => {
      await runAction(async () => {
        await backend.moveItem({
          collection_id: collectionId,
          item_id: itemId,
          target_folder_id: targetFolderId,
          target_index: targetIndex,
        });
        await reloadWorkspace();
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleRunCollectionFromSidebar = useCallback(
    (collectionId: string, folderPath: string | null) => {
      runTriggerCounterRef.current += 1;
      setRunVisible(true);
      setExternalRunTrigger({
        id: runTriggerCounterRef.current,
        collectionId,
        folder: folderPath,
      });
    },
    [],
  );

  const handleSaveSettings = useCallback(
    async (nextSettings: Settings): Promise<boolean> => {
      return runAction(async () => {
        const saved = await backend.saveSettings(nextSettings);
        setSettings(saved);
      }, "已保存工作区设置");
    },
    [backend, runAction],
  );

  const pendingConfirmCancelRef = useRef<(() => void) | null>(null);

  const executeWorkspaceSwitch = useCallback(
    async (targetPath: string | null): Promise<WorkspaceSwitchOutcome> => {
      try {
        const snapshot =
          targetPath === null
            ? await backend.resetDefaultWorkspace()
            : await backend.switchWorkspace(targetPath);
        let refreshedPrefs: AppPreferences | null = null;
        try {
          refreshedPrefs = normalizeAppPreferences(await backend.getAppPrefs());
        } catch {
          // Keep current prefs if reading refreshed recent list fails.
        }
        cleanupRemovedTabs(workbenchRef.current.tabs);
        const freshWorkbench = createWorkbenchState();
        workbenchRef.current = freshWorkbench;
        setWorkbench(freshWorkbench);
        setExternalRunTrigger(null);
        setWorkspaceEpoch((epoch) => epoch + 1);
        if (refreshedPrefs) {
          appPrefsRef.current = refreshedPrefs;
          setAppPrefs(refreshedPrefs);
        }
        applyWorkspace(snapshot);
        setNotice({
          kind: "info",
          message:
            targetPath === null
              ? `已切回默认工作区：${snapshot.data_dir}`
              : `已切换工作区：${snapshot.data_dir}`,
        });
        return { switched: true, error: null };
      } catch (err) {
        return { switched: false, error: normalizeError(err) };
      }
    },
    [applyWorkspace, backend, cleanupRemovedTabs],
  );

  const requestWorkspaceSwitch = useCallback(
    (targetPath: string | null): Promise<WorkspaceSwitchOutcome> => {
      const current = workbenchRef.current;
      const dirtyTabs = getDirtyTabs(
        current,
        current.tabs.map((tab) => tab.id),
      );
      if (dirtyTabs.length === 0) {
        return executeWorkspaceSwitch(targetPath);
      }
      return new Promise<WorkspaceSwitchOutcome>((resolve) => {
        let settled = false;
        const finish = (outcome: WorkspaceSwitchOutcome) => {
          if (settled) return;
          settled = true;
          pendingConfirmCancelRef.current = null;
          resolve(outcome);
        };
        pendingConfirmCancelRef.current = () => finish({ switched: false, error: null });
        const preview = dirtyTabs.slice(0, 3).map(getTabTitle).join("、");
        setConfirmation({
          title: "切换工作区并放弃未保存的修改？",
          message: `当前有 ${dirtyTabs.length} 个未保存标签页（${preview}${dirtyTabs.length > 3 ? " 等" : ""}）。切换工作区后这些修改将丢失。`,
          action: "放弃并切换",
          proceed: () => {
            pendingConfirmCancelRef.current = null;
            void executeWorkspaceSwitch(targetPath).then((outcome) => {
              if (outcome.error) {
                reportError(outcome.error);
              }
              finish(outcome);
            });
          },
        });
      });
    },
    [executeWorkspaceSwitch, reportError],
  );

  const handleDeleteItem = useCallback(
    async (collectionId: string, item: Item) => {
      await runAction(async () => {
        if (item.type === "request") {
          await backend.deleteRequest(collectionId, item.id);
        } else {
          await backend.deleteFolder(collectionId, item.id);
        }
        await refreshAfterDelete();
      });
    },
    [backend, refreshAfterDelete, runAction],
  );

  // ---------------------------------------------------------------------
  // Environments / history
  // ---------------------------------------------------------------------

  const handleCreateEnvironment = useCallback(
    async (name: string) => {
      return runAction(async () => {
        const created = await backend.createEnvironment(name);
        await reloadWorkspace();
        openEnvironmentTab(created);
      }, `已创建环境「${name}」`);
    },
    [backend, openEnvironmentTab, reloadWorkspace, runAction],
  );

  const handleDuplicateEnvironment = useCallback(
    async (environment: Environment) => {
      await runAction(async () => {
        const existingNames = new Set(environments.map((item) => item.name));
        let candidate = `${environment.name} 副本`;
        let suffix = 2;
        while (existingNames.has(candidate)) {
          candidate = `${environment.name} 副本 ${suffix}`;
          suffix += 1;
        }
        const created = await backend.createEnvironment(candidate);
        const saved = await backend.saveEnvironment({
          ...created,
          variables: clone(environment.variables),
        });
        await reloadWorkspace();
        openEnvironmentTab(saved);
      }, `已复制环境「${environment.name}」`);
    },
    [backend, environments, openEnvironmentTab, reloadWorkspace, runAction],
  );

  const handleSaveEnvironment = useCallback(
    async (environment: Environment) => {
      return runAction(async () => {
        await backend.saveEnvironment(environment);
        await reloadWorkspace();
      }, `已保存环境「${environment.name}」`);
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleDeleteEnvironment = useCallback(
    async (id: string) => {
      await runAction(async () => {
        await backend.deleteEnvironment(id);
        if (activeEnvironmentId === id) {
          const nextSettings = await backend.setActiveEnvironment(null);
          setSettings(nextSettings);
        }
        await refreshAfterDelete();
      });
    },
    [activeEnvironmentId, backend, refreshAfterDelete, runAction],
  );

  const changeEnvironment = useCallback(
    async (environmentId: string | null) => {
      try {
        const nextSettings = await backend.setActiveEnvironment(environmentId);
        setSettings(nextSettings);
      } catch (error) {
        reportError(error);
      }
    },
    [backend, reportError],
  );

  const handleClearHistory = useCallback(async () => {
    await runAction(async () => {
      await backend.clearHistory();
      await reloadWorkspace();
    }, "已清空历史");
  }, [backend, reloadWorkspace, runAction]);

  const askDeleteCollection = useCallback(
    async (id: string) => {
      const name = collections.find((item) => item.id === id)?.name ?? "集合";
      confirmRemoval(name, () => void handleDeleteCollection(id), true);
    },
    [collections, confirmRemoval, handleDeleteCollection],
  );

  const askDeleteItem = useCallback(
    async (id: string, item: Item) => {
      confirmRemoval(item.name, () => void handleDeleteItem(id, item), item.type === "folder");
    },
    [confirmRemoval, handleDeleteItem],
  );

  const askDeleteEnvironment = useCallback(
    async (id: string) => {
      const name = environments.find((item) => item.id === id)?.name ?? "环境";
      confirmRemoval(name, () => void handleDeleteEnvironment(id));
    },
    [confirmRemoval, environments, handleDeleteEnvironment],
  );

  const askClearHistory = useCallback(async () => {
    setConfirmation({
      title: "清空所有历史记录？",
      message: "历史记录将被永久删除，已保存的集合与环境不受影响。",
      action: "确认清空",
      proceed: () => void handleClearHistory(),
    });
  }, [handleClearHistory]);

  // ---------------------------------------------------------------------
  // Request tab actions
  // ---------------------------------------------------------------------

  const patchRequestTab = useCallback((tabId: string, draft: Request) => {
    setWorkbench((state) =>
      updateTab(state, tabId, (tab) =>
        tab.kind === "request" ? { ...tab, draft, dirty: true } : tab,
      ),
    );
  }, []);

  const pickMultipartFile = useCallback(
    async (tabId: string, index: number) => {
      const tab = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!tab || tab.kind !== "request" || tab.draft.body.type !== "multipart") return;
      const part = tab.draft.body.parts[index];
      if (part?.type !== "file") return;
      try {
        const path = await backend.pickOpenFile({ title: "选择上传文件" });
        if (!path) return;
        setWorkbench((state) =>
          updateTab(state, tabId, (latest) => {
            if (
              latest.kind !== "request" ||
              latest.draft.body.type !== "multipart" ||
              latest.draft.body.parts[index] !== part
            ) {
              return latest;
            }
            const parts = latest.draft.body.parts.slice();
            parts[index] = { ...part, path };
            return {
              ...latest,
              dirty: true,
              draft: { ...latest.draft, body: { type: "multipart", parts } },
            };
          }),
        );
      } catch (error) {
        reportError(error);
      }
    },
    [backend, reportError],
  );

  const pickBinaryFile = useCallback(
    async (tabId: string) => {
      const tab = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!tab || tab.kind !== "request" || tab.draft.body.type !== "binary") return;
      try {
        const path = await backend.pickOpenFile({ title: "选择二进制请求体文件" });
        if (!path) return;
        setWorkbench((state) =>
          updateTab(state, tabId, (latest) => {
            if (latest.kind !== "request" || latest.draft.body.type !== "binary") {
              return latest;
            }
            return {
              ...latest,
              dirty: true,
              draft: {
                ...latest.draft,
                body: {
                  type: "binary",
                  path,
                  content_type: latest.draft.body.content_type ?? null,
                },
              },
            };
          }),
        );
      } catch (error) {
        reportError(error);
      }
    },
    [backend, reportError],
  );

  const handlePasteCurlInTab = useCallback(
    async (tabId: string, command: string) => {
      const result = await backend.importCurl(command);
      setWorkbench((state) =>
        updateTab(state, tabId, (latest) => {
          if (latest.kind !== "request") return latest;
          const keepExistingName =
            latest.draft.name.trim() !== "" &&
            latest.draft.name !== "未命名请求" &&
            latest.draft.name !== "新请求";
          const nextDraft: Request = {
            ...latest.draft,
            name: keepExistingName ? latest.draft.name : result.request.name || latest.draft.name,
            method: result.request.method,
            url: result.request.url,
            query: clone(result.request.query),
            headers: clone(result.request.headers),
            body: clone(result.request.body),
            auth: clone(result.request.auth),
          };
          const warnings = result.warnings ?? [];
          return {
            ...latest,
            draft: nextDraft,
            dirty: true,
            curlWarnings: warnings,
            curlBlocked: result.blocked || warnings.length > 0,
          };
        }),
      );
      setNotice({ kind: "info", message: "已从粘贴的 cURL 载入请求配置" });
    },
    [backend],
  );

  const handleAddMissingVariable = useCallback(
    (varName: string, target: "environment" | "collection") => {
      const currentTab = getActiveTab(workbenchRef.current);
      if (target === "collection" && currentTab && currentTab.kind === "request" && currentTab.collectionId) {
        const collection = collections.find((item) => item.id === currentTab.collectionId);
        if (collection) {
          setWorkbench((state) => {
            const opened = openOrActivateTab(state, createCollectionTab(collection));
            const targetId = opened.activeTabId;
            if (!targetId) return opened;
            return updateTab(opened, targetId, (tab) => {
              if (tab.kind !== "container") return tab;
              if (tab.value.variables.some((v) => v.key === varName)) return tab;
              return {
                ...tab,
                dirty: true,
                value: {
                  ...tab.value,
                  variables: [
                    ...tab.value.variables,
                    { key: varName, value: "", enabled: true, secret: false },
                  ],
                },
              };
            });
          });
          setNotice({ kind: "info", message: `已在集合「${collection.name}」中准备添加变量 ${varName}` });
          return;
        }
      }

      const targetEnv =
        environments.find((env) => env.id === activeEnvironmentId) ?? environments[0] ?? null;
      if (!targetEnv) {
        setSidebarTab("environments");
        setNotice({
          kind: "info",
          message: `当前暂无环境，请先在左侧新建环境后再添加变量 ${varName}。`,
        });
        return;
      }

      setWorkbench((state) => {
        const opened = openOrActivateTab(state, createEnvironmentTab(targetEnv));
        const targetId = opened.activeTabId;
        if (!targetId) return opened;
        return updateTab(opened, targetId, (tab) => {
          if (tab.kind !== "environment") return tab;
          if (tab.draft.variables.some((v) => v.key === varName)) return tab;
          return {
            ...tab,
            dirty: true,
            draft: {
              ...tab.draft,
              variables: [
                ...tab.draft.variables,
                { key: varName, value: "", enabled: true, secret: false },
              ],
            },
          };
        });
      });
      setNotice({ kind: "info", message: `已在环境「${targetEnv.name}」中准备添加变量 ${varName}` });
    },
    [activeEnvironmentId, collections, environments],
  );

  const persistRequest = useCallback(
    async (work: () => Promise<void>, message: string) => {
      if (savingRef.current) return;
      savingRef.current = true;
      setSaving(true);
      try {
        await runAction(work, message);
      } finally {
        savingRef.current = false;
        setSaving(false);
      }
    },
    [runAction],
  );

  const saveRequestTab = useCallback(
    async (tabId: string) => {
      const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!current || current.kind !== "request" || !current.collectionId) {
        return;
      }
      const collectionId = current.collectionId;
      const snapshotDraft = current.draft;
      await persistRequest(async () => {
        const saved = await backend.saveRequest(collectionId, snapshotDraft);
        await reloadWorkspace();
        setWorkbench((state) =>
          updateTab(state, tabId, (latest) =>
            latest.kind === "request" && latest.draft === snapshotDraft
              ? {
                  ...latest,
                  draft: saved,
                  dirty: false,
                  source: "collection",
                  entityKey: `request:${saved.id}`,
                }
              : latest,
          ),
        );
      }, `已保存请求「${snapshotDraft.name}」`);
    },
    [backend, reloadWorkspace, persistRequest],
  );

  const saveRequestTabAs = useCallback(
    async (tabId: string, targetCollectionId: string) => {
      const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!current || current.kind !== "request" || current.curlBlocked) return;
      const snapshotDraft = current.draft;
      const name = snapshotDraft.name.trim() || "未命名请求";
      await persistRequest(async () => {
        const saved = await backend.createRequest({
          collection_id: targetCollectionId,
          name,
          draft: snapshotDraft,
        });
        setWorkbench((state) =>
          updateTab(state, tabId, (latest) => {
            if (latest.kind !== "request" || latest.draft.id !== snapshotDraft.id) {
              return latest;
            }
            const unchanged = latest.draft === snapshotDraft;
            return {
              ...latest,
              entityKey: `request:${saved.id}`,
              draft: unchanged ? saved : { ...latest.draft, id: saved.id },
              collectionId: targetCollectionId,
              source: "collection",
              dirty: !unchanged,
            };
          }),
        );
        await reloadWorkspace();
      }, `已另存请求「${name}」`);
    },
    [backend, reloadWorkspace, persistRequest],
  );

  const isActiveSendForTab = useCallback((tabId: string, seq: number, requestId: string) => {
    const active = activeSendsRef.current.get(tabId);
    return Boolean(active && active.seq === seq && active.requestId === requestId);
  }, []);

  const sendTab = useCallback(
    async (tabId: string) => {
      const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!current || current.kind !== "request") {
        return;
      }
      if (activeSendsRef.current.has(tabId)) return;
      if (!current.draft.url.trim()) {
        setNotice({ kind: "error", message: "请先填写请求 URL。" });
        return;
      }
      if (current.curlBlocked) {
        setNotice({
          kind: "error",
          message: "cURL 导入存在未处理警告，已阻止发送。请先确认警告。",
        });
        return;
      }
      setNotice(null);

      const previousResponseId = current.response.result?.response?.response_id;
      if (previousResponseId) {
        void backend.releaseResponse(previousResponseId).catch(() => undefined);
      }

      const seq = requestSeqRef.current + 1;
      requestSeqRef.current = seq;
      const requestId = current.draft.id;
      activeSendsRef.current.set(tabId, { seq, requestId });

      setWorkbench((state) =>
        updateTab(state, tabId, (tab) =>
          tab.kind === "request"
            ? {
                ...tab,
                response: {
                  loading: true,
                  result: null,
                  error: null,
                  locallyCancelled: false,
                },
              }
            : tab,
        ),
      );

      const args: SendRequestArgs = {
        tab_id: tabId,
        request_seq: seq,
        request_id: requestId,
        request: current.draft,
        collection_id: current.collectionId,
        environment_id: activeEnvironmentId,
        timeout_ms: null,
      };

      try {
        const responseValue = await backend.sendRequest(args);
        if (!isActiveSendForTab(tabId, seq, requestId)) {
          const orphanResponseId = responseValue.result?.response?.response_id;
          if (orphanResponseId) {
            void backend.releaseResponse(orphanResponseId).catch(() => undefined);
          }
          return;
        }
        if (
          !responseValue.accepted ||
          responseValue.request_seq !== seq ||
          responseValue.request_id !== requestId
        ) {
          const orphanResponseId = responseValue.result?.response?.response_id;
          if (orphanResponseId) {
            void backend.releaseResponse(orphanResponseId).catch(() => undefined);
          }
          activeSendsRef.current.delete(tabId);
          setWorkbench((state) =>
            updateTab(state, tabId, (tab) =>
              tab.kind === "request" ? { ...tab, response: IDLE_RESPONSE } : tab,
            ),
          );
          return;
        }
        activeSendsRef.current.delete(tabId);
        if (!responseValue.result) {
          setWorkbench((state) =>
            updateTab(state, tabId, (tab) =>
              tab.kind === "request"
                ? {
                    ...tab,
                    response: {
                      ...IDLE_RESPONSE,
                      error: { kind: "internal", message: "请求未返回结果，请重试。" },
                    },
                  }
                : tab,
            ),
          );
          return;
        }
        setWorkbench((state) =>
          updateTab(state, tabId, (tab) =>
            tab.kind === "request"
              ? {
                  ...tab,
                  response: {
                    loading: false,
                    result: responseValue.result ?? null,
                    error: null,
                    locallyCancelled: false,
                  },
                }
              : tab,
          ),
        );
        void reloadWorkspace().catch(() => undefined);
      } catch (error) {
        if (!isActiveSendForTab(tabId, seq, requestId)) {
          return;
        }
        activeSendsRef.current.delete(tabId);
        setWorkbench((state) =>
          updateTab(state, tabId, (tab) =>
            tab.kind === "request"
              ? {
                  ...tab,
                  response: {
                    loading: false,
                    result: null,
                    error: normalizeError(error),
                    locallyCancelled: false,
                  },
                }
              : tab,
          ),
        );
      }
    },
    [activeEnvironmentId, backend, isActiveSendForTab, reloadWorkspace],
  );

  const cancelTab = useCallback(
    async (tabId: string) => {
      const active = activeSendsRef.current.get(tabId);
      if (!active) {
        return;
      }
      activeSendsRef.current.delete(tabId);
      setWorkbench((state) =>
        updateTab(state, tabId, (tab) =>
          tab.kind === "request"
            ? {
                ...tab,
                response: {
                  loading: false,
                  result: null,
                  error: null,
                  locallyCancelled: true,
                },
              }
            : tab,
        ),
      );
      try {
        await backend.cancelRequest(active.seq, active.requestId, tabId);
      } catch {
        // The UI already reflects cancellation.
      }
    },
    [backend],
  );

  const ackCurlWarnings = useCallback((tabId: string) => {
    setWorkbench((state) =>
      updateTab(state, tabId, (tab) =>
        tab.kind === "request" ? { ...tab, curlBlocked: false } : tab,
      ),
    );
  }, []);

  const handleCurlImported = useCallback((result: CurlImportDto) => {
    setWorkbench((state) => openOrActivateTab(state, createCurlRequestTab(result)));
  }, []);

  // ---------------------------------------------------------------------
  // Container & Environment tab actions
  // ---------------------------------------------------------------------

  const updateContainerTab = useCallback(
    (tabId: string, patch: Partial<Collection & Folder>) => {
      setWorkbench((state) =>
        updateTab(state, tabId, (tab) =>
          tab.kind === "container"
            ? { ...tab, value: { ...tab.value, ...patch }, dirty: true }
            : tab,
        ),
      );
    },
    [],
  );

  const saveContainerTab = useCallback(
    async (tabId: string) => {
      const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!current || current.kind !== "container") {
        return;
      }
      const snapshotValue = current.value;
      await runAction(async () => {
        const latestCollection = await backend.getCollection(current.collectionId);
        if (current.target === "collection") {
          const saved = await backend.saveCollection({
            ...latestCollection,
            name: snapshotValue.name,
            description: snapshotValue.description,
            variables: snapshotValue.variables,
            auth: snapshotValue.auth,
            scripts: snapshotValue.scripts,
          });
          setWorkbench((state) =>
            updateTab(state, tabId, (latest) =>
              latest.kind === "container" && latest.value === snapshotValue
                ? { ...latest, value: saved, dirty: false }
                : latest,
            ),
          );
        } else if (current.folderId) {
          const latestFolder = findFolderInCollection(latestCollection, current.folderId);
          if (!latestFolder) {
            throw {
              kind: "not_found",
              message: `文件夹不存在: ${current.folderId}`,
            } as KitepostError;
          }
          const saved = await backend.saveFolder(current.collectionId, {
            ...latestFolder,
            name: snapshotValue.name,
            description: snapshotValue.description,
            variables: snapshotValue.variables,
            auth: snapshotValue.auth,
            scripts: snapshotValue.scripts,
          });
          setWorkbench((state) =>
            updateTab(state, tabId, (latest) =>
              latest.kind === "container" && latest.value === snapshotValue
                ? { ...latest, value: saved, dirty: false }
                : latest,
            ),
          );
        }
        await reloadWorkspace();
      }, "已保存");
    },
    [backend, reloadWorkspace, runAction],
  );

  const deleteContainerTab = useCallback(
    async (tabId: string) => {
      const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!current || current.kind !== "container") {
        return;
      }
      await runAction(async () => {
        if (current.target === "collection") {
          await backend.deleteCollection(current.collectionId);
        } else if (current.folderId) {
          await backend.deleteFolder(current.collectionId, current.folderId);
        }
        await refreshAfterDelete();
      });
    },
    [backend, refreshAfterDelete, runAction],
  );

  const updateEnvironmentTab = useCallback((tabId: string, draft: Environment) => {
    setWorkbench((state) =>
      updateTab(state, tabId, (tab) =>
        tab.kind === "environment" ? { ...tab, draft, dirty: true } : tab,
      ),
    );
  }, []);

  const saveEnvironmentTab = useCallback(
    async (tabId: string) => {
      const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!current || current.kind !== "environment") return;
      const snapshotDraft = current.draft;
      await runAction(async () => {
        const saved = await backend.saveEnvironment(snapshotDraft);
        await reloadWorkspace();
        setWorkbench((state) =>
          updateTab(state, tabId, (latest) =>
            latest.kind === "environment" && latest.draft === snapshotDraft
              ? { ...latest, draft: saved, dirty: false }
              : latest,
          ),
        );
      }, `已保存环境「${snapshotDraft.name}」`);
    },
    [backend, reloadWorkspace, runAction],
  );

  // ---------------------------------------------------------------------
  // Derived view data
  // ---------------------------------------------------------------------

  const requestEditorContext = useMemo(() => {
    if (!activeTab || activeTab.kind !== "request") {
      return null;
    }
    const collection = activeTab.collectionId
      ? collections.find((item) => item.id === activeTab.collectionId) ?? null
      : null;
    if (!collection) {
      const effective =
        activeTab.draft.auth.type === "inherit"
          ? ({ type: "none" } as const)
          : activeTab.draft.auth;
      const variableScope = resolveScopeMap({
        environments,
        activeEnvironmentId,
      });
      return { effective, inheritLabel: "上级配置", variableScope };
    }
    const context = findRequestContext(collection, activeTab.draft.id);
    const folders = context?.folders ?? [];
    const effective = effectiveAuth(collection, folders, activeTab.draft);
    const variableScope = resolveScopeMap({
      environments,
      activeEnvironmentId,
      collection,
      folders,
    });
    return { effective, inheritLabel: "上级配置", variableScope };
  }, [activeEnvironmentId, activeTab, collections, environments]);

  const containerAuthContext = useMemo(() => {
    if (!activeTab || activeTab.kind !== "container") {
      return {
        effective: { type: "none" } as const,
        variableScope: resolveScopeMap({ environments, activeEnvironmentId }),
      };
    }
    const collection = collections.find((item) => item.id === activeTab.collectionId) ?? null;
    if (activeTab.target === "collection") {
      return {
        effective: { type: "none" } as const,
        variableScope: resolveScopeMap({
          environments,
          activeEnvironmentId,
          collection: activeTab.value as Collection,
        }),
      };
    }
    const folder = activeTab.value as Folder;
    if (!collection) {
      return {
        effective:
          folder.auth.type === "inherit" ? ({ type: "none" } as const) : folder.auth,
        variableScope: resolveScopeMap({ environments, activeEnvironmentId, folders: [folder] }),
      };
    }
    const chain = findFolderChain(collection, folder.id) ?? [folder];
    return {
      effective: effectiveFolderAuth(collection, folder),
      variableScope: resolveScopeMap({
        environments,
        activeEnvironmentId,
        collection,
        folders: chain,
      }),
    };
  }, [activeEnvironmentId, activeTab, collections, environments]);

  const quickViewVariables = useMemo<ResolvedVariable[]>(() => {
    const scope =
      requestEditorContext?.variableScope ??
      resolveScopeMap({ environments, activeEnvironmentId });
    return Array.from(scope.values());
  }, [activeEnvironmentId, environments, requestEditorContext]);

  const activeEnvironment = useMemo(
    () => environments.find((env) => env.id === activeEnvironmentId) ?? null,
    [activeEnvironmentId, environments],
  );

  const dirtyEnvironmentIds = useMemo(() => {
    const ids = new Set<string>();
    for (const tab of workbench.tabs) {
      if (tab.kind === "environment" && tab.dirty) {
        ids.add(tab.environmentId);
      }
    }
    return ids;
  }, [workbench.tabs]);

  const selectedEnvironmentId =
    activeTab && activeTab.kind === "environment" ? activeTab.environmentId : null;

  // ---------------------------------------------------------------------
  // Unified global shortcuts
  // ---------------------------------------------------------------------

  const anyOtherModalOpen = Boolean(
    confirmation || showImportExport || showCurlImport || showCurlExport || showSettings || showCookieManager,
  );

  const handleShortcutSendOrCancel = useCallback(() => {
    const current = getActiveTab(workbenchRef.current);
    if (!current || current.kind !== "request") return;
    if (current.response.loading) {
      void cancelTab(current.id);
    } else if (!current.curlBlocked) {
      void sendTab(current.id);
    }
  }, [cancelTab, sendTab]);

  const handleShortcutSave = useCallback(() => {
    const current = getActiveTab(workbenchRef.current);
    if (!current) return;
    if (current.kind === "request") {
      if (savingRef.current || current.curlBlocked) return;
      if (current.collectionId) {
        void saveRequestTab(current.id);
      } else {
        const selectedTarget =
          document.querySelector<HTMLSelectElement>('select[aria-label="保存到集合"]')?.value ||
          collections[0]?.id;
        if (selectedTarget) {
          void saveRequestTabAs(current.id, selectedTarget);
        }
      }
    } else if (current.kind === "container") {
      void saveContainerTab(current.id);
    } else if (current.kind === "environment") {
      void saveEnvironmentTab(current.id);
    }
  }, [collections, saveContainerTab, saveEnvironmentTab, saveRequestTab, saveRequestTabAs]);

  const handleShortcutFocusUrl = useCallback(() => {
    const input = document.querySelector<HTMLInputElement>(".request-editor .url-input");
    if (input) {
      input.focus();
      input.select();
    }
  }, []);

  const handleShortcutCloseTab = useCallback(() => {
    const activeId = workbenchRef.current.activeTabId;
    if (activeId) {
      requestCloseTabs("single", activeId);
    }
  }, [requestCloseTabs]);

  useShortcuts({
    enabled: workspaceLoaded && !initError,
    modalOpen: anyOtherModalOpen,
    commandPaletteOpen: showCommandPalette,
    onToggleCommandPalette: () => setShowCommandPalette((open) => !open),
    onNewRequest: newRequest,
    onCloseActiveTab: handleShortcutCloseTab,
    onNextTab: () => setWorkbench((state) => cycleTab(state, 1)),
    onPrevTab: () => setWorkbench((state) => cycleTab(state, -1)),
    onFocusUrl: handleShortcutFocusUrl,
    onSendOrCancel: handleShortcutSendOrCancel,
    onSaveCurrent: handleShortcutSave,
    onToggleSidebar: toggleSidebarCollapsed,
    onToggleSplitDirection: toggleSplitDirection,
    onOpenSettings: () => openSettingsModal("network"),
  });

  useEffect(() => {
    if (notice?.kind !== "info") return;
    const timer = window.setTimeout(() => setNotice(null), 3500);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const activeRequestTab: RequestTab | null =
    activeTab && activeTab.kind === "request" ? activeTab : null;

  const ui = appPrefs.ui;

  return (
    <main className="app-shell">
      <header className="app-header">
        <div className="header-left">
          <div className="brand">
            <svg aria-hidden="true" width="26" height="28" viewBox="0 0 30 32" fill="none">
              <path d="M2 10 17 1l11 8-14 16Z" fill="#2563eb" />
              <path d="M17 1 14 25 28 9Z" fill="#60a5fa" />
              <path d="m2 10 12 3 14-4M14 13l3-12" stroke="white" strokeWidth="1.6" />
              <path
                d="M14 25c-3 6-7 1-10 5"
                stroke="#2563eb"
                strokeWidth="2"
                strokeLinecap="round"
              />
            </svg>
            <h1 title={dataDir}>
              <button
                type="button"
                aria-label="返回工作区首页"
                onClick={() => setWorkbench((state) => activateTab(state, null))}
              >
                Kitepost
              </button>
            </h1>
          </div>

          <button
            type="button"
            className="secondary-button small icon-button"
            aria-label={ui.sidebar_collapsed ? "展开侧栏" : "折叠侧栏"}
            aria-pressed={!ui.sidebar_collapsed}
            title={`${ui.sidebar_collapsed ? "展开侧栏" : "折叠侧栏"} (${formatShortcut("Mod+B")})`}
            onClick={toggleSidebarCollapsed}
          >
            {ui.sidebar_collapsed ? "▸ 侧栏" : "◂ 侧栏"}
          </button>

          <button
            type="button"
            className="command-trigger"
            aria-label="打开命令面板"
            title={`命令面板 (${formatShortcut("Mod+K")})`}
            disabled={!workspaceLoaded || !!initError}
            onClick={() => setShowCommandPalette(true)}
          >
            <span className="command-trigger-label">搜索或命令…</span>
            <kbd className="shortcut-kbd">{formatShortcut("Mod+K")}</kbd>
          </button>
        </div>

        <div className="header-controls">
          <button
            type="button"
            className="primary-button small"
            title={`新建临时请求 (${formatShortcut("Mod+N")})`}
            onClick={newRequest}
            disabled={!workspaceLoaded || !!initError}
          >
            ＋ 新请求
          </button>

          <div className="header-env-group" ref={quickVarsRef}>
            <label className="header-env">
              <span>环境</span>
              <select
                aria-label="环境切换器"
                value={activeEnvironmentId ?? ""}
                onChange={(event) => void changeEnvironment(event.target.value || null)}
              >
                <option value="">无环境</option>
                {environments.map((environment) => (
                  <option key={environment.id} value={environment.id}>
                    {environment.name}
                  </option>
                ))}
              </select>
            </label>
            <button
              type="button"
              className="secondary-button small icon-button"
              aria-label="快速查看当前环境变量"
              aria-expanded={showQuickVars}
              title="快速查看当前作用域变量（只读且敏感脱敏）"
              onClick={() => setShowQuickVars((open) => !open)}
            >
              变量
            </button>
            {showQuickVars && (
              <div
                className="quick-vars-popover"
                role="region"
                aria-label="当前环境变量快查"
                data-testid="quick-vars-popover"
              >
                <div className="quick-vars-header">
                  <strong>
                    {activeEnvironment ? `环境：${activeEnvironment.name}` : "未选择活动环境"}
                  </strong>
                  <div className="button-row">
                    {activeEnvironment && (
                      <button
                        type="button"
                        className="link-button"
                        onClick={() => {
                          setShowQuickVars(false);
                          openEnvironmentTab(activeEnvironment);
                        }}
                      >
                        在主区编辑
                      </button>
                    )}
                    <button
                      type="button"
                      className="link-button"
                      onClick={() => setShowQuickVars(false)}
                    >
                      关闭
                    </button>
                  </div>
                </div>
                {quickViewVariables.length === 0 ? (
                  <p className="muted">当前作用域暂无已启用变量。</p>
                ) : (
                  <table className="quick-vars-table">
                    <thead>
                      <tr>
                        <th>变量名</th>
                        <th>值（只读）</th>
                        <th>来源</th>
                      </tr>
                    </thead>
                    <tbody>
                      {quickViewVariables.map((entry) => {
                        const preview = getSafePreviewValue(entry);
                        return (
                          <tr key={`${entry.sourceKind}:${entry.key}`}>
                            <td>
                              <code>{entry.key}</code>
                            </td>
                            <td className="quick-vars-value">
                              {preview.redacted && <span className="var-secret-pill">敏感</span>}
                              <code>{preview.text}</code>
                            </td>
                            <td>
                              <span className={`var-source-pill ${entry.sourceKind}`}>
                                {sourceKindShortLabel(entry.sourceKind)}
                              </span>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                )}
              </div>
            )}
          </div>

          <button
            type="button"
            className="secondary-button small"
            onClick={() => setShowCurlImport(true)}
          >
            导入 cURL
          </button>
          <button
            type="button"
            className="secondary-button small"
            onClick={() => setShowImportExport(true)}
          >
            导入/导出
          </button>
          <button
            type="button"
            className="secondary-button small run-toggle"
            aria-controls="batch-runner"
            aria-pressed={runVisible}
            onClick={() => setRunVisible((visible) => !visible)}
          >
            批量运行
          </button>
          <button
            type="button"
            className="secondary-button small"
            aria-label="打开 Cookie 管理器"
            onClick={() => setShowCookieManager(true)}
          >
            Cookie
          </button>
          <button
            type="button"
            className="secondary-button small theme-toggle"
            aria-label={`切换主题（当前：${themeModeLabel(ui.theme)}）`}
            title={`切换主题（当前：${themeModeLabel(ui.theme)}）`}
            data-testid="theme-toggle"
            onClick={cycleThemeMode}
          >
            {themeModeLabel(ui.theme)}
          </button>
          <button
            type="button"
            className="secondary-button small"
            aria-label="工作区设置"
            title={`工作区设置 (${formatShortcut("Mod+,")})`}
            onClick={() => openSettingsModal("network")}
          >
            设置
          </button>
          <button
            type="button"
            title={dataDir || "切换本地工作区"}
            aria-label="切换本地工作区"
            className="workspace-pill"
            onClick={() => openSettingsModal("workspace")}
          >
            {dataDir ? workspaceDisplayName(dataDir) : "本地工作区"}
          </button>
        </div>
      </header>

      {initError && (
        <div className="banner error global-banner" role="alert">
          <strong>{errorKindLabel(initError)}</strong>
          <p>{initError.message}</p>
        </div>
      )}

      {notice && (
        <div
          className={`banner ${notice.kind === "error" ? "error" : "success"} global-banner`}
          role={notice.kind === "error" ? "alert" : "status"}
          data-testid="app-notice"
        >
          <span>{notice.message}</span>
          <button type="button" className="link-button" onClick={() => setNotice(null)}>
            知道了
          </button>
        </div>
      )}

      {warnings.length > 0 && (
        <div className="banner warning global-banner" role="status">
          工作区存在 {warnings.length} 个未知字段：
          {warnings
            .slice(0, 3)
            .map((warning) => `${warning.source} ${warning.path}`)
            .join("；")}
        </div>
      )}

      {!workspaceLoaded ? (
        <div className="loading-screen" role="status">
          正在加载本地工作区…
        </div>
      ) : (
        <div className="workspace-body">
          {!ui.sidebar_collapsed && (
            <>
              <div
                className="sidebar-container"
                style={{ width: `${ui.sidebar_width}px` }}
                data-testid="sidebar-container"
              >
                <Sidebar
                  activeTab={sidebarTab}
                  onTabChange={setSidebarTab}
                  collections={collections}
                  environments={environments}
                  activeEnvironmentId={activeEnvironmentId}
                  history={history}
                  selectedKey={selectedKey}
                  onOpenRequest={openRequest}
                  onSelectCollection={openCollection}
                  onSelectFolder={openFolder}
                  onCreateCollection={handleCreateCollection}
                  onRenameCollection={handleRenameCollection}
                  onDeleteCollection={askDeleteCollection}
                  onCreateFolder={handleCreateFolder}
                  onCreateRequest={handleCreateRequest}
                  onRenameItem={handleRenameItem}
                  onDuplicateItem={handleDuplicateItem}
                  onMoveItem={handleMoveItem}
                  onDeleteItem={askDeleteItem}
                  onRunCollection={handleRunCollectionFromSidebar}
                  onOpenHistory={openHistoryEntry}
                  onClearHistory={askClearHistory}
                  onCreateEnvironment={handleCreateEnvironment}
                  onSaveEnvironment={handleSaveEnvironment}
                  onDeleteEnvironment={askDeleteEnvironment}
                  onOpenEnvironment={openEnvironmentTab}
                  onSetActiveEnvironment={changeEnvironment}
                  onDuplicateEnvironment={handleDuplicateEnvironment}
                  selectedEnvironmentId={selectedEnvironmentId}
                  dirtyEnvironmentIds={dirtyEnvironmentIds}
                />
              </div>
              <SidebarResizer
                width={ui.sidebar_width}
                onChangeWidth={(width) => updateUiPrefs({ sidebar_width: width }, false)}
                onCommitWidth={(width) => updateUiPrefs({ sidebar_width: width }, true)}
              />
            </>
          )}

          <div className="workbench-area">
            <TabBar
              tabs={workbench.tabs}
              activeTabId={workbench.activeTabId}
              splitDirection={ui.split_direction}
              showSplitToggle={Boolean(activeRequestTab)}
              onActivate={(tabId) => setWorkbench((state) => activateTab(state, tabId))}
              onNewRequest={newRequest}
              onRequestClose={requestCloseTabs}
              onToggleSplitDirection={toggleSplitDirection}
            />

            <section className="main-panel">
              {!activeTab && (
                <div className="empty-state-scroll">
                  <div className="empty-state">
                    <h2>{collections.length || history.length ? "继续调试" : "发送第一个请求"}</h2>
                    <p>直接输入 URL 试发请求，也可以导入 cURL 或 Postman 集合，或按快捷键唤起命令面板。</p>
                    <div className="button-row empty-state-actions">
                      <button
                        type="button"
                        className="primary-button"
                        onClick={newRequest}
                        disabled={!!initError}
                      >
                        新建临时请求 <kbd>{formatShortcut("Mod+N")}</kbd>
                      </button>
                      <button
                        type="button"
                        className="secondary-button"
                        onClick={() => setShowCommandPalette(true)}
                        disabled={!!initError}
                      >
                        命令面板 <kbd>{formatShortcut("Mod+K")}</kbd>
                      </button>
                    </div>
                    {history.length > 0 && sidebarTab !== "history" && (
                      <section className="recent-requests" aria-label="最近请求">
                        <h3>最近请求</h3>
                        <p>点击打开历史草稿，不会自动发送。</p>
                        {history.slice(0, 5).map((entry) => (
                          <button
                            key={entry.id}
                            type="button"
                            onClick={() => openHistoryEntry(entry)}
                          >
                            <span
                              className={`method-tag method-${entry.request.method.toLowerCase()}`}
                            >
                              {entry.request.method}
                            </span>
                            <span title={entry.request_path}>{entry.request_path}</span>
                            <span>{formatTimestamp(entry.sent_at_ms)}</span>
                          </button>
                        ))}
                      </section>
                    )}
                    <p className="shortcut-hint">
                      {formatShortcut("Mod+K")} 命令面板 · {formatShortcut("Mod+Enter")} 发送 ·{" "}
                      {formatShortcut("Mod+S")} 保存 · {formatShortcut("Mod+W")} 关闭标签 ·{" "}
                      {formatShortcut("Mod+\\")} 切换分栏
                    </p>
                  </div>
                </div>
              )}

              {activeTab && activeTab.kind === "container" && (
                <div className="pane-scroll">
                  <ContainerEditor
                    key={activeTab.id}
                    kind={activeTab.target}
                    name={activeTab.value.name}
                    description={activeTab.value.description ?? ""}
                    variables={activeTab.value.variables}
                    auth={activeTab.value.auth}
                    scripts={activeTab.value.scripts}
                    effectiveAuthValue={containerAuthContext.effective}
                    inheritLabel="上级配置"
                    variableScope={containerAuthContext.variableScope}
                    dirty={activeTab.dirty}
                    onChangeName={(name) => updateContainerTab(activeTab.id, { name })}
                    onChangeDescription={(description) =>
                      updateContainerTab(activeTab.id, { description })
                    }
                    onChangeVariables={(variables) =>
                      updateContainerTab(activeTab.id, { variables })
                    }
                    onChangeAuth={(auth) => updateContainerTab(activeTab.id, { auth })}
                    onChangeScripts={(scripts) => updateContainerTab(activeTab.id, { scripts })}
                    onSave={() => void saveContainerTab(activeTab.id)}
                    onDelete={() =>
                      confirmRemoval(
                        activeTab.value.name,
                        () => void deleteContainerTab(activeTab.id),
                        true,
                      )
                    }
                  />
                </div>
              )}

              {activeTab && activeTab.kind === "environment" && (
                <div className="pane-scroll">
                  <EnvironmentWorkspace
                    key={activeTab.id}
                    environment={activeTab.draft}
                    dirty={activeTab.dirty}
                    isActive={activeEnvironmentId === activeTab.environmentId}
                    saving={saving}
                    onChange={(draft) => updateEnvironmentTab(activeTab.id, draft)}
                    onSave={() => saveEnvironmentTab(activeTab.id)}
                    onDelete={() => askDeleteEnvironment(activeTab.environmentId)}
                    onDuplicate={() => handleDuplicateEnvironment(activeTab.draft)}
                    onSetActive={() => changeEnvironment(activeTab.environmentId)}
                  />
                </div>
              )}

              {activeRequestTab && requestEditorContext && (
                <SplitPane
                  direction={ui.split_direction}
                  ratio={ui.split_ratio}
                  onChangeRatio={(ratio) => updateUiPrefs({ split_ratio: ratio }, false)}
                  onCommitRatio={(ratio) => updateUiPrefs({ split_ratio: ratio }, true)}
                  first={
                    <div className="pane-scroll request-pane">
                      <RequestEditor
                        key={activeRequestTab.id}
                        draft={activeRequestTab.draft}
                        collectionId={activeRequestTab.collectionId}
                        draftKind={activeRequestTab.source}
                        dirty={activeRequestTab.dirty}
                        collections={collections}
                        effectiveAuthValue={requestEditorContext.effective}
                        inheritLabel={requestEditorContext.inheritLabel}
                        workspaceSettings={settings}
                        variableScope={requestEditorContext.variableScope}
                        onAddMissingVariable={handleAddMissingVariable}
                        canAddToEnvironment={environments.length > 0}
                        loading={activeRequestTab.response.loading}
                        saving={saving}
                        shortcutsEnabled={false}
                        curlWarnings={activeRequestTab.curlWarnings}
                        curlBlocked={activeRequestTab.curlBlocked}
                        onChange={(draft) => patchRequestTab(activeRequestTab.id, draft)}
                        onPickFile={(index) => void pickMultipartFile(activeRequestTab.id, index)}
                        onPickBinaryFile={() => void pickBinaryFile(activeRequestTab.id)}
                        onImportCurlPaste={(cmd) =>
                          handlePasteCurlInTab(activeRequestTab.id, cmd)
                        }
                        onSend={() => void sendTab(activeRequestTab.id)}
                        onCancel={() => void cancelTab(activeRequestTab.id)}
                        onSave={() => void saveRequestTab(activeRequestTab.id)}
                        onSaveAs={(target) => void saveRequestTabAs(activeRequestTab.id, target)}
                        onAckCurlWarnings={() => ackCurlWarnings(activeRequestTab.id)}
                        onExportCurl={() => setShowCurlExport(true)}
                      />
                    </div>
                  }
                  second={
                    <div className="pane-scroll response-pane">
                      <ResponsePanel
                        key={activeRequestTab.id}
                        state={activeRequestTab.response}
                        onCancel={() => void cancelTab(activeRequestTab.id)}
                        backend={backend}
                        responseWrap={ui.response_wrap}
                        onToggleWrap={(wrap) => updateUiPrefs({ response_wrap: wrap }, true)}
                        onOpenCookieManager={() => setShowCookieManager(true)}
                      />
                    </div>
                  }
                />
              )}
            </section>
          </div>

          <div className="run-drawer" hidden={!runVisible} data-testid="run-drawer">
            <div className="run-drawer-header">
              <span>批量运行抽屉</span>
              <button
                type="button"
                className="secondary-button small"
                aria-label="收起批量运行面板"
                onClick={() => setRunVisible(false)}
              >
                收起
              </button>
            </div>
            <RunPanel
              key={`${dataDir}#${workspaceEpoch}`}
              backend={backend}
              collections={collections}
              environments={environments}
              activeEnvironmentId={activeEnvironmentId}
              externalTrigger={externalRunTrigger}
              onFinished={() => {
                void reloadWorkspace().catch(() => undefined);
              }}
            />
          </div>
        </div>
      )}

      {showCommandPalette && (
        <CommandPalette
          collections={collections}
          environments={environments}
          activeEnvironmentId={activeEnvironmentId}
          themeMode={ui.theme}
          splitDirection={ui.split_direction}
          sidebarCollapsed={ui.sidebar_collapsed}
          runVisible={runVisible}
          onClose={() => setShowCommandPalette(false)}
          onOpenRequest={openRequest}
          onOpenCollection={openCollection}
          onOpenFolder={openFolder}
          onOpenEnvironment={openEnvironmentTab}
          onSelectEnvironment={(envId) => void changeEnvironment(envId)}
          onNewRequest={newRequest}
          onSetTheme={setThemeMode}
          onToggleSplitDirection={toggleSplitDirection}
          onToggleSidebar={toggleSidebarCollapsed}
          onToggleRunDrawer={() => setRunVisible((visible) => !visible)}
          onOpenSettings={() => openSettingsModal("network")}
          onOpenImportExport={() => setShowImportExport(true)}
          onOpenCurlImport={() => setShowCurlImport(true)}
          onOpenCookieManager={() => setShowCookieManager(true)}
        />
      )}

      {showSettings && (
        <SettingsModal
          backend={backend}
          settings={settings}
          appPrefs={appPrefs}
          dataDir={dataDir}
          initialTab={settingsInitialTab}
          onSaveSettings={handleSaveSettings}
          onUpdateUiPrefs={updateUiPrefs}
          onSetTheme={setThemeMode}
          onSetSplitDirection={setSplitDirection}
          onToggleSidebar={toggleSidebarCollapsed}
          onResetLayout={resetLayout}
          onSwitchWorkspace={(path) => requestWorkspaceSwitch(path)}
          onResetDefaultWorkspace={() => requestWorkspaceSwitch(null)}
          onOpenCookieManager={() => setShowCookieManager(true)}
          onClose={() => setShowSettings(false)}
        />
      )}

      {showCookieManager && (
        <CookieManagerModal backend={backend} onClose={() => setShowCookieManager(false)} />
      )}

      {showImportExport && (
        <ImportExportDialog
          onClose={() => setShowImportExport(false)}
          backend={backend}
          collections={collections}
          environments={environments}
          selectedCollectionId={
            activeTab && (activeTab.kind === "container" || activeTab.kind === "request")
              ? activeTab.collectionId
              : null
          }
          selectedEnvironmentId={activeEnvironmentId}
          onWorkspaceChanged={async () => {
            await reloadWorkspace();
          }}
        />
      )}

      {showCurlImport && (
        <CurlImportDialog
          onClose={() => setShowCurlImport(false)}
          backend={backend}
          onImported={handleCurlImported}
        />
      )}

      {showCurlExport && (
        <CodeSnippetDialog
          onClose={() => setShowCurlExport(false)}
          backend={backend}
          request={activeRequestTab ? activeRequestTab.draft : null}
          collectionId={activeRequestTab?.collectionId ?? null}
          environmentId={activeEnvironmentId}
        />
      )}

      {confirmation && (
        <ConfirmDialog
          value={confirmation}
          onClose={() => {
            setConfirmation(null);
            // ConfirmDialog invokes onClose() synchronously right before value.proceed().
            // Defer cancel resolution to a microtask so proceed() clears the ref first.
            queueMicrotask(() => {
              const cancel = pendingConfirmCancelRef.current;
              pendingConfirmCancelRef.current = null;
              cancel?.();
            });
          }}
        />
      )}
    </main>
  );
}
