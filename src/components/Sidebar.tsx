import {
  memo,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type MouseEvent,
  type ReactNode,
} from "react";

import { formatTimestamp, statusCodeClass } from "../lib";
import {
  HTTP_METHODS,
  type Collection,
  type Environment,
  type Folder,
  type HistoryEntry,
  type HttpMethod,
  type Item,
  type Request,
} from "../types";
import { EnvironmentPanel } from "./EnvironmentPanel";

export type SidebarTab = "collections" | "history" | "environments";
type HistoryStatusFilter = "all" | "2xx" | "3xx" | "4xx" | "5xx" | "failed";
type DropPosition = "before" | "inside" | "after";

type PendingAction =
  | { kind: "newCollection" }
  | { kind: "newFolder"; collectionId: string; parentFolderId: string | null }
  | { kind: "newRequest"; collectionId: string; parentFolderId: string | null }
  | { kind: "renameCollection"; collectionId: string; initial: string }
  | { kind: "renameItem"; collectionId: string; item: Item; initial: string }
  | { kind: "moveItem"; collectionId: string; item: Item };

interface DragState {
  collectionId: string;
  itemId: string;
  parentFolderId: string | null;
  index: number;
  descendantIds: Set<string>;
}

interface DropIndicator {
  collectionId: string;
  targetId: string;
  position: DropPosition;
}

type ContextMenuState =
  | {
      kind: "collection";
      x: number;
      y: number;
      collection: Collection;
    }
  | {
      kind: "item";
      x: number;
      y: number;
      collection: Collection;
      item: Item;
      folderPath: string | null;
    };

interface SidebarProps {
  activeTab: SidebarTab;
  onTabChange: (tab: SidebarTab) => void;
  collections: Collection[];
  environments: Environment[];
  activeEnvironmentId: string | null;
  history: HistoryEntry[];
  selectedKey: string | null;
  onOpenRequest: (collection: Collection, request: Request) => void;
  onSelectCollection: (collection: Collection) => void;
  onSelectFolder: (collection: Collection, folder: Folder) => void;
  onCreateCollection: (name: string) => Promise<void>;
  onRenameCollection: (id: string, name: string) => Promise<void>;
  onDeleteCollection: (id: string) => Promise<void>;
  onCreateFolder: (
    collectionId: string,
    parentFolderId: string | null,
    name: string,
  ) => Promise<void>;
  onCreateRequest: (
    collectionId: string,
    parentFolderId: string | null,
    name: string,
  ) => Promise<void>;
  onRenameItem: (collectionId: string, item: Item, name: string) => Promise<void>;
  onDuplicateItem: (collectionId: string, itemId: string) => Promise<void>;
  onMoveItem: (
    collectionId: string,
    itemId: string,
    targetFolderId: string | null,
    targetIndex?: number | null,
  ) => Promise<void>;
  onDeleteItem: (collectionId: string, item: Item) => Promise<void>;
  onRunCollection?: (collectionId: string, folderPath: string | null) => void;
  onOpenHistory: (entry: HistoryEntry) => void;
  onClearHistory: () => Promise<void>;
  onCreateEnvironment: (name: string) => Promise<boolean>;
  onSaveEnvironment: (environment: Environment) => Promise<boolean>;
  onDeleteEnvironment: (id: string) => Promise<void>;
  onOpenEnvironment?: (environment: Environment) => void;
  onSetActiveEnvironment?: (id: string | null) => Promise<void> | void;
  onDuplicateEnvironment?: (environment: Environment) => Promise<void> | void;
  selectedEnvironmentId?: string | null;
  dirtyEnvironmentIds?: Set<string>;
}

function flattenFolders(collection: Collection): { folder: Folder; depth: number }[] {
  const out: { folder: Folder; depth: number }[] = [];
  const walk = (items: Item[], depth: number) => {
    for (const item of items) {
      if (item.type === "folder") {
        out.push({ folder: item, depth });
        walk(item.items, depth + 1);
      }
    }
  };
  walk(collection.items, 0);
  return out;
}

function folderDescendants(folder: Folder): Set<string> {
  const ids = new Set<string>();
  const walk = (items: Item[]) => {
    for (const item of items) {
      ids.add(item.id);
      if (item.type === "folder") {
        walk(item.items);
      }
    }
  };
  walk(folder.items);
  return ids;
}

function collectAllCollapsibleIds(collections: Collection[]): Set<string> {
  const ids = new Set<string>();
  const walk = (items: Item[]) => {
    for (const item of items) {
      if (item.type === "folder") {
        ids.add(item.id);
        walk(item.items);
      }
    }
  };
  for (const collection of collections) {
    ids.add(collection.id);
    walk(collection.items);
  }
  return ids;
}

function HighlightedLabel({ text, term }: { text: string; term: string }) {
  if (!term) return <>{text}</>;
  const idx = text.toLowerCase().indexOf(term);
  if (idx < 0) return <>{text}</>;
  return (
    <>
      {text.slice(0, idx)}
      <mark className="tree-match">{text.slice(idx, idx + term.length)}</mark>
      {text.slice(idx + term.length)}
    </>
  );
}

// Keep the original objects for editing and moving. Filtering a collection's
// items in place could silently drop hidden siblings on the next save.
function matchingIds(
  collections: Collection[],
  term: string,
  methodFilter: HttpMethod | "",
): Set<string> | null {
  if (!term && !methodFilter) return null;
  const matches = new Set<string>();

  function visit(node: Collection | Item, parentTextMatched = false): boolean {
    if ("method" in node) {
      const methodOk = !methodFilter || node.method === methodFilter;
      const label = `${node.method} ${node.name} ${node.url}`.toLowerCase();
      const textOk = !term || parentTextMatched || label.includes(term);
      if (methodOk && textOk) {
        matches.add(node.id);
        return true;
      }
      return false;
    }

    const selfTextMatched = !term ? false : parentTextMatched || node.name.toLowerCase().includes(term);
    let anyChildMatched = false;
    for (const child of node.items) {
      if (visit(child, selfTextMatched)) {
        anyChildMatched = true;
      }
    }

    if (anyChildMatched || (!methodFilter && selfTextMatched)) {
      matches.add(node.id);
      return true;
    }
    return false;
  }

  for (const collection of collections) {
    visit(collection);
  }
  return matches;
}

function matchesHistoryStatus(entry: HistoryEntry, filter: HistoryStatusFilter): boolean {
  if (filter === "all") return true;
  const code = entry.status_code ?? null;
  switch (filter) {
    case "2xx":
      return code !== null && code >= 200 && code < 300;
    case "3xx":
      return code !== null && code >= 300 && code < 400;
    case "4xx":
      return code !== null && code >= 400 && code < 500;
    case "5xx":
      return code !== null && code >= 500;
    case "failed":
      return code === null || code >= 400;
  }
}

function RowActions({ name, children }: { name: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  return (
    <span
      className="row-actions"
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false);
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          setOpen(false);
          trigger.current?.focus();
        }
      }}
    >
      <button
        ref={trigger}
        type="button"
        className="more-button"
        aria-label={`更多操作 ${name}`}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        ⋯
      </button>
      {open && (
        <span className="row-options" onClick={() => setOpen(false)}>
          {children}
        </span>
      )}
    </span>
  );
}

function ItemActionButtons({
  collection,
  item,
  onAction,
  onDuplicateItem,
  onDeleteItem,
}: {
  collection: Collection;
  item: Item;
  onAction: (action: PendingAction, initial?: string) => void;
  onDuplicateItem: (collectionId: string, itemId: string) => Promise<void>;
  onDeleteItem: (collectionId: string, item: Item) => Promise<void>;
}) {
  return (
    <span className="item-actions">
      <button
        type="button"
        className="link-button"
        aria-label={`复制 ${item.name}`}
        onClick={() => void onDuplicateItem(collection.id, item.id)}
      >
        复制
      </button>
      <button
        type="button"
        className="link-button"
        aria-label={`重命名 ${item.name}`}
        onClick={() =>
          onAction(
            {
              kind: "renameItem",
              collectionId: collection.id,
              item,
              initial: item.name,
            },
            item.name,
          )
        }
      >
        重命名
      </button>
      <button
        type="button"
        className="link-button"
        aria-label={`移动 ${item.name}`}
        onClick={() =>
          onAction({
            kind: "moveItem",
            collectionId: collection.id,
            item,
          })
        }
      >
        移动
      </button>
      <button
        type="button"
        className="link-button danger"
        aria-label={`删除 ${item.name}`}
        onClick={() => void onDeleteItem(collection.id, item)}
      >
        删除
      </button>
    </span>
  );
}

interface TreeRowProps {
  collection: Collection;
  item: Item;
  parentFolderId: string | null;
  parentFolderPath: string[];
  siblingIndex: number;
  depth: number;
  selectedKey: string | null;
  collapsed: Set<string>;
  matches: Set<string> | null;
  term: string;
  dragState: DragState | null;
  dropIndicator: DropIndicator | null;
  toggleCollapse: (id: string) => void;
  onOpenRequest: (collection: Collection, request: Request) => void;
  onSelectFolder: (collection: Collection, folder: Folder) => void;
  onAction: (action: PendingAction, initial?: string) => void;
  onDuplicateItem: (collectionId: string, itemId: string) => Promise<void>;
  onDeleteItem: (collectionId: string, item: Item) => Promise<void>;
  onRunCollection?: (collectionId: string, folderPath: string | null) => void;
  onOpenContextMenu: (menu: ContextMenuState) => void;
  onStartDrag: (event: DragEvent<HTMLDivElement>, drag: DragState) => void;
  onEndDrag: () => void;
  onDragOverItem: (
    event: DragEvent<HTMLDivElement>,
    collectionId: string,
    targetItem: Item,
  ) => void;
  onDropItem: (
    event: DragEvent<HTMLDivElement>,
    collectionId: string,
    targetParentId: string | null,
    targetIndex: number,
    targetItem: Item,
  ) => void;
}

function TreeRow({
  collection,
  item,
  parentFolderId,
  parentFolderPath,
  siblingIndex,
  depth,
  selectedKey,
  collapsed,
  matches,
  term,
  dragState,
  dropIndicator,
  toggleCollapse,
  onOpenRequest,
  onSelectFolder,
  onAction,
  onDuplicateItem,
  onDeleteItem,
  onRunCollection,
  onOpenContextMenu,
  onStartDrag,
  onEndDrag,
  onDragOverItem,
  onDropItem,
}: TreeRowProps) {
  if (matches && !matches.has(item.id)) return null;
  const indent = { paddingLeft: `${Math.min(depth, 5) * 12}px` };
  const isDragging = dragState?.itemId === item.id;
  const dropClass =
    dropIndicator &&
    dropIndicator.collectionId === collection.id &&
    dropIndicator.targetId === item.id
      ? ` drop-${dropIndicator.position}`
      : "";

  const handleDragStart = (event: DragEvent<HTMLDivElement>) => {
    const descendantIds = item.type === "folder" ? folderDescendants(item) : new Set<string>();
    onStartDrag(event, {
      collectionId: collection.id,
      itemId: item.id,
      parentFolderId,
      index: siblingIndex,
      descendantIds,
    });
  };

  if (item.type === "folder") {
    const isCollapsed = !matches && collapsed.has(item.id);
    const key = `folder:${item.id}`;
    const folderPathSegments = [...parentFolderPath, item.name];
    const folderPath = folderPathSegments.join("/");

    return (
      <li className="tree-node">
        <div
          className={`tree-row${selectedKey === key ? " selected" : ""}${isDragging ? " dragging" : ""}${dropClass}`}
          style={indent}
          draggable
          data-testid={`tree-row-folder-${item.id}`}
          onDragStart={handleDragStart}
          onDragEnd={onEndDrag}
          onDragOver={(event) => onDragOverItem(event, collection.id, item)}
          onDrop={(event) => onDropItem(event, collection.id, parentFolderId, siblingIndex, item)}
          onContextMenu={(event: MouseEvent<HTMLDivElement>) => {
            event.preventDefault();
            onOpenContextMenu({
              kind: "item",
              x: event.clientX,
              y: event.clientY,
              collection,
              item,
              folderPath,
            });
          }}
        >
          <button
            type="button"
            className="tree-toggle"
            disabled={!!matches}
            aria-expanded={!isCollapsed}
            aria-label={`${isCollapsed ? "展开" : "折叠"} ${item.name}`}
            onClick={() => toggleCollapse(item.id)}
          >
            {isCollapsed ? "▸" : "▾"}
          </button>
          <button
            type="button"
            className="tree-label folder-label"
            title={item.name}
            onClick={() => onSelectFolder(collection, item)}
          >
            📁 <HighlightedLabel text={item.name} term={term} />
          </button>
          <RowActions name={item.name}>
            {onRunCollection && (
              <button
                type="button"
                aria-label={`运行文件夹 ${item.name}`}
                onClick={() => onRunCollection(collection.id, folderPath)}
              >
                运行此文件夹
              </button>
            )}
            <button
              type="button"
              aria-label={`在文件夹 ${item.name} 新建请求`}
              title="新建请求"
              onClick={() =>
                onAction({
                  kind: "newRequest",
                  collectionId: collection.id,
                  parentFolderId: item.id,
                })
              }
            >
              新建请求
            </button>
            <button
              type="button"
              aria-label={`在文件夹 ${item.name} 新建文件夹`}
              title="新建文件夹"
              onClick={() =>
                onAction({
                  kind: "newFolder",
                  collectionId: collection.id,
                  parentFolderId: item.id,
                })
              }
            >
              新建文件夹
            </button>
            <ItemActionButtons
              collection={collection}
              item={item}
              onAction={onAction}
              onDuplicateItem={onDuplicateItem}
              onDeleteItem={onDeleteItem}
            />
          </RowActions>
        </div>
        {!isCollapsed && (
          <ul className="tree-list">
            {item.items.map((child, idx) => (
              <TreeRow
                key={child.id}
                collection={collection}
                item={child}
                parentFolderId={item.id}
                parentFolderPath={folderPathSegments}
                siblingIndex={idx}
                depth={depth + 1}
                selectedKey={selectedKey}
                collapsed={collapsed}
                matches={matches}
                term={term}
                dragState={dragState}
                dropIndicator={dropIndicator}
                toggleCollapse={toggleCollapse}
                onOpenRequest={onOpenRequest}
                onSelectFolder={onSelectFolder}
                onAction={onAction}
                onDuplicateItem={onDuplicateItem}
                onDeleteItem={onDeleteItem}
                onRunCollection={onRunCollection}
                onOpenContextMenu={onOpenContextMenu}
                onStartDrag={onStartDrag}
                onEndDrag={onEndDrag}
                onDragOverItem={onDragOverItem}
                onDropItem={onDropItem}
              />
            ))}
          </ul>
        )}
      </li>
    );
  }

  const key = `request:${item.id}`;
  return (
    <li className="tree-node">
      <div
        className={`tree-row${selectedKey === key ? " selected" : ""}${isDragging ? " dragging" : ""}${dropClass}`}
        style={indent}
        draggable
        data-testid={`tree-row-request-${item.id}`}
        onDragStart={handleDragStart}
        onDragEnd={onEndDrag}
        onDragOver={(event) => onDragOverItem(event, collection.id, item)}
        onDrop={(event) => onDropItem(event, collection.id, parentFolderId, siblingIndex, item)}
        onContextMenu={(event: MouseEvent<HTMLDivElement>) => {
          event.preventDefault();
          onOpenContextMenu({
            kind: "item",
            x: event.clientX,
            y: event.clientY,
            collection,
            item,
            folderPath: null,
          });
        }}
      >
        <button
          type="button"
          className="tree-label request-label"
          title={item.name}
          aria-label={`${item.method} ${item.name}`}
          onClick={() => onOpenRequest(collection, item)}
        >
          <span className={`method-tag method-${item.method.toLowerCase()}`}>{item.method}</span>
          <HighlightedLabel text={item.name} term={term} />
        </button>
        <RowActions name={item.name}>
          <ItemActionButtons
            collection={collection}
            item={item}
            onAction={onAction}
            onDuplicateItem={onDuplicateItem}
            onDeleteItem={onDeleteItem}
          />
        </RowActions>
      </div>
    </li>
  );
}

const HISTORY_PAGE_SIZE = 100;

export const Sidebar = memo(function Sidebar(props: SidebarProps) {
  const {
    activeTab,
    onTabChange,
    collections,
    environments,
    activeEnvironmentId,
    history,
    selectedKey,
    onOpenRequest,
    onSelectCollection,
    onSelectFolder,
    onCreateCollection,
    onRenameCollection,
    onDeleteCollection,
    onCreateFolder,
    onCreateRequest,
    onRenameItem,
    onDuplicateItem,
    onMoveItem,
    onDeleteItem,
    onRunCollection,
    onOpenHistory,
    onClearHistory,
    onCreateEnvironment,
    onSaveEnvironment,
    onDeleteEnvironment,
    onOpenEnvironment,
    onSetActiveEnvironment,
    onDuplicateEnvironment,
    selectedEnvironmentId,
    dirtyEnvironmentIds,
  } = props;

  const [search, setSearch] = useState("");
  const [methodFilter, setMethodFilter] = useState<HttpMethod | "">("");
  const [historyStatusFilter, setHistoryStatusFilter] = useState<HistoryStatusFilter>("all");
  const [historyLimit, setHistoryLimit] = useState(HISTORY_PAGE_SIZE);
  const updateSearch = (value: string) => {
    setSearch(value);
    setHistoryLimit(HISTORY_PAGE_SIZE);
  };
  const term = search.trim().toLowerCase();
  const matches = useMemo(
    () => matchingIds(collections, term, methodFilter),
    [collections, methodFilter, term],
  );
  const visibleHistory = useMemo(
    () =>
      activeTab !== "history"
        ? history
        : history.filter((entry) => {
            if (!matchesHistoryStatus(entry, historyStatusFilter)) return false;
            if (!term) return true;
            return `${entry.request.method} ${entry.request_path} ${entry.request.url} ${entry.status_code ?? ""}`
              .toLowerCase()
              .includes(term);
          }),
    [activeTab, history, historyStatusFilter, term],
  );

  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [pending, setPending] = useState<PendingAction | null>(null);
  const [nameInput, setNameInput] = useState("");
  const [moveTarget, setMoveTarget] = useState("");
  const [busy, setBusy] = useState(false);

  // Drag-and-drop state
  const dragRef = useRef<DragState | null>(null);
  const [dragState, setDragState] = useState<DragState | null>(null);
  const [dropIndicator, setDropIndicator] = useState<DropIndicator | null>(null);

  // Right-click context menu state
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);
  const contextMenuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!contextMenu) return;
    const handlePointerDown = (event: globalThis.MouseEvent) => {
      if (contextMenuRef.current && !contextMenuRef.current.contains(event.target as Node)) {
        setContextMenu(null);
      }
    };
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setContextMenu(null);
      }
    };
    window.addEventListener("mousedown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("mousedown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [contextMenu]);

  const toggleCollapse = (id: string) => {
    setCollapsed((current) => {
      const next = new Set(current);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
  };

  const expandAll = () => setCollapsed(new Set());
  const collapseAll = () => setCollapsed(collectAllCollapsibleIds(collections));

  const startAction = (action: PendingAction, initial = "") => {
    setPending(action);
    setNameInput(initial);
    setMoveTarget("");
    setContextMenu(null);
  };

  const handleStartDrag = (event: DragEvent<HTMLDivElement>, drag: DragState) => {
    dragRef.current = drag;
    setDragState(drag);
    setDropIndicator(null);
    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = "move";
      try {
        event.dataTransfer.setData(
          "application/x-kitepost-item",
          JSON.stringify({ collectionId: drag.collectionId, itemId: drag.itemId }),
        );
      } catch {
        // jsdom or restricted DataTransfer
      }
    }
  };

  const handleEndDrag = () => {
    dragRef.current = null;
    setDragState(null);
    setDropIndicator(null);
  };

  const canDropOnTarget = (
    drag: DragState,
    collectionId: string,
    targetId: string | null,
  ): boolean => {
    if (drag.collectionId !== collectionId) return false;
    if (targetId && (drag.itemId === targetId || drag.descendantIds.has(targetId))) {
      return false;
    }
    return true;
  };

  const computeDropPosition = (
    event: DragEvent<HTMLDivElement>,
    isFolder: boolean,
  ): DropPosition => {
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.height > 0) {
      const ratio = (event.clientY - rect.top) / rect.height;
      if (isFolder) {
        if (ratio < 0.25) return "before";
        if (ratio > 0.75) return "after";
        return "inside";
      }
      return ratio < 0.5 ? "before" : "after";
    }
    // Deterministic fallback when layout geometry is unavailable (e.g. jsdom tests).
    if (isFolder) return "inside";
    return event.clientY > 0 ? "after" : "before";
  };

  const handleDragOverCollection = (event: DragEvent<HTMLDivElement>, collectionId: string) => {
    const drag = dragRef.current;
    if (!drag || !canDropOnTarget(drag, collectionId, null)) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    setDropIndicator({ collectionId, targetId: collectionId, position: "inside" });
  };

  const handleDropCollection = (event: DragEvent<HTMLDivElement>, collectionId: string) => {
    event.preventDefault();
    const drag = dragRef.current;
    handleEndDrag();
    if (!drag || !canDropOnTarget(drag, collectionId, null)) return;
    if (drag.parentFolderId === null) return;
    void onMoveItem(collectionId, drag.itemId, null, null);
  };

  const handleDragOverItem = (
    event: DragEvent<HTMLDivElement>,
    collectionId: string,
    targetItem: Item,
  ) => {
    const drag = dragRef.current;
    if (!drag || !canDropOnTarget(drag, collectionId, targetItem.id)) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    const position = computeDropPosition(event, targetItem.type === "folder");
    setDropIndicator({ collectionId, targetId: targetItem.id, position });
  };

  const handleDropItem = (
    event: DragEvent<HTMLDivElement>,
    collectionId: string,
    targetParentId: string | null,
    targetSiblingIndex: number,
    targetItem: Item,
  ) => {
    event.preventDefault();
    const drag = dragRef.current;
    const position =
      dropIndicator &&
      dropIndicator.collectionId === collectionId &&
      dropIndicator.targetId === targetItem.id
        ? dropIndicator.position
        : computeDropPosition(event, targetItem.type === "folder");
    handleEndDrag();

    if (!drag || !canDropOnTarget(drag, collectionId, targetItem.id)) return;

    if (position === "inside" && targetItem.type === "folder") {
      if (drag.parentFolderId === targetItem.id) return;
      void onMoveItem(collectionId, drag.itemId, targetItem.id, null);
      return;
    }

    const rawIndex = position === "before" ? targetSiblingIndex : targetSiblingIndex + 1;
    let adjustedIndex = rawIndex;
    if (drag.parentFolderId === targetParentId) {
      if (drag.index < rawIndex) {
        adjustedIndex = rawIndex - 1;
      }
      if (adjustedIndex === drag.index) {
        return;
      }
    }
    void onMoveItem(collectionId, drag.itemId, targetParentId, Math.max(0, adjustedIndex));
  };

  const submitPending = async () => {
    if (!pending || busy) {
      return;
    }
    setBusy(true);
    try {
      switch (pending.kind) {
        case "newCollection":
          if (nameInput.trim()) {
            await onCreateCollection(nameInput.trim());
          }
          break;
        case "newFolder":
          if (nameInput.trim()) {
            await onCreateFolder(pending.collectionId, pending.parentFolderId, nameInput.trim());
          }
          break;
        case "newRequest":
          if (nameInput.trim()) {
            await onCreateRequest(pending.collectionId, pending.parentFolderId, nameInput.trim());
          }
          break;
        case "renameCollection":
          if (nameInput.trim()) {
            await onRenameCollection(pending.collectionId, nameInput.trim());
          }
          break;
        case "renameItem":
          if (nameInput.trim()) {
            await onRenameItem(pending.collectionId, pending.item, nameInput.trim());
          }
          break;
        case "moveItem":
          await onMoveItem(
            pending.collectionId,
            pending.item.id,
            moveTarget === "" ? null : moveTarget,
            null,
          );
          break;
      }
      setPending(null);
      setNameInput("");
      setMoveTarget("");
    } finally {
      setBusy(false);
    }
  };

  const pendingLabel = (() => {
    if (!pending) {
      return "";
    }
    switch (pending.kind) {
      case "newCollection":
        return "新建集合";
      case "newFolder":
        return "新建文件夹";
      case "newRequest":
        return "新建请求";
      case "renameCollection":
        return "重命名集合";
      case "renameItem":
        return "重命名条目";
      case "moveItem":
        return `移动「${pending.item.name}」到`;
    }
  })();

  const moveCollection =
    pending?.kind === "moveItem"
      ? collections.find((collection) => collection.id === pending.collectionId) ?? null
      : null;
  const moveOptions = (() => {
    if (!pending || pending.kind !== "moveItem" || !moveCollection) {
      return [];
    }
    const excluded = new Set<string>();
    if (pending.item.type === "folder") {
      excluded.add(pending.item.id);
      for (const id of folderDescendants(pending.item)) {
        excluded.add(id);
      }
    }
    return flattenFolders(moveCollection).filter(({ folder }) => !excluded.has(folder.id));
  })();

  return (
    <aside className="sidebar">
      <div className="sidebar-tabs" role="tablist" aria-label="工作区导航">
        {(
          [
            ["collections", "集合"],
            ["history", "历史"],
            ["environments", "环境"],
          ] as [SidebarTab, string][]
        ).map(([tab, label]) => (
          <button
            key={tab}
            type="button"
            role="tab"
            aria-selected={activeTab === tab}
            className={`sidebar-tab ${activeTab === tab ? "active" : ""}`}
            onClick={() => {
              updateSearch("");
              setMethodFilter("");
              setHistoryStatusFilter("all");
              onTabChange(tab);
            }}
          >
            {label}
          </button>
        ))}
      </div>

      {activeTab !== "environments" && (
        <div className="sidebar-filter-bar">
          <input
            type="search"
            className="sidebar-search"
            aria-label={activeTab === "history" ? "搜索历史" : "搜索集合"}
            placeholder={activeTab === "history" ? "搜索名称、URL、状态码" : "搜索名称、方法、URL"}
            value={search}
            onChange={(event) => updateSearch(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape") updateSearch("");
            }}
          />
          {activeTab === "collections" && (
            <select
              className="sidebar-method-filter"
              aria-label="按 HTTP 方法筛选"
              value={methodFilter}
              onChange={(event) => setMethodFilter(event.target.value as HttpMethod | "")}
            >
              <option value="">全部方法</option>
              {HTTP_METHODS.map((method) => (
                <option key={method} value={method}>
                  {method}
                </option>
              ))}
            </select>
          )}
        </div>
      )}

      {activeTab === "collections" && (
        <div className="sidebar-content" role="tabpanel" aria-label="集合">
          <div className="sidebar-toolbar">
            <button
              type="button"
              className="primary-button small"
              onClick={() => startAction({ kind: "newCollection" })}
            >
              新建集合
            </button>
            {collections.length > 0 && (
              <div className="button-row">
                <button
                  type="button"
                  className="secondary-button small"
                  aria-label="全部展开"
                  onClick={expandAll}
                >
                  全部展开
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  aria-label="全部折叠"
                  onClick={collapseAll}
                >
                  全部折叠
                </button>
              </div>
            )}
          </div>

          {pending && (
            <form
              className="inline-form"
              onSubmit={(event) => {
                event.preventDefault();
                void submitPending();
              }}
            >
              <label className="inline-form-label">{pendingLabel}</label>
              {pending.kind === "moveItem" ? (
                <select
                  aria-label="目标文件夹"
                  value={moveTarget}
                  onChange={(event) => setMoveTarget(event.target.value)}
                >
                  <option value="">根目录</option>
                  {moveOptions.map(({ folder, depth }) => (
                    <option key={folder.id} value={folder.id}>
                      {`${"　".repeat(depth)}${folder.name}`}
                    </option>
                  ))}
                </select>
              ) : (
                <input
                  autoFocus
                  aria-label="名称输入"
                  value={nameInput}
                  placeholder="名称"
                  onChange={(event) => setNameInput(event.target.value)}
                />
              )}
              <div className="button-row">
                <button
                  type="submit"
                  className="primary-button small"
                  disabled={busy || (pending.kind !== "moveItem" && !nameInput.trim())}
                >
                  确定
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  onClick={() => setPending(null)}
                >
                  取消
                </button>
              </div>
            </form>
          )}

          {collections.length === 0 && <p className="muted">暂无集合，点击“新建集合”开始。</p>}

          {collections.length > 0 && matches?.size === 0 && (
            <p className="muted">没有匹配的集合或请求</p>
          )}
          <ul className="collection-tree">
            {collections.map((collection) => {
              if (matches && !matches.has(collection.id)) return null;
              const isCollapsed = !matches && collapsed.has(collection.id);
              const isCollectionDrop =
                dropIndicator?.collectionId === collection.id &&
                dropIndicator.targetId === collection.id;
              return (
                <li key={collection.id} className="collection-node">
                  <div
                    className={`tree-row collection-row${
                      selectedKey === `collection:${collection.id}` ? " selected" : ""
                    }${isCollectionDrop ? " drop-inside" : ""}`}
                    data-testid={`tree-row-collection-${collection.id}`}
                    onDragOver={(event) => handleDragOverCollection(event, collection.id)}
                    onDrop={(event) => handleDropCollection(event, collection.id)}
                    onContextMenu={(event: MouseEvent<HTMLDivElement>) => {
                      event.preventDefault();
                      setContextMenu({
                        kind: "collection",
                        x: event.clientX,
                        y: event.clientY,
                        collection,
                      });
                    }}
                  >
                    <button
                      type="button"
                      className="tree-toggle"
                      disabled={!!matches}
                      aria-expanded={!isCollapsed}
                      aria-label={`${isCollapsed ? "展开" : "折叠"}集合 ${collection.name}`}
                      onClick={() => toggleCollapse(collection.id)}
                    >
                      {isCollapsed ? "▸" : "▾"}
                    </button>
                    <button
                      type="button"
                      className="tree-label collection-label"
                      title={collection.name}
                      onClick={() => onSelectCollection(collection)}
                    >
                      📦 <HighlightedLabel text={collection.name} term={term} />
                    </button>
                    <RowActions name={collection.name}>
                      {onRunCollection && (
                        <button
                          type="button"
                          aria-label={`运行集合 ${collection.name}`}
                          onClick={() => onRunCollection(collection.id, null)}
                        >
                          运行此集合
                        </button>
                      )}
                      <button
                        type="button"
                        aria-label={`在 ${collection.name} 新建请求`}
                        title="新建请求"
                        onClick={() =>
                          startAction({
                            kind: "newRequest",
                            collectionId: collection.id,
                            parentFolderId: null,
                          })
                        }
                      >
                        新建请求
                      </button>
                      <button
                        type="button"
                        aria-label={`在 ${collection.name} 新建文件夹`}
                        title="新建文件夹"
                        onClick={() =>
                          startAction({
                            kind: "newFolder",
                            collectionId: collection.id,
                            parentFolderId: null,
                          })
                        }
                      >
                        新建文件夹
                      </button>
                      <button
                        type="button"
                        className="link-button"
                        aria-label={`重命名集合 ${collection.name}`}
                        onClick={() =>
                          startAction(
                            {
                              kind: "renameCollection",
                              collectionId: collection.id,
                              initial: collection.name,
                            },
                            collection.name,
                          )
                        }
                      >
                        重命名
                      </button>
                      <button
                        type="button"
                        className="link-button danger"
                        aria-label={`删除集合 ${collection.name}`}
                        onClick={() => void onDeleteCollection(collection.id)}
                      >
                        删除
                      </button>
                    </RowActions>
                  </div>

                  {!isCollapsed && (
                    <ul className="tree-list collection-items">
                      {collection.items.map((item, idx) => (
                        <TreeRow
                          key={item.id}
                          collection={collection}
                          item={item}
                          parentFolderId={null}
                          parentFolderPath={[]}
                          siblingIndex={idx}
                          depth={1}
                          selectedKey={selectedKey}
                          collapsed={collapsed}
                          matches={matches}
                          term={term}
                          dragState={dragState}
                          dropIndicator={dropIndicator}
                          toggleCollapse={toggleCollapse}
                          onOpenRequest={onOpenRequest}
                          onSelectFolder={onSelectFolder}
                          onAction={(action, initial) => startAction(action, initial)}
                          onDuplicateItem={onDuplicateItem}
                          onDeleteItem={onDeleteItem}
                          onRunCollection={onRunCollection}
                          onOpenContextMenu={setContextMenu}
                          onStartDrag={handleStartDrag}
                          onEndDrag={handleEndDrag}
                          onDragOverItem={handleDragOverItem}
                          onDropItem={handleDropItem}
                        />
                      ))}
                    </ul>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {activeTab === "history" && (
        <div className="sidebar-content" role="tabpanel" aria-label="历史">
          <div className="sidebar-toolbar">
            <div className="history-status-filters" role="group" aria-label="按状态码筛选历史">
              {(
                [
                  ["all", "全部"],
                  ["2xx", "2xx"],
                  ["3xx", "3xx"],
                  ["4xx", "4xx"],
                  ["5xx", "5xx"],
                  ["failed", "失败"],
                ] as [HistoryStatusFilter, string][]
              ).map(([filterId, label]) => (
                <button
                  key={filterId}
                  type="button"
                  className={`filter-chip${historyStatusFilter === filterId ? " active" : ""}`}
                  aria-pressed={historyStatusFilter === filterId}
                  onClick={() => {
                    setHistoryStatusFilter(filterId);
                    setHistoryLimit(HISTORY_PAGE_SIZE);
                  }}
                >
                  {label}
                </button>
              ))}
            </div>
            <button
              type="button"
              className="secondary-button small danger-outline"
              disabled={!history.length}
              onClick={() => void onClearHistory()}
            >
              清空历史
            </button>
          </div>
          {history.length === 0 && <p className="muted">暂无历史记录</p>}
          {history.length > 0 && !visibleHistory.length && (
            <p className="muted">没有匹配的历史记录</p>
          )}
          <ul className="history-list">
            {visibleHistory.slice(0, historyLimit).map((entry) => (
              <li key={entry.id}>
                <button
                  type="button"
                  className="history-item"
                  onClick={() => onOpenHistory(entry)}
                >
                  <span className={`method-tag method-${entry.request.method.toLowerCase()}`}>
                    {entry.request.method}
                  </span>
                  <span className="history-path">{entry.request_path}</span>
                  <span className="history-meta">
                    {entry.status_code ? (
                      <span className={`history-status-code ${statusCodeClass(entry.status_code)}`}>
                        状态 {entry.status_code}
                      </span>
                    ) : (
                      <span className="history-status-code status-5xx">未收到响应</span>
                    )}
                    {" · "}
                    {formatTimestamp(entry.sent_at_ms)}
                  </span>
                </button>
              </li>
            ))}
          </ul>
          {visibleHistory.length > historyLimit && (
            <button
              type="button"
              className="secondary-button small"
              onClick={() => setHistoryLimit((limit) => limit + HISTORY_PAGE_SIZE)}
            >
              显示更多（剩余 {visibleHistory.length - historyLimit} 条）
            </button>
          )}
        </div>
      )}

      <EnvironmentPanel
        visible={activeTab === "environments"}
        environments={environments}
        activeEnvironmentId={activeEnvironmentId}
        selectedEnvironmentId={selectedEnvironmentId}
        dirtyEnvironmentIds={dirtyEnvironmentIds}
        onCreate={onCreateEnvironment}
        onSave={onSaveEnvironment}
        onDelete={onDeleteEnvironment}
        onOpenEnvironment={onOpenEnvironment}
        onSetActiveEnvironment={onSetActiveEnvironment}
        onDuplicateEnvironment={onDuplicateEnvironment}
      />

      {contextMenu && (
        <div
          ref={contextMenuRef}
          className="tree-context-menu"
          role="menu"
          aria-label={
            contextMenu.kind === "collection"
              ? "集合操作"
              : contextMenu.item.type === "folder"
                ? "文件夹操作"
                : "请求操作"
          }
          style={{
            left: `${Math.max(8, Math.min(contextMenu.x, (typeof window !== "undefined" ? window.innerWidth : 1024) - 180))}px`,
            top: `${Math.max(8, Math.min(contextMenu.y, (typeof window !== "undefined" ? window.innerHeight : 768) - 240))}px`,
          }}
        >
          {contextMenu.kind === "collection" && (
            <>
              {onRunCollection && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    onRunCollection(contextMenu.collection.id, null);
                    setContextMenu(null);
                  }}
                >
                  运行此集合
                </button>
              )}
              <button
                type="button"
                role="menuitem"
                onClick={() =>
                  startAction({
                    kind: "newRequest",
                    collectionId: contextMenu.collection.id,
                    parentFolderId: null,
                  })
                }
              >
                新建请求
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() =>
                  startAction({
                    kind: "newFolder",
                    collectionId: contextMenu.collection.id,
                    parentFolderId: null,
                  })
                }
              >
                新建文件夹
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() =>
                  startAction(
                    {
                      kind: "renameCollection",
                      collectionId: contextMenu.collection.id,
                      initial: contextMenu.collection.name,
                    },
                    contextMenu.collection.name,
                  )
                }
              >
                重命名
              </button>
              <button
                type="button"
                role="menuitem"
                className="danger"
                onClick={() => {
                  const id = contextMenu.collection.id;
                  setContextMenu(null);
                  void onDeleteCollection(id);
                }}
              >
                删除
              </button>
            </>
          )}

          {contextMenu.kind === "item" && (
            <>
              {contextMenu.item.type === "folder" && onRunCollection && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    onRunCollection(contextMenu.collection.id, contextMenu.folderPath);
                    setContextMenu(null);
                  }}
                >
                  运行此文件夹
                </button>
              )}
              {contextMenu.item.type === "folder" && (
                <>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() =>
                      startAction({
                        kind: "newRequest",
                        collectionId: contextMenu.collection.id,
                        parentFolderId: contextMenu.item.id,
                      })
                    }
                  >
                    新建请求
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() =>
                      startAction({
                        kind: "newFolder",
                        collectionId: contextMenu.collection.id,
                        parentFolderId: contextMenu.item.id,
                      })
                    }
                  >
                    新建文件夹
                  </button>
                </>
              )}
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  const { collection, item } = contextMenu;
                  setContextMenu(null);
                  void onDuplicateItem(collection.id, item.id);
                }}
              >
                复制
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() =>
                  startAction(
                    {
                      kind: "renameItem",
                      collectionId: contextMenu.collection.id,
                      item: contextMenu.item,
                      initial: contextMenu.item.name,
                    },
                    contextMenu.item.name,
                  )
                }
              >
                重命名
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() =>
                  startAction({
                    kind: "moveItem",
                    collectionId: contextMenu.collection.id,
                    item: contextMenu.item,
                  })
                }
              >
                移动
              </button>
              <button
                type="button"
                role="menuitem"
                className="danger"
                onClick={() => {
                  const { collection, item } = contextMenu;
                  setContextMenu(null);
                  void onDeleteItem(collection.id, item);
                }}
              >
                删除
              </button>
            </>
          )}
        </div>
      )}
    </aside>
  );
});
