import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { tauriBackend, type Backend } from "./backend";
import { ContainerEditor } from "./components/ContainerEditor";
import { CurlExportDialog, CurlImportDialog } from "./components/CurlDialogs";
import { ImportExportDialog } from "./components/ImportExportDialog";
import { RequestEditor, type DraftKind } from "./components/RequestEditor";
import { ResponsePanel, type ResponseState } from "./components/ResponsePanel";
import { RunPanel } from "./components/RunPanel";
import { Sidebar, type SidebarTab } from "./components/Sidebar";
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
import type {
  Collection,
  CurlImportDto,
  CurlWarning,
  Environment,
  Folder,
  HistoryEntry,
  Item,
  KitepostError,
  Request,
  SendRequestArgs,
  Settings,
  UnknownFieldWarning,
  WorkspaceSnapshot,
} from "./types";

interface RequestSelection {
  kind: "request";
  draft: Request;
  collectionId: string | null;
  source: DraftKind;
  dirty: boolean;
  curlWarnings: CurlWarning[];
  curlBlocked: boolean;
}

interface ContainerSelection {
  kind: "container";
  target: "collection" | "folder";
  collectionId: string;
  folderId: string | null;
  value: Collection | Folder;
  dirty: boolean;
}

type Selection =
  | { kind: "none" }
  | RequestSelection
  | ContainerSelection;

interface Notice {
  kind: "info" | "error";
  message: string;
}

const IDLE_RESPONSE: ResponseState = {
  loading: false,
  result: null,
  error: null,
  locallyCancelled: false,
};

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
  const [workspaceLoaded, setWorkspaceLoaded] = useState(false);
  const [initError, setInitError] = useState<KitepostError | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);

  const [sidebarTab, setSidebarTab] = useState<SidebarTab>("collections");
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [selection, setSelection] = useState<Selection>({ kind: "none" });
  const [response, setResponse] = useState<ResponseState>(IDLE_RESPONSE);

  const [showImportExport, setShowImportExport] = useState(false);
  const [showCurlImport, setShowCurlImport] = useState(false);
  const [showCurlExport, setShowCurlExport] = useState(false);

  const requestSeqRef = useRef(0);
  const activeSendRef = useRef<{ seq: number; requestId: string } | null>(null);
  const cancelledSeqsRef = useRef<Set<number>>(new Set());
  const selectionRef = useRef<Selection>(selection);
  selectionRef.current = selection;

  const applyWorkspace = useCallback((snapshot: WorkspaceSnapshot) => {
    setDataDir(snapshot.data_dir);
    setCollections(snapshot.collections);
    setEnvironments(snapshot.environments);
    setSettings(snapshot.settings ?? {});
    setHistory(snapshot.history ?? []);
    setWarnings(snapshot.warnings ?? []);
  }, []);

  const reloadWorkspace = useCallback(async () => {
    const snapshot = await backend.getWorkspace();
    applyWorkspace(snapshot);
  }, [backend, applyWorkspace]);

  useEffect(() => {
    let cancelled = false;
    backend
      .getWorkspace()
      .then((snapshot) => {
        if (!cancelled) {
          applyWorkspace(snapshot);
        }
      })
      .catch((error) => {
        if (!cancelled) {
          setInitError(normalizeError(error));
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

  const activeEnvironmentId = settings.active_environment_id ?? null;

  const resetResponse = useCallback(() => {
    activeSendRef.current = null;
    setResponse(IDLE_RESPONSE);
  }, []);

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
      } catch (error) {
        reportError(error);
      }
    },
    [reportError],
  );

  // ---------------------------------------------------------------------
  // Selection helpers
  // ---------------------------------------------------------------------

  const openRequest = useCallback(
    (
      collection: Collection,
      request: Request & { type?: string },
    ) => {
      const clean = itemToRequest(request);
      resetResponse();
      setSelectedKey(`request:${clean.id}`);
      setSelection({
        kind: "request",
        draft: clone(clean),
        collectionId: collection.id,
        source: "collection",
        dirty: false,
        curlWarnings: [],
        curlBlocked: false,
      });
    },
    [resetResponse],
  );

  const openCollection = useCallback(
    (collection: Collection) => {
      resetResponse();
      setSelectedKey(`collection:${collection.id}`);
      setSelection({
        kind: "container",
        target: "collection",
        collectionId: collection.id,
        folderId: null,
        value: clone(collection),
        dirty: false,
      });
    },
    [resetResponse],
  );

  const openFolder = useCallback(
    (collection: Collection, folder: Folder) => {
      resetResponse();
      setSelectedKey(`folder:${folder.id}`);
      setSelection({
        kind: "container",
        target: "folder",
        collectionId: collection.id,
        folderId: folder.id,
        value: clone(itemToFolder(folder as Folder)),
        dirty: false,
      });
    },
    [resetResponse],
  );

  const openHistoryEntry = useCallback(
    (entry: HistoryEntry) => {
      resetResponse();
      const draft = clone(entry.request);
      draft.id = newId();
      setSelectedKey(`history:${entry.id}`);
      setSelection({
        kind: "request",
        draft,
        collectionId: null,
        source: "history",
        dirty: false,
        curlWarnings: [],
        curlBlocked: false,
      });
    },
    [resetResponse],
  );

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
        setSelection((current) =>
          current.kind === "container" &&
          current.target === "collection" &&
          current.collectionId === id
            ? { ...current, value: { ...current.value, name }, dirty: false }
            : current,
        );
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleDeleteCollection = useCallback(
    async (id: string) => {
      await runAction(async () => {
        await backend.deleteCollection(id);
        await reloadWorkspace();
        setSelection((current) => {
          if (
            current.kind === "container" &&
            current.target === "collection" &&
            current.collectionId === id
          ) {
            return { kind: "none" };
          }
          if (
            current.kind === "request" &&
            current.collectionId === id
          ) {
            return { kind: "none" };
          }
          return current;
        });
      });
    },
    [backend, reloadWorkspace, runAction],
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
        const snapshot = await backend.getWorkspace();
        applyWorkspace(snapshot);
        const collection = snapshot.collections.find((item) => item.id === collectionId);
        if (collection) {
          openRequest(collection, created);
        }
      });
    },
    [applyWorkspace, backend, openRequest, runAction],
  );

  const handleRenameItem = useCallback(
    async (collectionId: string, item: Item, name: string) => {
      await runAction(async () => {
        // Fetch the latest collection before renaming: the sidebar item is a
        // render snapshot and must not overwrite newer structure (saveRequest
        // / saveFolder replace the full request/folder node on the backend).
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
          setSelection((current) =>
            current.kind === "request" &&
            current.collectionId === collectionId &&
            current.draft.id === item.id
              ? { ...current, draft: { ...current.draft, name } }
              : current,
          );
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
          setSelection((current) =>
            current.kind === "container" &&
            current.target === "folder" &&
            current.folderId === item.id
              ? { ...current, value: { ...current.value, name } }
              : current,
          );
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
    async (collectionId: string, itemId: string, targetFolderId: string | null) => {
      await runAction(async () => {
        await backend.moveItem({
          collection_id: collectionId,
          item_id: itemId,
          target_folder_id: targetFolderId,
          target_index: null,
        });
        await reloadWorkspace();
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleDeleteItem = useCallback(
    async (collectionId: string, item: Item) => {
      await runAction(async () => {
        if (item.type === "request") {
          await backend.deleteRequest(collectionId, item.id);
        } else {
          await backend.deleteFolder(collectionId, item.id);
        }
        await reloadWorkspace();
        setSelection((current) => {
          if (current.kind === "request" && current.draft.id === item.id) {
            return { kind: "none" };
          }
          if (
            current.kind === "container" &&
            current.target === "folder" &&
            current.folderId === item.id
          ) {
            return { kind: "none" };
          }
          return current;
        });
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  // ---------------------------------------------------------------------
  // Environments / history
  // ---------------------------------------------------------------------

  const handleCreateEnvironment = useCallback(
    async (name: string) => {
      await runAction(async () => {
        await backend.createEnvironment(name);
        await reloadWorkspace();
      }, `已创建环境「${name}」`);
    },
    [backend, reloadWorkspace, runAction],
  );

  const handleSaveEnvironment = useCallback(
    async (environment: Environment) => {
      await runAction(async () => {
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
          // The backend does not clear active_environment_id on delete; clear
          // it explicitly so later sends/runs never reference a removed env.
          const nextSettings = await backend.setActiveEnvironment(null);
          setSettings(nextSettings);
        }
        await reloadWorkspace();
      });
    },
    [activeEnvironmentId, backend, reloadWorkspace, runAction],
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

  // ---------------------------------------------------------------------
  // Request editor actions
  // ---------------------------------------------------------------------

  const patchRequest = useCallback((draft: Request) => {
    setSelection((current) =>
      current.kind === "request" ? { ...current, draft, dirty: true } : current,
    );
  }, []);

  const saveRequest = useCallback(async () => {
    const current = selectionRef.current;
    if (current.kind !== "request" || !current.collectionId) {
      return;
    }
    await runAction(async () => {
      const saved = await backend.saveRequest(current.collectionId as string, current.draft);
      await reloadWorkspace();
      setSelection((latest) =>
        latest.kind === "request" && latest.draft.id === saved.id
          ? { ...latest, draft: saved, dirty: false, source: "collection" }
          : latest,
      );
    }, `已保存请求「${current.draft.name}」`);
  }, [backend, reloadWorkspace, runAction]);

  const saveRequestAs = useCallback(
    async (targetCollectionId: string) => {
      const current = selectionRef.current;
      if (current.kind !== "request") {
        return;
      }
      await runAction(async () => {
        const created = await backend.createRequest({
          collection_id: targetCollectionId,
          parent_folder_id: null,
          name: current.draft.name || "未命名请求",
          method: current.draft.method,
          url: current.draft.url,
        });
        const saved = await backend.saveRequest(targetCollectionId, {
          ...current.draft,
          id: created.id,
        });
        await reloadWorkspace();
        setSelectedKey(`request:${saved.id}`);
        setSelection((latest) =>
          latest.kind === "request" && latest === current
            ? {
                ...latest,
                draft: saved,
                collectionId: targetCollectionId,
                source: "collection",
                dirty: false,
              }
            : latest,
        );
      }, `已另存请求「${current.draft.name}」`);
    },
    [backend, reloadWorkspace, runAction],
  );

  const isActiveSend = useCallback((seq: number, requestId: string) => {
    const active = activeSendRef.current;
    return (
      !!active &&
      active.seq === seq &&
      active.requestId === requestId &&
      !cancelledSeqsRef.current.has(seq)
    );
  }, []);

  const send = useCallback(async () => {
    const current = selectionRef.current;
    if (current.kind !== "request") {
      return;
    }
    if (current.curlBlocked) {
      setNotice({
        kind: "error",
        message: "cURL 导入存在未处理警告，已阻止发送。请先确认警告。",
      });
      return;
    }
    const seq = requestSeqRef.current + 1;
    requestSeqRef.current = seq;
    const requestId = current.draft.id;
    activeSendRef.current = { seq, requestId };
    cancelledSeqsRef.current.delete(seq);
    setResponse({
      loading: true,
      result: null,
      error: null,
      locallyCancelled: false,
    });

    const args: SendRequestArgs = {
      request_seq: seq,
      request_id: requestId,
      request: current.draft,
      collection_id: current.collectionId,
      environment_id: activeEnvironmentId,
      timeout_ms: null,
    };

    try {
      const responseValue = await backend.sendRequest(args);
      if (!isActiveSend(seq, requestId)) {
        return;
      }
      if (
        !responseValue.accepted ||
        responseValue.request_seq !== seq ||
        responseValue.request_id !== requestId
      ) {
        // Superseded or mismatched response: discard its payload and leave the
        // loading state instead of showing stale data or spinning forever.
        activeSendRef.current = null;
        setResponse({
          loading: false,
          result: null,
          error: null,
          locallyCancelled: false,
        });
        return;
      }
      activeSendRef.current = null;
      if (!responseValue.result) {
        return;
      }
      setResponse({
        loading: false,
        result: responseValue.result,
        error: null,
        locallyCancelled: false,
      });
      // Refresh history in the background; failures must not disturb the UI.
      void reloadWorkspace().catch(() => undefined);
    } catch (error) {
      if (!isActiveSend(seq, requestId)) {
        return;
      }
      activeSendRef.current = null;
      setResponse({
        loading: false,
        result: null,
        error: normalizeError(error),
        locallyCancelled: false,
      });
    }
  }, [activeEnvironmentId, backend, isActiveSend, reloadWorkspace]);

  const cancel = useCallback(async () => {
    const active = activeSendRef.current;
    if (!active) {
      return;
    }
    cancelledSeqsRef.current.add(active.seq);
    activeSendRef.current = null;
    setResponse({
      loading: false,
      result: null,
      error: null,
      locallyCancelled: true,
    });
    try {
      await backend.cancelRequest(active.seq, active.requestId);
    } catch {
      // The UI already shows the cancelled state; ignore backend cancel errors.
    }
  }, [backend]);

  const ackCurlWarnings = useCallback(() => {
    setSelection((current) =>
      current.kind === "request" ? { ...current, curlBlocked: false } : current,
    );
  }, []);

  const handleCurlImported = useCallback(
    (result: CurlImportDto) => {
      resetResponse();
      setSelectedKey(null);
      setSelection({
        kind: "request",
        draft: clone(result.request),
        collectionId: null,
        source: "curl",
        dirty: false,
        curlWarnings: result.warnings ?? [],
        curlBlocked: result.blocked || (result.warnings?.length ?? 0) > 0,
      });
    },
    [resetResponse],
  );

  // ---------------------------------------------------------------------
  // Container editor actions
  // ---------------------------------------------------------------------

  const updateContainer = useCallback(
    (patch: Partial<Collection & Folder>) => {
      setSelection((current) =>
        current.kind === "container"
          ? { ...current, value: { ...current.value, ...patch }, dirty: true }
          : current,
      );
    },
    [],
  );

  const saveContainer = useCallback(async () => {
    const current = selectionRef.current;
    if (current.kind !== "container") {
      return;
    }
    await runAction(async () => {
      // Collection/folder saves replace the whole node on the backend. Merge
      // the edited settings onto the latest structure so concurrent sidebar
      // create/duplicate/move/delete operations are never rolled back.
      const latestCollection = await backend.getCollection(current.collectionId);
      if (current.target === "collection") {
        const saved = await backend.saveCollection({
          ...latestCollection,
          name: current.value.name,
          description: current.value.description,
          variables: current.value.variables,
          auth: current.value.auth,
          scripts: current.value.scripts,
        });
        setSelection((latest) =>
          latest.kind === "container" && latest === current
            ? { ...latest, value: saved, dirty: false }
            : latest,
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
          name: current.value.name,
          description: current.value.description,
          variables: current.value.variables,
          auth: current.value.auth,
          scripts: current.value.scripts,
        });
        setSelection((latest) =>
          latest.kind === "container" && latest === current
            ? { ...latest, value: saved, dirty: false }
            : latest,
        );
      }
      await reloadWorkspace();
    }, "已保存");
  }, [backend, reloadWorkspace, runAction]);

  const deleteContainer = useCallback(async () => {
    const current = selectionRef.current;
    if (current.kind !== "container") {
      return;
    }
    await runAction(async () => {
      if (current.target === "collection") {
        await backend.deleteCollection(current.collectionId);
      } else if (current.folderId) {
        await backend.deleteFolder(current.collectionId, current.folderId);
      }
      await reloadWorkspace();
      setSelection({ kind: "none" });
    });
  }, [backend, reloadWorkspace, runAction]);

  // ---------------------------------------------------------------------
  // Derived view data
  // ---------------------------------------------------------------------

  const requestEditorContext = useMemo(() => {
    if (selection.kind !== "request") {
      return null;
    }
    const collection = selection.collectionId
      ? collections.find((item) => item.id === selection.collectionId) ?? null
      : null;
    if (!collection) {
      const effective =
        selection.draft.auth.type === "inherit"
          ? ({ type: "none" } as const)
          : selection.draft.auth;
      return { effective, inheritLabel: "上级配置" };
    }
    const context = findRequestContext(collection, selection.draft.id);
    const effective = effectiveAuth(
      collection,
      context?.folders ?? [],
      selection.draft,
    );
    return { effective, inheritLabel: "上级配置" };
  }, [collections, selection]);

  const containerAuthContext = useMemo(() => {
    if (selection.kind !== "container") {
      return { effective: { type: "none" } as const };
    }
    if (selection.target === "collection") {
      return { effective: { type: "none" } as const };
    }
    const collection = collections.find((item) => item.id === selection.collectionId);
    const folder = selection.value as Folder;
    if (!collection) {
      return { effective: folder.auth.type === "inherit" ? ({ type: "none" } as const) : folder.auth };
    }
    return { effective: effectiveFolderAuth(collection, folder) };
  }, [collections, selection]);

  const workspaceWarnings = warnings;

  return (
    <main className="app-shell">
      <header className="app-header">
        <div className="brand">
          <h1>Kitepost</h1>
          <p title={dataDir}>本地优先的开源 API 客户端 · 免登录</p>
        </div>

        <div className="header-controls">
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
            className="secondary-button"
            onClick={() => setShowCurlImport(true)}
          >
            导入 cURL
          </button>
          <button
            type="button"
            className="secondary-button"
            onClick={() => setShowImportExport(true)}
          >
            导入/导出
          </button>
          <span className="offline-pill">本地离线</span>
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

      {workspaceWarnings.length > 0 && (
        <div className="banner warning global-banner" role="status">
          工作区存在 {workspaceWarnings.length} 个未知字段：
          {workspaceWarnings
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
        <div className="workspace-grid">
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
            onDeleteCollection={handleDeleteCollection}
            onCreateFolder={handleCreateFolder}
            onCreateRequest={handleCreateRequest}
            onRenameItem={handleRenameItem}
            onDuplicateItem={handleDuplicateItem}
            onMoveItem={handleMoveItem}
            onDeleteItem={handleDeleteItem}
            onOpenHistory={openHistoryEntry}
            onClearHistory={handleClearHistory}
            onCreateEnvironment={handleCreateEnvironment}
            onSaveEnvironment={handleSaveEnvironment}
            onDeleteEnvironment={handleDeleteEnvironment}
          />

          <section className="main-panel">
            {selection.kind === "none" && (
              <div className="empty-state">
                <h2>开始使用 Kitepost</h2>
                <p>
                  从左侧集合选择请求，或新建集合与请求。所有集合、环境、脚本与历史仅保存在本机。
                </p>
              </div>
            )}

            {selection.kind === "container" && (
              <ContainerEditor
                key={`${selection.target}:${selection.collectionId}:${selection.folderId ?? ""}`}
                kind={selection.target}
                name={selection.value.name}
                description={selection.value.description ?? ""}
                variables={selection.value.variables}
                auth={selection.value.auth}
                scripts={selection.value.scripts}
                effectiveAuthValue={containerAuthContext.effective}
                inheritLabel="上级配置"
                dirty={selection.dirty}
                onChangeName={(name) => updateContainer({ name })}
                onChangeDescription={(description) => updateContainer({ description })}
                onChangeVariables={(variables) => updateContainer({ variables })}
                onChangeAuth={(auth) => updateContainer({ auth })}
                onChangeScripts={(scripts) => updateContainer({ scripts })}
                onSave={() => void saveContainer()}
                onDelete={() => void deleteContainer()}
              />
            )}

            {selection.kind === "request" && requestEditorContext && (
              <>
                <RequestEditor
                  key={`${selection.collectionId ?? "draft"}:${selection.draft.id}:${selection.source}`}
                  draft={selection.draft}
                  collectionId={selection.collectionId}
                  draftKind={selection.source}
                  dirty={selection.dirty}
                  collections={collections}
                  effectiveAuthValue={requestEditorContext.effective}
                  inheritLabel={requestEditorContext.inheritLabel}
                  loading={response.loading}
                  curlWarnings={selection.curlWarnings}
                  curlBlocked={selection.curlBlocked}
                  onChange={patchRequest}
                  onSend={() => void send()}
                  onCancel={() => void cancel()}
                  onSave={() => void saveRequest()}
                  onSaveAs={(target) => void saveRequestAs(target)}
                  onAckCurlWarnings={ackCurlWarnings}
                  onExportCurl={() => setShowCurlExport(true)}
                />
                <ResponsePanel state={response} onCancel={() => void cancel()} />
              </>
            )}
          </section>

          <RunPanel
            backend={backend}
            collections={collections}
            environments={environments}
            activeEnvironmentId={activeEnvironmentId}
            onFinished={() => {
              void reloadWorkspace().catch(() => undefined);
            }}
          />
        </div>
      )}

      <ImportExportDialog
        open={showImportExport}
        onClose={() => setShowImportExport(false)}
        backend={backend}
        collections={collections}
        environments={environments}
        selectedCollectionId={
          selection.kind === "container" || selection.kind === "request"
            ? selection.collectionId
            : null
        }
        selectedEnvironmentId={activeEnvironmentId}
        onWorkspaceChanged={reloadWorkspace}
      />

      <CurlImportDialog
        open={showCurlImport}
        onClose={() => setShowCurlImport(false)}
        backend={backend}
        onImported={handleCurlImported}
      />

      <CurlExportDialog
        open={showCurlExport}
        onClose={() => setShowCurlExport(false)}
        backend={backend}
        request={selection.kind === "request" ? selection.draft : null}
      />
    </main>
  );
}
