import { memo, useMemo, useRef, useState, type ReactNode } from "react";

import { formatTimestamp } from "../lib";
import type { Collection, Environment, Folder, HistoryEntry, Item, Request } from "../types";
import { EnvironmentPanel } from "./EnvironmentPanel";

export type SidebarTab = "collections" | "history" | "environments";

type PendingAction =
  | { kind: "newCollection" }
  | { kind: "newFolder"; collectionId: string; parentFolderId: string | null }
  | { kind: "newRequest"; collectionId: string; parentFolderId: string | null }
  | { kind: "renameCollection"; collectionId: string; initial: string }
  | { kind: "renameItem"; collectionId: string; item: Item; initial: string }
  | { kind: "moveItem"; collectionId: string; item: Item };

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
  ) => Promise<void>;
  onDeleteItem: (collectionId: string, item: Item) => Promise<void>;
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

interface TreeRowProps {
  collection: Collection;
  item: Item;
  depth: number;
  selectedKey: string | null;
  collapsed: Set<string>;
  matches: Set<string> | null;
  toggleCollapse: (id: string) => void;
  onOpenRequest: (collection: Collection, request: Request) => void;
  onSelectFolder: (collection: Collection, folder: Folder) => void;
  onAction: (action: PendingAction, initial?: string) => void;
  onDuplicateItem: (collectionId: string, itemId: string) => Promise<void>;
  onDeleteItem: (collectionId: string, item: Item) => Promise<void>;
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

// Keep the original objects for editing and moving. Filtering a collection's
// items in place could silently drop hidden siblings on the next save.
function matchingIds(collections: Collection[], term: string) {
  if (!term) return null;
  const matches = new Set<string>();
  function visit(node: Collection | Item, parentMatched = false) {
    const label = "method" in node ? `${node.method} ${node.name} ${node.url}` : node.name;
    const matched = parentMatched || label.toLowerCase().includes(term);
    if (matched) matches.add(node.id);
    if ("items" in node) {
      for (const child of node.items) {
        visit(child, matched);
        if (matches.has(child.id)) matches.add(node.id);
      }
    }
  }
  for (const collection of collections) visit(collection);
  return matches;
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

function TreeRow({
  collection,
  item,
  depth,
  selectedKey,
  collapsed,
  matches,
  toggleCollapse,
  onOpenRequest,
  onSelectFolder,
  onAction,
  onDuplicateItem,
  onDeleteItem,
}: TreeRowProps) {
  if (matches && !matches.has(item.id)) return null;
  const indent = { paddingLeft: `${Math.min(depth, 5) * 12}px` };
  if (item.type === "folder") {
    const isCollapsed = !matches && collapsed.has(item.id);
    const key = `folder:${item.id}`;
    return (
      <li className="tree-node">
        <div className={`tree-row ${selectedKey === key ? "selected" : ""}`} style={indent}>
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
            📁 {item.name}
          </button>
          <RowActions name={item.name}>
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
            {item.items.map((child) => (
              <TreeRow
                key={child.id}
                collection={collection}
                item={child}
                depth={depth + 1}
                selectedKey={selectedKey}
                collapsed={collapsed}
                matches={matches}
                toggleCollapse={toggleCollapse}
                onOpenRequest={onOpenRequest}
                onSelectFolder={onSelectFolder}
                onAction={onAction}
                onDuplicateItem={onDuplicateItem}
                onDeleteItem={onDeleteItem}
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
      <div className={`tree-row ${selectedKey === key ? "selected" : ""}`} style={indent}>
        <button
          type="button"
          className="tree-label request-label"
          title={item.name}
          aria-label={`${item.method} ${item.name}`}
          onClick={() => onOpenRequest(collection, item)}
        >
          <span className={`method-tag method-${item.method.toLowerCase()}`}>{item.method}</span>
          {item.name}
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
  const [historyLimit, setHistoryLimit] = useState(HISTORY_PAGE_SIZE);
  const updateSearch = (value: string) => {
    setSearch(value);
    setHistoryLimit(HISTORY_PAGE_SIZE);
  };
  const term = search.trim().toLowerCase();
  const matches = useMemo(() => matchingIds(collections, term), [collections, term]);
  const visibleHistory = useMemo(
    () => !term || activeTab !== "history" ? history : history.filter((entry) =>
      `${entry.request.method} ${entry.request_path} ${entry.request.url} ${entry.status_code ?? ""}`
        .toLowerCase().includes(term),
    ),
    [activeTab, history, term],
  );
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [pending, setPending] = useState<PendingAction | null>(null);
  const [nameInput, setNameInput] = useState("");
  const [moveTarget, setMoveTarget] = useState("");
  const [busy, setBusy] = useState(false);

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

  const startAction = (action: PendingAction, initial = "") => {
    setPending(action);
    setNameInput(initial);
    setMoveTarget("");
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
            onClick={() => { updateSearch(""); onTabChange(tab); }}
          >
            {label}
          </button>
        ))}
      </div>

      {activeTab !== "environments" && (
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
                <button type="submit" className="primary-button small" disabled={busy || (pending.kind !== "moveItem" && !nameInput.trim())}>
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

          {collections.length > 0 && matches?.size === 0 && <p className="muted">没有匹配的集合或请求</p>}
          <ul className="collection-tree">
            {collections.map((collection) => {
              if (matches && !matches.has(collection.id)) return null;
              const isCollapsed = !matches && collapsed.has(collection.id);
              return (
                <li key={collection.id} className="collection-node">
                  <div
                    className={`tree-row collection-row ${
                      selectedKey === `collection:${collection.id}` ? "selected" : ""
                    }`}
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
                      📦 {collection.name}
                    </button>
                    <RowActions name={collection.name}>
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
                      {collection.items.map((item) => (
                        <TreeRow
                          key={item.id}
                          collection={collection}
                          item={item}
                          depth={1}
                          selectedKey={selectedKey}
                          collapsed={collapsed}
                          matches={matches}
                          toggleCollapse={toggleCollapse}
                          onOpenRequest={onOpenRequest}
                          onSelectFolder={onSelectFolder}
                          onAction={(action, initial) => startAction(action, initial)}
                          onDuplicateItem={onDuplicateItem}
                          onDeleteItem={onDeleteItem}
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
          {history.length > 0 && !visibleHistory.length && <p className="muted">没有匹配的历史记录</p>}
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
                    {entry.status_code ? `状态 ${entry.status_code} · ` : ""}
                    {formatTimestamp(entry.sent_at_ms)}
                  </span>
                </button>
              </li>
            ))}
          </ul>
          {visibleHistory.length > historyLimit && (
            <button type="button" className="secondary-button small"
              onClick={() => setHistoryLimit((limit) => limit + HISTORY_PAGE_SIZE)}>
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
    </aside>
  );
});
