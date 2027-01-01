import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { tauriBackend, type Backend } from "./backend";
import { ConfirmDialog, type Confirmation } from "./components/Modal";
import { ContainerEditor } from "./components/ContainerEditor";
import { CurlExportDialog, CurlImportDialog } from "./components/CurlDialogs";
import { ImportExportDialog } from "./components/ImportExportDialog";
import { RequestEditor, type DraftKind } from "./components/RequestEditor";
import { ResponsePanel, type ResponseState } from "./components/ResponsePanel";
import { RunPanel } from "./components/RunPanel";
import { Sidebar, type SidebarTab } from "./components/Sidebar";
import {
  clone,
  createEmptyRequest,
  effectiveAuth,
  errorKindLabel,
  findFolderInCollection,
  findRequestContext,
  findRequestInCollection,
  formatTimestamp,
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

const COMPACT_WINDOW = "(max-width: 1120px)";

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

  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [compact, setCompact] = useState(() => !!window.matchMedia?.(COMPACT_WINDOW).matches);
  const [runVisible, setRunVisible] = useState(!compact);
  const showingRunOnly = compact && runVisible;
  const [saving, setSaving] = useState(false);
  const [showImportExport, setShowImportExport] = useState(false);
  const [showCurlImport, setShowCurlImport] = useState(false);
  const [showCurlExport, setShowCurlExport] = useState(false);

  const requestSeqRef = useRef(0);
  const activeSendRef = useRef<{ seq: number; requestId: string } | null>(null);
  const savingRef = useRef(false);
  const selectionRef = useRef<Selection>(selection);
  selectionRef.current = selection;

  useEffect(() => {
    const media = window.matchMedia?.(COMPACT_WINDOW);
    if (!media) return;
    const resize = () => {
      setCompact(media.matches);
      setRunVisible(!media.matches);
    };
    media.addEventListener("change", resize);
    return () => media.removeEventListener("change", resize);
  }, []);

  const applyWorkspace = useCallback((snapshot: WorkspaceSnapshot) => {
    setDataDir(snapshot.data_dir);
    setCollections(snapshot.collections);
    setEnvironments(snapshot.environments);
    setSettings(snapshot.settings ?? {});
    setHistory([...(snapshot.history ?? [])].sort((a, b) => b.sent_at_ms - a.sent_at_ms));
    setWarnings(snapshot.warnings ?? []);
  }, []);

  const reloadSeq = useRef(0);
  const reloadWorkspace = useCallback(async () => {
    const seq = ++reloadSeq.current;
    const snapshot = await backend.getWorkspace();
    if (seq === reloadSeq.current) applyWorkspace(snapshot);
    return snapshot;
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
    const active = activeSendRef.current;
    if (active) void backend.cancelRequest(active.seq, active.requestId).catch(() => undefined);
    activeSendRef.current = null;
    setResponse(IDLE_RESPONSE);
  }, [backend]);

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
  // Selection helpers
  // ---------------------------------------------------------------------

  const navigate = useCallback((key: string | null, next: Selection) => {
    const current = selectionRef.current;
    if (compact) setRunVisible(false);
    if (key && selectedKey === key && current.kind !== "none") return;
    const proceed = () => {
      resetResponse();
      setSelectedKey(key);
      setSelection(next);
    };
    if (current.kind !== "none" && current.dirty) {
      const name = current.kind === "request" ? current.draft.name : current.value.name;
      setConfirmation({
        title: "放弃未保存的修改？",
        message: `「${name || "未命名"}」中的修改将丢失。可以取消并先保存。`,
        action: "放弃修改",
        proceed,
      });
    } else {
      proceed();
    }
  }, [compact, resetResponse, selectedKey]);

  const newRequest = useCallback(() => {
    navigate(null, {
      kind: "request",
      draft: createEmptyRequest("未命名请求"),
      collectionId: null,
      source: "new",
      dirty: false,
      curlWarnings: [],
      curlBlocked: false,
    });
  }, [navigate]);

  const confirmRemoval = useCallback((name: string, proceed: () => void, children = false) => {
    setConfirmation({
      title: `删除「${name}」？`,
      message: children ? "其中的文件夹和请求也会一并删除，此操作无法撤销。" : "此操作无法撤销。",
      action: "确认删除",
      proceed,
    });
  }, []);

  const openRequest = useCallback(
    (
      collection: Collection,
      request: Request & { type?: string },
    ) => {
      const clean = itemToRequest(request);
      navigate(`request:${clean.id}`, {
        kind: "request",
        draft: clone(clean),
        collectionId: collection.id,
        source: "collection",
        dirty: false,
        curlWarnings: [],
        curlBlocked: false,
      });
    },
    [navigate],
  );

  const openCollection = useCallback(
    (collection: Collection) => {
      navigate(`collection:${collection.id}`, {
        kind: "container",
        target: "collection",
        collectionId: collection.id,
        folderId: null,
        value: clone(collection),
        dirty: false,
      });
    },
    [navigate],
  );

  const openFolder = useCallback(
    (collection: Collection, folder: Folder) => {
      navigate(`folder:${folder.id}`, {
        kind: "container",
        target: "folder",
        collectionId: collection.id,
        folderId: folder.id,
        value: clone(itemToFolder(folder as Folder)),
        dirty: false,
      });
    },
    [navigate],
  );

  const openHistoryEntry = useCallback(
    (entry: HistoryEntry) => {
      const draft = clone(entry.request);
      draft.id = newId();
      navigate(`history:${entry.id}`, {
        kind: "request",
        draft,
        collectionId: null,
        source: "history",
        dirty: false,
        curlWarnings: [],
        curlBlocked: false,
      });
    },
    [navigate],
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
            ? { ...current, value: { ...current.value, name } }
            : current,
        );
      });
    },
    [backend, reloadWorkspace, runAction],
  );

  const refreshAfterDelete = useCallback(async () => {
    const snapshot = await reloadWorkspace();
    const current = selectionRef.current;
    if (current.kind === "none" || !current.collectionId) return;
    const collection = snapshot.collections.find((item) => item.id === current.collectionId);
    const exists = collection && (current.kind === "request"
      ? findRequestInCollection(collection, current.draft.id)
      : !current.folderId || findFolderInCollection(collection, current.folderId));
    if (!exists) {
      resetResponse();
      setSelectedKey(null);
      setSelection({ kind: "none" });
    }
  }, [reloadWorkspace, resetResponse]);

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
        await backend.createEnvironment(name);
        await reloadWorkspace();
      }, `已创建环境「${name}」`);
    },
    [backend, reloadWorkspace, runAction],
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

  // Stable callbacks let the sidebar skip rebuilding the entire collection
  // tree on every keystroke in the request editor.
  const askDeleteCollection = useCallback(async (id: string) => {
    const name = collections.find((item) => item.id === id)?.name ?? "集合";
    confirmRemoval(name, () => void handleDeleteCollection(id), true);
  }, [collections, confirmRemoval, handleDeleteCollection]);

  const askDeleteItem = useCallback(async (id: string, item: Item) => {
    confirmRemoval(item.name, () => void handleDeleteItem(id, item), item.type === "folder");
  }, [confirmRemoval, handleDeleteItem]);

  const askDeleteEnvironment = useCallback(async (id: string) => {
    const name = environments.find((item) => item.id === id)?.name ?? "环境";
    confirmRemoval(name, () => void handleDeleteEnvironment(id));
  }, [confirmRemoval, environments, handleDeleteEnvironment]);

  const askClearHistory = useCallback(async () => {
    setConfirmation({
      title: "清空所有历史记录？",
      message: "历史记录将被永久删除，已保存的集合与环境不受影响。",
      action: "确认清空",
      proceed: () => void handleClearHistory(),
    });
  }, [handleClearHistory]);

  // ---------------------------------------------------------------------
  // Request editor actions
  // ---------------------------------------------------------------------

  const patchRequest = useCallback((draft: Request) => {
    setSelection((current) =>
      current.kind === "request" ? { ...current, draft, dirty: true } : current,
    );
  }, []);

  const pickMultipartFile = useCallback(async (index: number) => {
    const current = selectionRef.current;
    if (current.kind !== "request" || current.draft.body.type !== "multipart") return;
    const part = current.draft.body.parts[index];
    if (part?.type !== "file") return;
    try {
      const path = await backend.pickOpenFile({ title: "选择上传文件" });
      if (!path) return;
      setSelection((latest) => {
        if (latest.kind !== "request" || latest.draft.body.type !== "multipart" ||
            latest.draft.body.parts[index] !== part) return latest;
        const parts = latest.draft.body.parts.slice();
        parts[index] = { ...part, path };
        return {
          ...latest,
          dirty: true,
          draft: { ...latest.draft, body: { type: "multipart", parts } },
        };
      });
    } catch (error) {
      reportError(error);
    }
  }, [backend, reportError]);

  const persistRequest = useCallback(async (work: () => Promise<void>, message: string) => {
    if (savingRef.current) return;
    savingRef.current = true;
    setSaving(true);
    try {
      await runAction(work, message);
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }, [runAction]);

  const saveRequest = useCallback(async () => {
    const current = selectionRef.current;
    if (current.kind !== "request" || !current.collectionId) {
      return;
    }
    const collectionId = current.collectionId;
    await persistRequest(async () => {
      const saved = await backend.saveRequest(collectionId, current.draft);
      await reloadWorkspace();
      setSelection((latest) =>
        latest.kind === "request" && latest === current
          ? { ...latest, draft: saved, dirty: false, source: "collection" }
          : latest,
      );
    }, `已保存请求「${current.draft.name}」`);
  }, [backend, reloadWorkspace, persistRequest]);

  const saveRequestAs = useCallback(
    async (targetCollectionId: string) => {
      const current = selectionRef.current;
      if (current.kind !== "request" || current.curlBlocked) return;
      const name = current.draft.name.trim() || "未命名请求";
      await persistRequest(async () => {
        const saved = await backend.createRequest({
          collection_id: targetCollectionId,
          name,
          draft: current.draft,
        });
        const latest = selectionRef.current;
        if (latest.kind === "request" && latest.draft.id === current.draft.id) {
          setSelectedKey(`request:${saved.id}`);
          setSelection({
            ...latest,
            draft: latest === current ? saved : { ...latest.draft, id: saved.id },
            collectionId: targetCollectionId,
            source: "collection",
            dirty: latest !== current,
          });
        }
        await reloadWorkspace();
      }, `已另存请求「${name}」`);
    },
    [backend, reloadWorkspace, persistRequest],
  );

  const isActiveSend = useCallback((seq: number, requestId: string) => {
    const active = activeSendRef.current;
    return (
      !!active &&
      active.seq === seq &&
      active.requestId === requestId
    );
  }, []);

  const send = useCallback(async () => {
    const current = selectionRef.current;
    if (current.kind !== "request") {
      return;
    }
    if (activeSendRef.current) return;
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
    const seq = requestSeqRef.current + 1;
    requestSeqRef.current = seq;
    const requestId = current.draft.id;
    activeSendRef.current = { seq, requestId };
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
        setResponse({ ...IDLE_RESPONSE, error: { kind: "internal", message: "请求未返回结果，请重试。" } });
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
      navigate(null, {
        kind: "request",
        draft: clone(result.request),
        collectionId: null,
        source: "curl",
        dirty: false,
        curlWarnings: result.warnings ?? [],
        curlBlocked: result.blocked || (result.warnings?.length ?? 0) > 0,
      });
    },
    [navigate],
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
      await refreshAfterDelete();
    });
  }, [backend, refreshAfterDelete, runAction]);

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

  useEffect(() => {
    const handleShortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.repeat || event.altKey ||
          event.shiftKey || !(event.ctrlKey || event.metaKey) ||
          confirmation || showCurlImport || showCurlExport || showImportExport || !workspaceLoaded || initError) return;
      if (event.key.toLowerCase() === "n") {
        event.preventDefault();
        newRequest();
      } else if (!showingRunOnly && selection.kind === "container" && event.key.toLowerCase() === "s") {
        event.preventDefault();
        void saveContainer();
      }
    };
    window.addEventListener("keydown", handleShortcut);
    return () => window.removeEventListener("keydown", handleShortcut);
  }, [confirmation, initError, newRequest, saveContainer, selection.kind, showCurlExport, showCurlImport, showImportExport, showingRunOnly, workspaceLoaded]);

  useEffect(() => {
    if (notice?.kind !== "info") return;
    const timer = window.setTimeout(() => setNotice(null), 3500);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const workspaceWarnings = warnings;

  return (
    <main className="app-shell">
      <header className="app-header">
        <div className="brand">
          <svg aria-hidden="true" width="30" height="32" viewBox="0 0 30 32" fill="none">
            <path d="M2 10 17 1l11 8-14 16Z" fill="#2555db"/>
            <path d="M17 1 14 25 28 9Z" fill="#5889ff"/>
            <path d="m2 10 12 3 14-4M14 13l3-12" stroke="white" strokeWidth="1.6"/>
            <path d="M14 25c-3 6-7 1-10 5" stroke="#2555db" strokeWidth="2" strokeLinecap="round"/>
          </svg>
          <h1 title={dataDir}>
            <button type="button" aria-label="返回工作区首页" onClick={() => navigate(null, { kind: "none" })}>
              Kitepost
            </button>
          </h1>
        </div>

        <div className="header-controls">
          <button type="button" className="primary-button" title="Ctrl / ⌘ + N"
            onClick={newRequest} disabled={!workspaceLoaded || !!initError}>
            ＋ 新请求
          </button>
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
          <button type="button" className="secondary-button run-toggle" aria-controls="batch-runner"
            aria-pressed={runVisible} onClick={() => setRunVisible(!runVisible)}>
            {showingRunOnly ? "返回编辑" : "批量运行"}
          </button>
          <span title={dataDir} className="offline-pill">本地工作区</span>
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
        <div className={`workspace-grid${runVisible ? "" : " run-hidden"}`}>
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
            onOpenHistory={openHistoryEntry}
            onClearHistory={askClearHistory}
            onCreateEnvironment={handleCreateEnvironment}
            onSaveEnvironment={handleSaveEnvironment}
            onDeleteEnvironment={askDeleteEnvironment}
          />

          <section className="main-panel" hidden={showingRunOnly}>
            {selection.kind === "none" && (
              <div className="empty-state">
                <h2>{collections.length || history.length ? "继续调试" : "发送第一个请求"}</h2>
                <p>直接输入 URL 试发请求，也可以导入 cURL 或 Postman 集合。</p>
                <button type="button" className="primary-button" onClick={newRequest} disabled={!!initError}>
                  新建临时请求 <kbd>Ctrl / ⌘ N</kbd>
                </button>
                {history.length > 0 && sidebarTab !== "history" && (
                  <section className="recent-requests" aria-label="最近请求">
                    <h3>最近请求</h3>
                    <p>点击打开历史草稿，不会自动发送。</p>
                    {history.slice(0, 5).map((entry) => (
                      <button key={entry.id} type="button" onClick={() => openHistoryEntry(entry)}>
                        <span className={`method-tag method-${entry.request.method.toLowerCase()}`}>
                          {entry.request.method}
                        </span>
                        <span title={entry.request_path}>{entry.request_path}</span>
                        <span>{formatTimestamp(entry.sent_at_ms)}</span>
                      </button>
                    ))}
                  </section>
                )}
                <p className="shortcut-hint">Ctrl / ⌘ + Enter 发送　·　Ctrl / ⌘ + S 保存　·　Ctrl / ⌘ + F 查找响应</p>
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
                onDelete={() => confirmRemoval(selection.value.name, () => void deleteContainer(), true)}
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
                  saving={saving}
                  shortcutsEnabled={!showingRunOnly && !confirmation && !showCurlImport && !showCurlExport && !showImportExport}
                  curlWarnings={selection.curlWarnings}
                  curlBlocked={selection.curlBlocked}
                  onChange={patchRequest}
                  onPickFile={(index) => void pickMultipartFile(index)}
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

      {confirmation && <ConfirmDialog value={confirmation} onClose={() => setConfirmation(null)} />}

      {showImportExport && (
        <ImportExportDialog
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
          onWorkspaceChanged={async () => { await reloadWorkspace(); }}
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
        <CurlExportDialog
          onClose={() => setShowCurlExport(false)}
          backend={backend}
          request={selection.kind === "request" ? selection.draft : null}
        />
      )}
    </main>
  );
}
