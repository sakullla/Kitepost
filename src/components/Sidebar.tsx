import {
  memo,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type MouseEvent,
} from "react";
import { FileText } from "lucide-react";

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
import {
  BookmarkPlus,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  Copy,
  FilePlus2,
  Folder as FolderIcon,
  FolderInput,
  FolderOpen,
  FolderPlus,
  Layers,
  MoreHorizontal,
  Pencil,
  Play,
  Plus,
  Search,
  Trash2,
} from "./ui/Icons";
import {
  PopoverMenu,
  PopoverMenuSurface,
  type PopoverMenuEntry,
} from "./ui/PopoverMenu";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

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

export type HistoryDateBucket = "today" | "yesterday" | "week" | "older";

export interface HistoryGroup {
  id: HistoryDateBucket;
  label: string;
  entries: HistoryEntry[];
}

export function groupHistoryByDate(
  entries: HistoryEntry[],
  nowMs: number = Date.now(),
): HistoryGroup[] {
  const now = new Date(nowMs);
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfYesterday = startOfToday - 24 * 60 * 60 * 1000;
  const startOfWeek = startOfToday - 6 * 24 * 60 * 60 * 1000;

  const buckets: Record<HistoryDateBucket, HistoryEntry[]> = {
    today: [],
    yesterday: [],
    week: [],
    older: [],
  };

  for (const entry of entries) {
    if (entry.sent_at_ms >= startOfToday) {
      buckets.today.push(entry);
    } else if (entry.sent_at_ms >= startOfYesterday) {
      buckets.yesterday.push(entry);
    } else if (entry.sent_at_ms >= startOfWeek) {
      buckets.week.push(entry);
    } else {
      buckets.older.push(entry);
    }
  }

  const order: Array<{ id: HistoryDateBucket; label: string }> = [
    { id: "today", label: "今天" },
    { id: "yesterday", label: "昨天" },
    { id: "week", label: "7 天内" },
    { id: "older", label: "更早" },
  ];

  return order
    .filter((group) => buckets[group.id].length > 0)
    .map((group) => ({
      id: group.id,
      label: group.label,
      entries: buckets[group.id],
    }));
}

interface SidebarProps {
  activeTab: SidebarTab;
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
  onExportMarkdown?: (collectionId: string, folderId: string | null) => void;
  onOpenHistory: (entry: HistoryEntry) => void;
  onSaveHistoryAsRequest?: (entry: HistoryEntry) => void;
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

function buildItemMenuEntries(
  collection: Collection,
  item: Item,
  folderPath: string | null,
  onAction: (action: PendingAction, initial?: string) => void,
  onDuplicateItem: (collectionId: string, itemId: string) => Promise<void>,
  onDeleteItem: (collectionId: string, item: Item) => Promise<void>,
  onRunCollection?: (collectionId: string, folderPath: string | null) => void,
  onExportMarkdown?: (collectionId: string, folderId: string | null) => void,
): PopoverMenuEntry[] {
  const entries: PopoverMenuEntry[] = [];
  if (item.type === "folder") {
    if (onRunCollection) {
      entries.push({
        id: "run-folder",
        label: "运行此文件夹",
        icon: <Play size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () => onRunCollection(collection.id, folderPath),
      });
    }
    if (onExportMarkdown) {
      entries.push({
        id: "export-markdown",
        label: "导出 Markdown 文档",
        ariaLabel: `导出文件夹 ${item.name} 为 Markdown 文档`,
        icon: <FileText size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () => onExportMarkdown(collection.id, item.id),
      });
    }
    entries.push(
      {
        id: "new-req",
        label: "新建请求",
        ariaLabel: `在文件夹 ${item.name} 新建请求`,
        icon: <FilePlus2 size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () =>
          onAction({
            kind: "newRequest",
            collectionId: collection.id,
            parentFolderId: item.id,
          }),
      },
      {
        id: "new-folder",
        label: "新建文件夹",
        ariaLabel: `在文件夹 ${item.name} 新建文件夹`,
        icon: <FolderPlus size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () =>
          onAction({
            kind: "newFolder",
            collectionId: collection.id,
            parentFolderId: item.id,
          }),
      },
      { type: "divider", id: "div-folder" },
    );
  }

  entries.push(
    {
      id: "duplicate",
      label: "复制",
      ariaLabel: `复制 ${item.name}`,
      icon: <Copy size={13} strokeWidth={1.85} aria-hidden="true" />,
      onSelect: () => void onDuplicateItem(collection.id, item.id),
    },
    {
      id: "rename",
      label: "重命名",
      ariaLabel: `重命名 ${item.name}`,
      icon: <Pencil size={13} strokeWidth={1.85} aria-hidden="true" />,
      onSelect: () =>
        onAction(
          {
            kind: "renameItem",
            collectionId: collection.id,
            item,
            initial: item.name,
          },
          item.name,
        ),
    },
    {
      id: "move",
      label: "移动",
      ariaLabel: `移动 ${item.name}`,
      icon: <FolderInput size={13} strokeWidth={1.85} aria-hidden="true" />,
      onSelect: () =>
        onAction({
          kind: "moveItem",
          collectionId: collection.id,
          item,
        }),
    },
    { type: "divider", id: "div-danger" },
    {
      id: "delete",
      label: "删除",
      ariaLabel: `删除 ${item.name}`,
      icon: <Trash2 size={13} strokeWidth={1.85} aria-hidden="true" />,
      danger: true,
      onSelect: () => void onDeleteItem(collection.id, item),
    },
  );
  return entries;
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
  onExportMarkdown?: (collectionId: string, folderId: string | null) => void;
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
  onExportMarkdown,
  onOpenContextMenu,
  onStartDrag,
  onEndDrag,
  onDragOverItem,
  onDropItem,
}: TreeRowProps) {
  if (matches && !matches.has(item.id)) return null;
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

    const menuEntries = buildItemMenuEntries(
      collection,
      item,
      folderPath,
      onAction,
      onDuplicateItem,
      onDeleteItem,
      onRunCollection,
      onExportMarkdown,
    );

    return (
      <li className="tree-node">
        <div
          className={`tree-row folder-row${selectedKey === key ? " selected" : ""}${isDragging ? " dragging" : ""}${dropClass}`}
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
            {isCollapsed ? (
              <ChevronRight size={13} strokeWidth={2} aria-hidden="true" />
            ) : (
              <ChevronDown size={13} strokeWidth={2} aria-hidden="true" />
            )}
          </button>
          <button
            type="button"
            className="tree-label folder-label"
            title={item.name}
            aria-label={`文件夹 ${item.name}`}
            onClick={() => onSelectFolder(collection, item)}
          >
            {isCollapsed ? (
              <FolderIcon size={13} strokeWidth={1.85} className="tree-node-icon" aria-hidden="true" />
            ) : (
              <FolderOpen size={13} strokeWidth={1.85} className="tree-node-icon" aria-hidden="true" />
            )}
            <span className="tree-label-text">
              <HighlightedLabel text={item.name} term={term} />
            </span>
          </button>
          <span className="tree-hover-actions">
            <button
              type="button"
              className="tree-quick-add"
              aria-label={`快捷在 ${item.name} 新建请求`}
              title="新建请求"
              onClick={(event) => {
                event.stopPropagation();
                onAction({
                  kind: "newRequest",
                  collectionId: collection.id,
                  parentFolderId: item.id,
                });
              }}
            >
              <Plus size={13} strokeWidth={2} aria-hidden="true" />
            </button>
            <PopoverMenu
              ariaLabel={`更多操作 ${item.name}`}
              menuLabel={`文件夹 ${item.name} 操作`}
              triggerClassName="more-button"
              triggerContent={<MoreHorizontal size={13} strokeWidth={2} aria-hidden="true" />}
              entries={menuEntries}
            />
          </span>
        </div>
        {!isCollapsed && (
          <ul className="tree-list tree-children" data-depth={depth}>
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
                onExportMarkdown={onExportMarkdown}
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
  const itemMenuEntries = buildItemMenuEntries(
    collection,
    item,
    null,
    onAction,
    onDuplicateItem,
    onDeleteItem,
    onRunCollection,
    onExportMarkdown,
  );

  return (
    <li className="tree-node">
      <div
        className={`tree-row request-row${selectedKey === key ? " selected" : ""}${isDragging ? " dragging" : ""}${dropClass}`}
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
          title={`${item.method} ${item.name}${item.url ? ` · ${item.url}` : ""}`}
          aria-label={`${item.method} ${item.name}`}
          onClick={() => onOpenRequest(collection, item)}
        >
          <span className={`method-tag method-${item.method.toLowerCase()}`}>{item.method}</span>
          <span className="tree-label-text">
            <HighlightedLabel text={item.name} term={term} />
          </span>
        </button>
        <span className="tree-hover-actions">
          <PopoverMenu
            ariaLabel={`更多操作 ${item.name}`}
            menuLabel={`请求 ${item.name} 操作`}
            triggerClassName="more-button"
            triggerContent={<MoreHorizontal size={13} strokeWidth={2} aria-hidden="true" />}
            entries={itemMenuEntries}
          />
        </span>
      </div>
    </li>
  );
}

const HISTORY_PAGE_SIZE = 100;

export const Sidebar = memo(function Sidebar(props: SidebarProps) {
  const {
    activeTab,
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
    onExportMarkdown,
    onOpenHistory,
    onSaveHistoryAsRequest,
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

  const groupedHistory = useMemo(
    () => groupHistoryByDate(visibleHistory.slice(0, historyLimit)),
    [historyLimit, visibleHistory],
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
    if (!pending) return "";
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

  const moveSelectOptions = useMemo<SelectOption[]>(() => {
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
    const opts: SelectOption[] = [{ value: "", label: "根目录" }];
    for (const { folder, depth } of flattenFolders(moveCollection)) {
      if (!excluded.has(folder.id)) {
        opts.push({ value: folder.id, label: `${"　".repeat(depth)}${folder.name}` });
      }
    }
    return opts;
  }, [moveCollection, pending]);

  const methodFilterOptions = useMemo<SelectOption<HttpMethod | "">[]>(
    () => [
      { value: "", label: "全部" },
      ...HTTP_METHODS.map((method) => ({
        value: method,
        label: method,
        className: `method-option-${method.toLowerCase()}`,
      })),
    ],
    [],
  );

  const buildCollectionMenuEntries = (collection: Collection): PopoverMenuEntry[] => {
    const entries: PopoverMenuEntry[] = [];
    if (onRunCollection) {
      entries.push({
        id: "run-col",
        label: "运行此集合",
        icon: <Play size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () => onRunCollection(collection.id, null),
      });
    }
    if (onExportMarkdown) {
      entries.push({
        id: "export-markdown",
        label: "导出 Markdown 文档",
        ariaLabel: `导出集合 ${collection.name} 为 Markdown 文档`,
        icon: <FileText size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () => onExportMarkdown(collection.id, null),
      });
    }
    entries.push(
      {
        id: "new-req",
        label: "新建请求",
        ariaLabel: `在 ${collection.name} 新建请求`,
        icon: <FilePlus2 size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () =>
          startAction({
            kind: "newRequest",
            collectionId: collection.id,
            parentFolderId: null,
          }),
      },
      {
        id: "new-folder",
        label: "新建文件夹",
        ariaLabel: `在 ${collection.name} 新建文件夹`,
        icon: <FolderPlus size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () =>
          startAction({
            kind: "newFolder",
            collectionId: collection.id,
            parentFolderId: null,
          }),
      },
      { type: "divider", id: "div-col" },
      {
        id: "rename-col",
        label: "重命名",
        ariaLabel: `重命名集合 ${collection.name}`,
        icon: <Pencil size={13} strokeWidth={1.85} aria-hidden="true" />,
        onSelect: () =>
          startAction(
            {
              kind: "renameCollection",
              collectionId: collection.id,
              initial: collection.name,
            },
            collection.name,
          ),
      },
      {
        id: "delete-col",
        label: "删除",
        ariaLabel: `删除集合 ${collection.name}`,
        icon: <Trash2 size={13} strokeWidth={1.85} aria-hidden="true" />,
        danger: true,
        onSelect: () => void onDeleteCollection(collection.id),
      },
    );
    return entries;
  };

  const viewTitle =
    activeTab === "collections" ? "集合" : activeTab === "history" ? "历史" : "环境";

  const contextMenuEntries: PopoverMenuEntry[] = contextMenu
    ? contextMenu.kind === "collection"
      ? buildCollectionMenuEntries(contextMenu.collection)
      : buildItemMenuEntries(
          contextMenu.collection,
          contextMenu.item,
          contextMenu.folderPath,
          (action, initial) => startAction(action, initial),
          onDuplicateItem,
          onDeleteItem,
          onRunCollection,
          onExportMarkdown,
        )
    : [];

  return (
    <aside className="sidebar" data-testid="app-sidebar">
      <div className="sidebar-header">
        <span className="sidebar-header-title">{viewTitle}</span>
        {activeTab === "collections" && (
          <div className="sidebar-header-actions">
            {collections.length > 0 && (
              <>
                <button
                  type="button"
                  className="icon-ghost-button"
                  aria-label="全部展开"
                  title="全部展开"
                  onClick={expandAll}
                >
                  <ChevronsUpDown size={14} strokeWidth={1.8} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className="icon-ghost-button"
                  aria-label="全部折叠"
                  title="全部折叠"
                  onClick={collapseAll}
                >
                  <ChevronsDownUp size={14} strokeWidth={1.8} aria-hidden="true" />
                </button>
              </>
            )}
            <button
              type="button"
              className="primary-button small sidebar-new-col-btn"
              onClick={() => startAction({ kind: "newCollection" })}
            >
              <Plus size={13} strokeWidth={2} aria-hidden="true" />
              新建集合
            </button>
          </div>
        )}
        {activeTab === "history" && (
          <button
            type="button"
            className="secondary-button small danger-outline"
            disabled={!history.length}
            onClick={() => void onClearHistory()}
          >
            清空历史
          </button>
        )}
      </div>

      {activeTab !== "environments" && (
        <div className="sidebar-filter-bar">
          <div className="sidebar-search-wrap">
            <Search size={13} strokeWidth={1.8} className="sidebar-search-icon" aria-hidden="true" />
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
          </div>
          {activeTab === "collections" && (
            <SelectMenu<HttpMethod | "">
              ariaLabel="按 HTTP 方法筛选"
              value={methodFilter}
              options={methodFilterOptions}
              size="sm"
              align="right"
              className="sidebar-method-filter"
              onChange={setMethodFilter}
            />
          )}
        </div>
      )}

      {activeTab === "collections" && (
        <div className="sidebar-content" role="tabpanel" aria-label="集合">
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
                <SelectMenu
                  ariaLabel="目标文件夹"
                  value={moveTarget}
                  options={moveSelectOptions}
                  size="sm"
                  onChange={setMoveTarget}
                />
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

          {collections.length === 0 && (
            <div className="sidebar-empty">
              <Layers size={22} strokeWidth={1.5} aria-hidden="true" />
              <p className="muted">暂无集合，点击“新建集合”开始组织请求。</p>
            </div>
          )}

          {collections.length > 0 && matches?.size === 0 && (
            <p className="muted sidebar-empty-note">没有匹配的集合或请求</p>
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
                      {isCollapsed ? (
                        <ChevronRight size={13} strokeWidth={2} aria-hidden="true" />
                      ) : (
                        <ChevronDown size={13} strokeWidth={2} aria-hidden="true" />
                      )}
                    </button>
                    <button
                      type="button"
                      className="tree-label collection-label"
                      title={collection.name}
                      aria-label={`集合 ${collection.name}`}
                      onClick={() => onSelectCollection(collection)}
                    >
                      <Layers size={13} strokeWidth={1.85} className="tree-node-icon accent" aria-hidden="true" />
                      <span className="tree-label-text">
                        <HighlightedLabel text={collection.name} term={term} />
                      </span>
                    </button>
                    <span className="tree-hover-actions">
                      <button
                        type="button"
                        className="tree-quick-add"
                        aria-label={`快捷在 ${collection.name} 新建请求`}
                        title="新建请求"
                        onClick={(event) => {
                          event.stopPropagation();
                          startAction({
                            kind: "newRequest",
                            collectionId: collection.id,
                            parentFolderId: null,
                          });
                        }}
                      >
                        <Plus size={13} strokeWidth={2} aria-hidden="true" />
                      </button>
                      <PopoverMenu
                        ariaLabel={`更多操作 ${collection.name}`}
                        menuLabel={`集合 ${collection.name} 操作`}
                        triggerClassName="more-button"
                        triggerContent={<MoreHorizontal size={13} strokeWidth={2} aria-hidden="true" />}
                        entries={buildCollectionMenuEntries(collection)}
                      />
                    </span>
                  </div>

                  {!isCollapsed && (
                    <ul className="tree-list tree-children collection-items" data-depth={0}>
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
                          onExportMarkdown={onExportMarkdown}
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

          {history.length === 0 && <p className="muted sidebar-empty-note">暂无历史记录</p>}
          {history.length > 0 && !visibleHistory.length && (
            <p className="muted sidebar-empty-note">没有匹配的历史记录</p>
          )}

          <div className="history-groups">
            {groupedHistory.map((group) => (
              <section
                key={group.id}
                className="history-group"
                data-testid={`history-group-${group.id}`}
                aria-label={group.label}
              >
                <h4 className="history-group-heading">
                  <span>{group.label}</span>
                  <span className="history-group-count">{group.entries.length}</span>
                </h4>
                <ul className="history-list">
                  {group.entries.map((entry) => (
                    <li key={entry.id} className="history-row">
                      <button
                        type="button"
                        className="history-item"
                        onClick={() => onOpenHistory(entry)}
                      >
                        <span className="history-item-top">
                          <span className={`method-tag method-${entry.request.method.toLowerCase()}`}>
                            {entry.request.method}
                          </span>
                          <span className="history-path" title={entry.request_path}>
                            {entry.request_path}
                          </span>
                        </span>
                        <span className="history-meta">
                          {entry.status_code ? (
                            <span
                              className={`history-status-code ${statusCodeClass(entry.status_code)}`}
                            >
                              状态 {entry.status_code}
                            </span>
                          ) : (
                            <span className="history-status-code status-5xx">未收到响应</span>
                          )}
                          {entry.duration_ms != null && (
                            <span className="history-duration">{entry.duration_ms}ms</span>
                          )}
                          <span className="history-time">{formatTimestamp(entry.sent_at_ms)}</span>
                        </span>
                      </button>
                      {onSaveHistoryAsRequest && (
                        <button
                          type="button"
                          className="history-save-btn"
                          aria-label="保存为集合请求"
                          title="保存为集合请求"
                          onClick={(event) => {
                            event.stopPropagation();
                            onSaveHistoryAsRequest(entry);
                          }}
                        >
                          <BookmarkPlus size={13} strokeWidth={1.85} aria-hidden="true" />
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              </section>
            ))}
          </div>

          {visibleHistory.length > historyLimit && (
            <button
              type="button"
              className="secondary-button small history-load-more"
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
        <PopoverMenuSurface
          ariaLabel={
            contextMenu.kind === "collection"
              ? "集合操作"
              : contextMenu.item.type === "folder"
                ? "文件夹操作"
                : "请求操作"
          }
          entries={contextMenuEntries}
          onClose={() => setContextMenu(null)}
          className="tree-context-menu"
          style={{
            position: "fixed",
            left: `${Math.max(8, Math.min(contextMenu.x, (typeof window !== "undefined" ? window.innerWidth : 1024) - 190))}px`,
            top: `${Math.max(8, Math.min(contextMenu.y, (typeof window !== "undefined" ? window.innerHeight : 768) - 250))}px`,
          }}
        />
      )}
    </aside>
  );
});
