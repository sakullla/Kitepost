import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { tauriBackend, type Backend } from "./backend";
import { ActivityBar } from "./components/ActivityBar";
import { CodeSnippetDialog } from "./components/CodeSnippetDialog";
import { CommandPalette } from "./components/CommandPalette";
import { ContainerEditor } from "./components/ContainerEditor";
import { CookieManagerModal } from "./components/CookieManagerModal";
import { CurlImportDialog } from "./components/CurlDialogs";
import { DropImportOverlay } from "./components/DropImportOverlay";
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
import { StatusBar } from "./components/StatusBar";
import { TabBar } from "./components/TabBar";
import { TopBar } from "./components/TopBar";
import { WelcomeCanvas } from "./components/WelcomeCanvas";
import { X } from "./components/ui/Icons";
import { SaveRequestModal, type SaveRequestTarget } from "./components/ui/SaveRequestModal";
import { ToastHost, type ToastItem } from "./components/ui/ToastHost";
import { useShortcuts } from "./hooks/useShortcuts";
import {
  clone,
  effectiveAuth,
  errorKindLabel,
  findFolderInCollection,
  findRequestContext,
  findRequestInCollection,
  itemToFolder,
  itemToRequest,
  newId,
  normalizeError,
} from "./lib";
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
  duplicateRequestTab,
  getActiveTab,
  getCloseTargetIds,
  getDirtyTabs,
  getTabTitle,
  openOrActivateTab,
  pruneDeletedTabs,
  pushResponseSnapshot,
  removeTabs,
  reorderTabs,
  restoreWorkspaceSession,
  serializeWorkspaceSession,
  syncCleanTabsWithWorkspace,
  togglePinTab,
  updateTab,
  type CloseTabScope,
  type RequestTab,
  type WorkbenchState,
  type WorkbenchTab,
} from "./state/workbench";
import {
  DEFAULT_APP_PREFS,
  DEFAULT_UI_PREFS,
  applyDensity,
  applyTheme,
  clampSidebarWidth,
  clampSplitRatio,
  getInitialDensity,
  getInitialThemeMode,
  getInitialThemePreset,
  nextDensity,
  nextThemeMode,
  normalizeAppPreferences,
  presetColorScheme,
  subscribeSystemTheme,
  writeCachedDensity,
  writeCachedThemeMode,
  writeCachedThemePreset,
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
  ThemePreset,
  UiDensity,
  UiPreferences,
  UnknownFieldWarning,
  WebDavConfigDto,
  WebDavStatusDto,
  WorkspaceSnapshot,
} from "./types";
import { syncPathParamsWithUrl } from "./urlQuery";
import { buildAssertionSnippet } from "./utils/jsonPath";
import { resolveScopeMap, type ResolvedVariable } from "./variables";

function normalizeRequestForExecution(request: Request): Request {
  if (!request.path_params?.some((param) => !param.enabled)) {
    return request;
  }
  return {
    ...request,
    path_params: syncPathParamsWithUrl(request.url, request.path_params),
  };
}

interface SaveModalState {
  title: string;
  draft: Request;
  sourceTabId?: string | null;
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
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [cookieCount, setCookieCount] = useState(0);
  const [webdavStatus, setWebdavStatus] = useState<WebDavStatusDto | null>(null);
  const webdavConfigRef = useRef<WebDavConfigDto | null>(null);
  const autoSyncTimerRef = useRef<number | null>(null);
  const workspaceGenRef = useRef(0);

  const [appPrefs, setAppPrefs] = useState<AppPreferences>(() => ({
    ...DEFAULT_APP_PREFS,
    ui: {
      ...DEFAULT_UI_PREFS,
      theme: getInitialThemeMode(),
      theme_preset: getInitialThemePreset(),
      density: getInitialDensity(),
    },
  }));
  const appPrefsRef = useRef<AppPreferences>(appPrefs);
  appPrefsRef.current = appPrefs;

  const [sidebarTab, setSidebarTab] = useState<SidebarTab>("collections");
  const [workbench, setWorkbench] = useState<WorkbenchState>(createWorkbenchState);
  const workbenchRef = useRef<WorkbenchState>(workbench);
  workbenchRef.current = workbench;

  // Session persistence guards so we never overwrite saved tabs before restore completes.
  const sessionReadyDirRef = useRef<string | null>(null);
  const lastSavedSessionSigRef = useRef<string>("");

  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [runVisible, setRunVisible] = useState(false);
  const [externalRunTrigger, setExternalRunTrigger] = useState<ExternalRunTrigger | null>(null);
  const runTriggerCounterRef = useRef(0);
  const [saving, setSaving] = useState(false);
  const [showImportExport, setShowImportExport] = useState(false);
  const [importExportPreset, setImportExportPreset] = useState<{
    collectionId: string;
    folderId: string | null;
    autoExportMarkdown: boolean;
  } | null>(null);
  const [showCurlImport, setShowCurlImport] = useState(false);
  const [showCurlExport, setShowCurlExport] = useState(false);
  const [showCommandPalette, setShowCommandPalette] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [settingsInitialTab, setSettingsInitialTab] = useState<SettingsTab>("network");
  const [showCookieManager, setShowCookieManager] = useState(false);
  const [saveModal, setSaveModal] = useState<SaveModalState | null>(null);

  const pushToast = useCallback((kind: ToastItem["kind"], message: string) => {
    const id = newId();
    setToasts((prev) => [...prev.slice(-3), { id, kind, message }]);
  }, []);

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const clearToasts = useCallback(() => {
    setToasts([]);
  }, []);

  const openSettingsModal = useCallback((tab: SettingsTab = "network") => {
    setSettingsInitialTab(tab);
    setShowSettings(true);
  }, []);

  const openImportExportDialog = useCallback(
    (preset?: { collectionId: string; folderId: string | null; autoExportMarkdown?: boolean }) => {
      setImportExportPreset(
        preset
          ? {
              collectionId: preset.collectionId,
              folderId: preset.folderId,
              autoExportMarkdown: preset.autoExportMarkdown ?? false,
            }
          : null,
      );
      setShowImportExport(true);
    },
    [],
  );

  const cancelPendingAutoSync = useCallback(() => {
    if (autoSyncTimerRef.current !== null) {
      window.clearTimeout(autoSyncTimerRef.current);
      autoSyncTimerRef.current = null;
    }
  }, []);

  const refreshAuxiliaryStatus = useCallback(() => {
    const gen = workspaceGenRef.current;
    if (typeof backend.listCookies === "function") {
      void backend
        .listCookies()
        .then((list) => {
          if (workspaceGenRef.current !== gen) return;
          setCookieCount(Array.isArray(list) ? list.length : 0);
        })
        .catch(() => undefined);
    }
    if (typeof backend.getWebDavStatus === "function") {
      void backend
        .getWebDavStatus()
        .then((status) => {
          if (workspaceGenRef.current !== gen) return;
          setWebdavStatus(status);
        })
        .catch(() => undefined);
    }
    if (typeof backend.getWebDavConfig === "function") {
      void backend
        .getWebDavConfig()
        .then((cfg) => {
          if (workspaceGenRef.current !== gen) return;
          webdavConfigRef.current = cfg;
        })
        .catch(() => undefined);
    }
  }, [backend]);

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
    if (seq === reloadSeq.current) {
      applyWorkspace(snapshot);
      refreshAuxiliaryStatus();
    }
    return snapshot;
  }, [backend, applyWorkspace, refreshAuxiliaryStatus]);

  const runAutoWebDavSync = useCallback(
    async (expectedGen?: number) => {
      const gen = expectedGen ?? workspaceGenRef.current;
      if (workspaceGenRef.current !== gen) return;
      const cfg = webdavConfigRef.current;
      if (!cfg || !cfg.enabled || !cfg.remote_url.trim()) return;
      try {
        const outcome = await backend.syncWebDav("bidirectional");
        if (workspaceGenRef.current !== gen) return;
        if (outcome.status === "conflict") {
          pushToast(
            "warning",
            `WebDAV 检测到 ${outcome.conflicts.length} 项冲突，请在「同步」设置中裁决`,
          );
        } else if (
          outcome.downloaded_collections > 0 ||
          outcome.downloaded_environments > 0 ||
          outcome.deleted_local > 0
        ) {
          await reloadWorkspace();
          if (workspaceGenRef.current !== gen) return;
        }
        if (typeof backend.getWebDavStatus === "function") {
          const nextStatus = await backend.getWebDavStatus();
          if (workspaceGenRef.current === gen) {
            setWebdavStatus(nextStatus);
          }
        }
      } catch {
        if (workspaceGenRef.current === gen && typeof backend.getWebDavStatus === "function") {
          void backend
            .getWebDavStatus()
            .then((nextStatus) => {
              if (workspaceGenRef.current === gen) {
                setWebdavStatus(nextStatus);
              }
            })
            .catch(() => undefined);
        }
      }
    },
    [backend, pushToast, reloadWorkspace],
  );

  const handleWebDavStatusChanged = useCallback(
    (st: WebDavStatusDto) => {
      const gen = workspaceGenRef.current;
      setWebdavStatus(st);
      if (typeof backend.getWebDavConfig === "function") {
        void backend
          .getWebDavConfig()
          .then((cfg) => {
            if (workspaceGenRef.current !== gen) return;
            webdavConfigRef.current = cfg;
            if (!cfg.enabled || !cfg.auto_sync_on_save || !cfg.remote_url.trim()) {
              cancelPendingAutoSync();
            }
          })
          .catch(() => undefined);
      }
    },
    [backend, cancelPendingAutoSync],
  );

  const scheduleAutoSyncOnSave = useCallback(() => {
    const cfg = webdavConfigRef.current;
    if (!cfg || !cfg.enabled || !cfg.auto_sync_on_save || !cfg.remote_url.trim()) {
      return;
    }
    const scheduledGen = workspaceGenRef.current;
    cancelPendingAutoSync();
    autoSyncTimerRef.current = window.setTimeout(() => {
      autoSyncTimerRef.current = null;
      if (workspaceGenRef.current !== scheduledGen) return;
      const latestCfg = webdavConfigRef.current;
      if (
        !latestCfg ||
        !latestCfg.enabled ||
        !latestCfg.auto_sync_on_save ||
        !latestCfg.remote_url.trim()
      ) {
        return;
      }
      void runAutoWebDavSync(scheduledGen);
    }, 1200);
  }, [cancelPendingAutoSync, runAutoWebDavSync]);

  // Listen to backend WebDAV status push notifications.
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void backend
      .listen("webdav_status_changed", (status) => {
        if (!disposed) {
          setWebdavStatus(status);
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
      cancelPendingAutoSync();
    };
  }, [backend, cancelPendingAutoSync]);

  // Trigger auto-sync on workspace startup/switch ONLY when explicitly enabled.
  useEffect(() => {
    if (!workspaceLoaded || !dataDir || initError) return;
    let cancelled = false;
    const gen = workspaceGenRef.current;
    if (typeof backend.getWebDavConfig !== "function") return;
    void backend
      .getWebDavConfig()
      .then((cfg) => {
        if (cancelled || workspaceGenRef.current !== gen) return;
        webdavConfigRef.current = cfg;
        if (cfg.enabled && cfg.auto_sync_on_start && cfg.remote_url.trim()) {
          void runAutoWebDavSync(gen);
        }
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [backend, dataDir, initError, runAutoWebDavSync, workspaceEpoch, workspaceLoaded]);

  // Load workspace and application UI preferences together on startup, then restore session tabs.
  useEffect(() => {
    let cancelled = false;
    Promise.allSettled([backend.getWorkspace(), backend.getAppPrefs()])
      .then(([workspaceOutcome, prefsOutcome]) => {
        if (cancelled) return;
        let normalizedPrefs = appPrefsRef.current;
        if (prefsOutcome.status === "fulfilled") {
          normalizedPrefs = normalizeAppPreferences(prefsOutcome.value);
          appPrefsRef.current = normalizedPrefs;
          setAppPrefs(normalizedPrefs);
          applyTheme(normalizedPrefs.ui.theme, normalizedPrefs.ui.theme_preset);
          applyDensity(normalizedPrefs.ui.density ?? "comfortable");
          writeCachedThemeMode(normalizedPrefs.ui.theme);
          if (normalizedPrefs.ui.theme_preset) {
            writeCachedThemePreset(normalizedPrefs.ui.theme_preset);
          }
          if (normalizedPrefs.ui.density) {
            writeCachedDensity(normalizedPrefs.ui.density);
          }
        } else {
          applyTheme(appPrefsRef.current.ui.theme, appPrefsRef.current.ui.theme_preset);
          applyDensity(appPrefsRef.current.ui.density ?? "comfortable");
        }

        if (workspaceOutcome.status === "fulfilled") {
          const snapshot = workspaceOutcome.value;
          applyWorkspace(snapshot);
          const savedSession = normalizedPrefs.workspace_sessions?.[snapshot.data_dir];
          const restored = restoreWorkspaceSession(
            savedSession,
            snapshot.collections,
            snapshot.environments,
          );
          const restoredSerialized = serializeWorkspaceSession(restored);
          lastSavedSessionSigRef.current = `${snapshot.data_dir}::${JSON.stringify(restoredSerialized)}`;
          sessionReadyDirRef.current = snapshot.data_dir;
          if (restored.tabs.length > 0) {
            workbenchRef.current = restored;
            setWorkbench(restored);
          }
          refreshAuxiliaryStatus();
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
  }, [backend, applyWorkspace, refreshAuxiliaryStatus]);

  // Persist workspace open tabs & pin state whenever the serialized session changes.
  useEffect(() => {
    if (!workspaceLoaded || !dataDir || sessionReadyDirRef.current !== dataDir) {
      return;
    }
    const serialized = serializeWorkspaceSession(workbench);
    const sig = `${dataDir}::${JSON.stringify(serialized)}`;
    if (sig === lastSavedSessionSigRef.current) {
      return;
    }
    lastSavedSessionSigRef.current = sig;
    const current = appPrefsRef.current;
    const nextPrefs: AppPreferences = {
      ...current,
      workspace_sessions: {
        ...(current.workspace_sessions ?? {}),
        [dataDir]: serialized,
      },
    };
    appPrefsRef.current = nextPrefs;
    setAppPrefs(nextPrefs);
    void backend.saveAppPrefs(nextPrefs).catch(() => undefined);
  }, [backend, dataDir, workbench, workspaceLoaded]);

  // Sync theme & preset to document root before first paint and follow system color scheme changes.
  useLayoutEffect(() => {
    applyTheme(appPrefs.ui.theme, appPrefs.ui.theme_preset);
    if (appPrefs.ui.theme !== "system") return;
    return subscribeSystemTheme(() => {
      applyTheme("system", appPrefsRef.current.ui.theme_preset);
    });
  }, [appPrefs.ui.theme, appPrefs.ui.theme_preset]);

  // Sync density preference to document root.
  useLayoutEffect(() => {
    applyDensity(appPrefs.ui.density ?? "comfortable");
  }, [appPrefs.ui.density]);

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
      if (patch.theme !== undefined || patch.theme_preset !== undefined) {
        applyTheme(nextUi.theme, nextUi.theme_preset);
        writeCachedThemeMode(nextUi.theme);
        if (nextUi.theme_preset) {
          writeCachedThemePreset(nextUi.theme_preset);
        }
      }
      if (patch.density !== undefined && nextUi.density) {
        applyDensity(nextUi.density);
        writeCachedDensity(nextUi.density);
      }
      if (persist) {
        void backend.saveAppPrefs(nextPrefs).catch(() => undefined);
      }
    },
    [backend],
  );

  const setThemeMode = useCallback(
    (mode: ThemeMode) => {
      const currentPreset = appPrefsRef.current.ui.theme_preset ?? "porcelain";
      const nextPreset: ThemePreset =
        mode === "light"
          ? "porcelain"
          : mode === "dark" && presetColorScheme(currentPreset) === "light"
            ? "obsidian"
            : currentPreset;
      updateUiPrefs({ theme: mode, theme_preset: nextPreset }, true);
    },
    [updateUiPrefs],
  );

  const setThemePreset = useCallback(
    (preset: ThemePreset) => {
      const mode: ThemeMode = presetColorScheme(preset);
      updateUiPrefs({ theme: mode, theme_preset: preset }, true);
    },
    [updateUiPrefs],
  );

  const cycleThemeMode = useCallback(() => {
    setThemeMode(nextThemeMode(appPrefsRef.current.ui.theme));
  }, [setThemeMode]);

  const setDensity = useCallback(
    (density: UiDensity) => {
      updateUiPrefs({ density }, true);
    },
    [updateUiPrefs],
  );

  const toggleDensity = useCallback(() => {
    const current = appPrefsRef.current.ui.density ?? "comfortable";
    updateUiPrefs({ density: nextDensity(current) }, true);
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

  const handleSelectSidebarTab = useCallback(
    (tab: SidebarTab) => {
      setSidebarTab(tab);
      if (appPrefsRef.current.ui.sidebar_collapsed) {
        updateUiPrefs({ sidebar_collapsed: false }, true);
      }
    },
    [updateUiPrefs],
  );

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

  const reportError = useCallback(
    (error: unknown) => {
      const normalized = normalizeError(error);
      pushToast("error", `${errorKindLabel(normalized)}：${normalized.message}`);
    },
    [pushToast],
  );

  const runAction = useCallback(
    async (action: () => Promise<void>, successMessage?: string) => {
      try {
        await action();
        if (successMessage) {
          pushToast("success", successMessage);
        }
        return true;
      } catch (error) {
        reportError(error);
        return false;
      }
    },
    [pushToast, reportError],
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

  const handleTogglePinTab = useCallback((tabId: string) => {
    setWorkbench((state) => togglePinTab(state, tabId));
  }, []);

  const handleDuplicateTab = useCallback((tabId: string) => {
    setWorkbench((state) => duplicateRequestTab(state, tabId));
  }, []);

  const handleReorderTab = useCallback(
    (fromTabId: string, toTabId: string, position: "before" | "after") => {
      setWorkbench((state) => reorderTabs(state, fromTabId, toTabId, position));
    },
    [],
  );

  // ---------------------------------------------------------------------
  // Collections / folders / requests
  // ---------------------------------------------------------------------

  const handleCreateCollection = useCallback(
    async (name: string) => {
      await runAction(async () => {
        await backend.createCollection(name);
        await reloadWorkspace();
        scheduleAutoSyncOnSave();
      }, `已创建集合「${name}」`);
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
  );

  const handleCreateCollectionAndReturn = useCallback(
    async (name: string): Promise<Collection | null> => {
      try {
        const created = await backend.createCollection(name);
        await reloadWorkspace();
        scheduleAutoSyncOnSave();
        pushToast("success", `已创建集合「${name}」`);
        return created;
      } catch (error) {
        reportError(error);
        return null;
      }
    },
    [backend, pushToast, reloadWorkspace, reportError, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      });
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      });
    },
    [backend, refreshAfterDelete, runAction, scheduleAutoSyncOnSave],
  );

  const handleCreateFolder = useCallback(
    async (collectionId: string, parentFolderId: string | null, name: string) => {
      await runAction(async () => {
        await backend.createFolder(collectionId, parentFolderId, name);
        await reloadWorkspace();
        scheduleAutoSyncOnSave();
      });
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      });
    },
    [backend, openRequest, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      });
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
  );

  const handleDuplicateItem = useCallback(
    async (collectionId: string, itemId: string) => {
      await runAction(async () => {
        await backend.duplicateItem(collectionId, itemId);
        await reloadWorkspace();
        scheduleAutoSyncOnSave();
      });
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      });
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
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
      cancelPendingAutoSync();
      const prevWebDavConfig = webdavConfigRef.current;
      webdavConfigRef.current = null;
      const switchGen = ++workspaceGenRef.current;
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
        const prefsToUse = refreshedPrefs ?? appPrefsRef.current;
        const restoredWorkbench = restoreWorkspaceSession(
          prefsToUse.workspace_sessions?.[snapshot.data_dir],
          snapshot.collections,
          snapshot.environments,
        );
        const restoredSerialized = serializeWorkspaceSession(restoredWorkbench);
        lastSavedSessionSigRef.current = `${snapshot.data_dir}::${JSON.stringify(restoredSerialized)}`;
        sessionReadyDirRef.current = snapshot.data_dir;

        workbenchRef.current = restoredWorkbench;
        setWorkbench(restoredWorkbench);
        setExternalRunTrigger(null);
        setWorkspaceEpoch((epoch) => epoch + 1);
        if (refreshedPrefs) {
          appPrefsRef.current = refreshedPrefs;
          setAppPrefs(refreshedPrefs);
        }
        applyWorkspace(snapshot);
        refreshAuxiliaryStatus();
        pushToast(
          "info",
          targetPath === null
            ? `已切回默认工作区：${snapshot.data_dir}`
            : `已切换工作区：${snapshot.data_dir}`,
        );
        return { switched: true, error: null };
      } catch (err) {
        if (workspaceGenRef.current === switchGen) {
          webdavConfigRef.current = prevWebDavConfig;
        }
        return { switched: false, error: normalizeError(err) };
      }
    },
    [
      applyWorkspace,
      backend,
      cancelPendingAutoSync,
      cleanupRemovedTabs,
      pushToast,
      refreshAuxiliaryStatus,
    ],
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
        scheduleAutoSyncOnSave();
      });
    },
    [backend, refreshAfterDelete, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      }, `已创建环境「${name}」`);
    },
    [backend, openEnvironmentTab, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      }, `已复制环境「${environment.name}」`);
    },
    [backend, environments, openEnvironmentTab, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
  );

  const handleSaveEnvironment = useCallback(
    async (environment: Environment) => {
      return runAction(async () => {
        await backend.saveEnvironment(environment);
        await reloadWorkspace();
        scheduleAutoSyncOnSave();
      }, `已保存环境「${environment.name}」`);
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      });
    },
    [activeEnvironmentId, backend, refreshAfterDelete, runAction, scheduleAutoSyncOnSave],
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

  const handleOpenSaveHistoryModal = useCallback((entry: HistoryEntry) => {
    const draft = clone(entry.request);
    draft.id = newId();
    const fallbackName = entry.request.name.trim() || entry.request_path.split("/").pop()?.trim() || "历史请求";
    draft.name = fallbackName;
    setSaveModal({
      title: "保存历史记录为集合请求",
      draft,
      sourceTabId: null,
    });
  }, []);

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
            path_params: clone(result.request.path_params ?? []),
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
      pushToast("info", "已从粘贴的 cURL 载入请求配置");
    },
    [backend, pushToast],
  );

  const handleAddMissingVariable = useCallback(
    (varName: string, target: "environment" | "collection") => {
      const currentTab = getActiveTab(workbenchRef.current);
      if (
        target === "collection" &&
        currentTab &&
        currentTab.kind === "request" &&
        currentTab.collectionId
      ) {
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
          pushToast("info", `已在集合「${collection.name}」中准备添加变量 ${varName}`);
          return;
        }
      }

      const targetEnv =
        environments.find((env) => env.id === activeEnvironmentId) ?? environments[0] ?? null;
      if (!targetEnv) {
        handleSelectSidebarTab("environments");
        pushToast("info", `当前暂无环境，请先在左侧新建环境后再添加变量 ${varName}。`);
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
      pushToast("info", `已在环境「${targetEnv.name}」中准备添加变量 ${varName}`);
    },
    [activeEnvironmentId, collections, environments, handleSelectSidebarTab, pushToast],
  );

  const persistRequest = useCallback(
    async (work: () => Promise<void>, message: string) => {
      if (savingRef.current) return false;
      savingRef.current = true;
      setSaving(true);
      try {
        return await runAction(work, message);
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
        scheduleAutoSyncOnSave();
      }, `已保存请求「${snapshotDraft.name}」`);
    },
    [backend, reloadWorkspace, persistRequest, scheduleAutoSyncOnSave],
  );

  const saveRequestTabAs = useCallback(
    async (tabId: string, targetCollectionId: string, parentFolderId: string | null = null) => {
      const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!current || current.kind !== "request" || current.curlBlocked) return;
      const snapshotDraft = current.draft;
      const name = snapshotDraft.name.trim() || "未命名请求";
      await persistRequest(async () => {
        const saved = await backend.createRequest({
          collection_id: targetCollectionId,
          parent_folder_id: parentFolderId,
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
        scheduleAutoSyncOnSave();
      }, `已另存请求「${name}」`);
    },
    [backend, reloadWorkspace, persistRequest, scheduleAutoSyncOnSave],
  );

  const handleConfirmSaveModal = useCallback(
    async (target: SaveRequestTarget): Promise<boolean> => {
      if (!saveModal) return false;
      const draftToSave: Request = {
        ...clone(saveModal.draft),
        name: target.name,
      };
      return persistRequest(async () => {
        const saved = await backend.createRequest({
          collection_id: target.collectionId,
          parent_folder_id: target.parentFolderId,
          name: target.name,
          draft: draftToSave,
        });
        const snapshot = await reloadWorkspace();
        const collection = snapshot.collections.find((c) => c.id === target.collectionId);
        if (saveModal.sourceTabId) {
          setWorkbench((state) =>
            updateTab(state, saveModal.sourceTabId!, (latest) =>
              latest.kind === "request"
                ? {
                    ...latest,
                    entityKey: `request:${saved.id}`,
                    draft: saved,
                    collectionId: target.collectionId,
                    source: "collection",
                    dirty: false,
                  }
                : latest,
            ),
          );
        } else if (collection) {
          openRequest(collection, saved);
        }
        scheduleAutoSyncOnSave();
      }, `已保存请求「${target.name}」`);
    },
    [backend, openRequest, persistRequest, reloadWorkspace, saveModal, scheduleAutoSyncOnSave],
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
        pushToast("error", "请先填写请求 URL。");
        return;
      }
      if (current.curlBlocked) {
        pushToast("error", "cURL 导入存在未处理警告，已阻止发送。请先确认警告。");
        return;
      }
      clearToasts();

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
        request: normalizeRequestForExecution(current.draft),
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
                  responseHistory: responseValue.result
                    ? pushResponseSnapshot(tab.responseHistory, responseValue.result)
                    : tab.responseHistory,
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
    [activeEnvironmentId, backend, clearToasts, isActiveSendForTab, pushToast, reloadWorkspace],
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
        scheduleAutoSyncOnSave();
      }, "已保存");
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      });
    },
    [backend, refreshAfterDelete, runAction, scheduleAutoSyncOnSave],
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
        scheduleAutoSyncOnSave();
      }, `已保存环境「${snapshotDraft.name}」`);
    },
    [backend, reloadWorkspace, runAction, scheduleAutoSyncOnSave],
  );

  const handleExtractResponseVariable = useCallback(
    async (
      varName: string,
      value: string,
      options: { secret: boolean; environmentId?: string | null },
    ): Promise<boolean> => {
      const targetId = options.environmentId ?? activeEnvironmentId ?? environments[0]?.id ?? null;
      const targetEnv = environments.find((env) => env.id === targetId) ?? null;
      if (!targetEnv) {
        handleSelectSidebarTab("environments");
        pushToast("info", "当前暂无环境，请先新建环境后再提取变量。");
        return false;
      }

      const nextVars = clone(targetEnv.variables);
      const existingIndex = nextVars.findIndex((item) => item.key === varName);
      if (existingIndex >= 0) {
        nextVars[existingIndex] = {
          ...nextVars[existingIndex],
          value,
          enabled: true,
          secret: options.secret,
        };
      } else {
        nextVars.push({
          key: varName,
          value,
          enabled: true,
          secret: options.secret,
        });
      }

      const updatedEnv: Environment = {
        ...targetEnv,
        variables: nextVars,
      };

      return runAction(async () => {
        const saved = await backend.saveEnvironment(updatedEnv);
        if (!activeEnvironmentId) {
          const nextSettings = await backend.setActiveEnvironment(saved.id);
          setSettings(nextSettings);
        }
        await reloadWorkspace();
        setWorkbench((state) => ({
          ...state,
          tabs: state.tabs.map((tab) =>
            tab.kind === "environment" && tab.environmentId === saved.id && !tab.dirty
              ? { ...tab, draft: clone(saved) }
              : tab,
          ),
        }));
        scheduleAutoSyncOnSave();
      }, `已提取变量「${varName}」到环境「${targetEnv.name}」`);
    },
    [
      activeEnvironmentId,
      backend,
      environments,
      handleSelectSidebarTab,
      pushToast,
      reloadWorkspace,
      runAction,
      scheduleAutoSyncOnSave,
    ],
  );

  const handleGenerateResponseAssertion = useCallback(
    (tabId: string, jsonPath: string, value: unknown) => {
      const snippet = buildAssertionSnippet(jsonPath, value);
      setWorkbench((state) =>
        updateTab(state, tabId, (tab) => {
          if (tab.kind !== "request") return tab;
          const events = tab.draft.scripts.events.slice();
          let lastPostIndex = -1;
          for (let i = events.length - 1; i >= 0; i -= 1) {
            if (events[i].stage === "post_response") {
              lastPostIndex = i;
              break;
            }
          }
          if (lastPostIndex >= 0) {
            const existing = events[lastPostIndex].code.trimEnd();
            events[lastPostIndex] = {
              ...events[lastPostIndex],
              code: existing ? `${existing}\n\n${snippet}` : snippet,
            };
          } else {
            events.push({ stage: "post_response", code: snippet });
          }
          return {
            ...tab,
            dirty: true,
            draft: {
              ...tab.draft,
              scripts: { events },
            },
          };
        }),
      );
      pushToast("success", `已追加断言「校验 ${jsonPath}」到当前请求响应脚本`);
    },
    [pushToast],
  );

  const openSaveRequestModalForTab = useCallback((tabId: string) => {
    const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
    if (!current || current.kind !== "request" || current.curlBlocked) return;
    setSaveModal({
      title: "保存请求到集合",
      draft: clone(current.draft),
      sourceTabId: current.id,
    });
  }, []);

  const requestRevertRequestTab = useCallback(
    (tabId: string) => {
      const current = workbenchRef.current.tabs.find((item) => item.id === tabId);
      if (!current || current.kind !== "request" || !current.collectionId || !current.dirty) {
        return;
      }
      const collection = collections.find((c) => c.id === current.collectionId);
      const saved = collection ? findRequestInCollection(collection, current.draft.id) : null;
      if (!saved) return;
      const savedRequest = clone(itemToRequest(saved));
      const title = current.draft.name.trim() || savedRequest.name || "未命名请求";
      setConfirmation({
        title: `还原「${title}」的未保存修改？`,
        message: "将丢弃当前草稿的所有未保存更改，恢复为上次已保存的状态。",
        action: "确认还原",
        proceed: () => {
          setWorkbench((state) =>
            updateTab(state, tabId, (latest) =>
              latest.kind === "request"
                ? {
                    ...latest,
                    draft: savedRequest,
                    dirty: false,
                    curlWarnings: [],
                    curlBlocked: false,
                  }
                : latest,
            ),
          );
          pushToast("info", `已还原请求「${savedRequest.name}」到上次保存状态`);
        },
      });
    },
    [collections, pushToast],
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
      return {
        effective,
        inheritLabel: "上级配置",
        variableScope,
        breadcrumbSegments: [] as string[],
      };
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
    const breadcrumbSegments = [collection.name, ...folders.map((folder) => folder.name)];
    return { effective, inheritLabel: "上级配置", variableScope, breadcrumbSegments };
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
    confirmation ||
      showImportExport ||
      showCurlImport ||
      showCurlExport ||
      showSettings ||
      showCookieManager ||
      saveModal,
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
        openSaveRequestModalForTab(current.id);
      }
    } else if (current.kind === "container") {
      void saveContainerTab(current.id);
    } else if (current.kind === "environment") {
      void saveEnvironmentTab(current.id);
    }
  }, [openSaveRequestModalForTab, saveContainerTab, saveEnvironmentTab, saveRequestTab]);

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

  // Auto-dismiss non-error toasts after 3.5s.
  useEffect(() => {
    const autoDismissible = toasts.filter((t) => t.kind === "info" || t.kind === "success");
    if (autoDismissible.length === 0) return;
    const latest = autoDismissible[autoDismissible.length - 1];
    const timer = window.setTimeout(() => {
      dismissToast(latest.id);
    }, 3500);
    return () => window.clearTimeout(timer);
  }, [dismissToast, toasts]);

  const activeRequestTab: RequestTab | null =
    activeTab && activeTab.kind === "request" ? activeTab : null;

  const ui = appPrefs.ui;

  return (
    <main className="app-shell">
      <TopBar
        dataDir={dataDir}
        environments={environments}
        activeEnvironmentId={activeEnvironmentId}
        activeEnvironment={activeEnvironment}
        quickViewVariables={quickViewVariables}
        disabled={!workspaceLoaded || !!initError}
        onGoHome={() => setWorkbench((state) => activateTab(state, null))}
        onOpenWorkspaceSettings={() => openSettingsModal("workspace")}
        onOpenCommandPalette={() => setShowCommandPalette(true)}
        onChangeEnvironment={(id) => void changeEnvironment(id)}
        onOpenEnvironmentTab={openEnvironmentTab}
        onNewRequest={newRequest}
      />

      {initError && (
        <div className="banner error global-banner" role="alert">
          <strong>{errorKindLabel(initError)}</strong>
          <p>{initError.message}</p>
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
          <ActivityBar
            activeSidebarTab={sidebarTab}
            sidebarCollapsed={ui.sidebar_collapsed}
            runVisible={runVisible}
            cookieCount={cookieCount}
            webdavStatus={webdavStatus}
            disabled={!!initError}
            onSelectSidebarTab={handleSelectSidebarTab}
            onToggleRunDrawer={() => setRunVisible((visible) => !visible)}
            onOpenCookieManager={() => setShowCookieManager(true)}
            onOpenImportExport={() => openImportExportDialog()}
            onOpenCurlImport={() => setShowCurlImport(true)}
            onOpenSync={() => openSettingsModal("sync")}
            onOpenSettings={() => openSettingsModal("network")}
          />

          {!ui.sidebar_collapsed && (
            <>
              <div
                className="sidebar-container"
                style={{ width: `${ui.sidebar_width}px` }}
                data-testid="sidebar-container"
              >
                <Sidebar
                  activeTab={sidebarTab}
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
                  onExportMarkdown={(collectionId, folderId) =>
                    openImportExportDialog({
                      collectionId,
                      folderId,
                      autoExportMarkdown: true,
                    })
                  }
                  onOpenHistory={openHistoryEntry}
                  onSaveHistoryAsRequest={handleOpenSaveHistoryModal}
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
              collections={collections}
              activeTabId={workbench.activeTabId}
              splitDirection={ui.split_direction}
              showSplitToggle={Boolean(activeRequestTab)}
              onActivate={(tabId) => setWorkbench((state) => activateTab(state, tabId))}
              onNewRequest={newRequest}
              onRequestClose={requestCloseTabs}
              onTogglePin={handleTogglePinTab}
              onDuplicateTab={handleDuplicateTab}
              onReorderTab={handleReorderTab}
              onToggleSplitDirection={toggleSplitDirection}
            />

            <section className="main-panel">
              {!activeTab && (
                <WelcomeCanvas
                  hasWorkspaceItems={collections.length > 0 || history.length > 0}
                  recentHistory={history}
                  showRecent={sidebarTab !== "history"}
                  disabled={!!initError}
                  onNewRequest={newRequest}
                  onOpenCurlImport={() => setShowCurlImport(true)}
                  onOpenImportExport={() => openImportExportDialog()}
                  onOpenCommandPalette={() => setShowCommandPalette(true)}
                  onOpenHistory={openHistoryEntry}
                />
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
                        breadcrumbSegments={requestEditorContext.breadcrumbSegments}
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
                        onOpenSaveModal={() => openSaveRequestModalForTab(activeRequestTab.id)}
                        onSaveAs={(target) => void saveRequestTabAs(activeRequestTab.id, target)}
                        onRevert={() => requestRevertRequestTab(activeRequestTab.id)}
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
                        responseHistory={activeRequestTab.responseHistory}
                        onCancel={() => void cancelTab(activeRequestTab.id)}
                        backend={backend}
                        responseWrap={ui.response_wrap}
                        onToggleWrap={(wrap) => updateUiPrefs({ response_wrap: wrap }, true)}
                        onOpenCookieManager={() => setShowCookieManager(true)}
                        environments={environments}
                        activeEnvironmentId={activeEnvironmentId}
                        onExtractVariable={handleExtractResponseVariable}
                        onGenerateAssertion={(jsonPath, value) =>
                          handleGenerateResponseAssertion(activeRequestTab.id, jsonPath, value)
                        }
                        onOpenEnvironments={() => handleSelectSidebarTab("environments")}
                      />
                    </div>
                  }
                />
              )}
            </section>
          </div>

          <div className="run-drawer" hidden={!runVisible} data-testid="run-drawer">
            <div className="run-drawer-header">
              <span>批量运行</span>
              <button
                type="button"
                className="icon-ghost-button"
                aria-label="收起批量运行面板"
                title="收起"
                onClick={() => setRunVisible(false)}
              >
                <X size={14} strokeWidth={1.9} aria-hidden="true" />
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

      <StatusBar
        dataDir={dataDir}
        cookieCount={cookieCount}
        webdavStatus={webdavStatus}
        sidebarCollapsed={ui.sidebar_collapsed}
        splitDirection={ui.split_direction}
        themeMode={ui.theme}
        themePreset={ui.theme_preset ?? "porcelain"}
        density={ui.density ?? "comfortable"}
        onOpenWorkspace={() => openSettingsModal("workspace")}
        onOpenSync={() => openSettingsModal("sync")}
        onOpenCookieManager={() => setShowCookieManager(true)}
        onToggleSidebar={toggleSidebarCollapsed}
        onToggleSplitDirection={toggleSplitDirection}
        onToggleDensity={toggleDensity}
        onCycleThemeMode={cycleThemeMode}
        onSelectThemePreset={setThemePreset}
        onOpenShortcuts={() => openSettingsModal("shortcuts")}
      />

      <ToastHost toasts={toasts} onDismiss={dismissToast} />

      {showCommandPalette && (
        <CommandPalette
          collections={collections}
          environments={environments}
          activeEnvironmentId={activeEnvironmentId}
          themeMode={ui.theme}
          themePreset={ui.theme_preset ?? "porcelain"}
          density={ui.density ?? "comfortable"}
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
          onSetThemePreset={setThemePreset}
          onSetDensity={setDensity}
          onToggleSplitDirection={toggleSplitDirection}
          onToggleSidebar={toggleSidebarCollapsed}
          onToggleRunDrawer={() => setRunVisible((visible) => !visible)}
          onOpenSettings={() => openSettingsModal("network")}
          onOpenImportExport={() => openImportExportDialog()}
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
          webdavStatus={webdavStatus}
          onSaveSettings={handleSaveSettings}
          onUpdateUiPrefs={updateUiPrefs}
          onSetTheme={setThemeMode}
          onSetThemePreset={setThemePreset}
          onSetDensity={setDensity}
          onSetSplitDirection={setSplitDirection}
          onToggleSidebar={toggleSidebarCollapsed}
          onResetLayout={resetLayout}
          onSwitchWorkspace={(path) => requestWorkspaceSwitch(path)}
          onResetDefaultWorkspace={() => requestWorkspaceSwitch(null)}
          onOpenCookieManager={() => setShowCookieManager(true)}
          onWebDavStatusChanged={handleWebDavStatusChanged}
          onWorkspaceChanged={async () => {
            await reloadWorkspace();
          }}
          onClose={() => setShowSettings(false)}
        />
      )}

      {showCookieManager && (
        <CookieManagerModal
          backend={backend}
          onClose={() => {
            setShowCookieManager(false);
            refreshAuxiliaryStatus();
          }}
        />
      )}

      {showImportExport && (
        <ImportExportDialog
          onClose={() => {
            setShowImportExport(false);
            setImportExportPreset(null);
          }}
          backend={backend}
          collections={collections}
          environments={environments}
          selectedCollectionId={
            importExportPreset?.collectionId ??
            (activeTab && (activeTab.kind === "container" || activeTab.kind === "request")
              ? activeTab.collectionId
              : null)
          }
          selectedFolderId={importExportPreset?.folderId ?? null}
          autoExportMarkdown={importExportPreset?.autoExportMarkdown ?? false}
          selectedEnvironmentId={activeEnvironmentId}
          onWorkspaceChanged={async () => {
            await reloadWorkspace();
            scheduleAutoSyncOnSave();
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
          request={activeRequestTab ? normalizeRequestForExecution(activeRequestTab.draft) : null}
          collectionId={activeRequestTab?.collectionId ?? null}
          environmentId={activeEnvironmentId}
        />
      )}

      {saveModal && (
        <SaveRequestModal
          title={saveModal.title}
          initialName={saveModal.draft.name}
          collections={collections}
          saving={saving}
          onCreateCollection={handleCreateCollectionAndReturn}
          onSave={handleConfirmSaveModal}
          onClose={() => setSaveModal(null)}
        />
      )}

      <DropImportOverlay
        backend={backend}
        disabled={!workspaceLoaded || !!initError}
        onWorkspaceChanged={async () => {
          await reloadWorkspace();
          scheduleAutoSyncOnSave();
        }}
        onNotify={pushToast}
      />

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
