import {
  useEffect,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent,
  type MouseEvent,
} from "react";

import { formatShortcut } from "../hooks/useShortcuts";
import {
  getTabTitle,
  getTabTooltip,
  type CloseTabScope,
  type WorkbenchTab,
} from "../state/workbench";
import type { Collection, SplitDirection } from "../types";
import {
  Columns2,
  Copy,
  Folder,
  Globe,
  Layers,
  Pin,
  PinOff,
  Plus,
  Rows2,
  X,
} from "./ui/Icons";
import { PopoverMenuSurface, type PopoverMenuEntry } from "./ui/PopoverMenu";

interface TabBarProps {
  tabs: WorkbenchTab[];
  collections: Collection[];
  activeTabId: string | null;
  splitDirection: SplitDirection;
  showSplitToggle: boolean;
  onActivate: (tabId: string) => void;
  onNewRequest: () => void;
  onRequestClose: (scope: CloseTabScope, tabId?: string) => void;
  onTogglePin: (tabId: string) => void;
  onDuplicateTab: (tabId: string) => void;
  onReorderTab: (fromTabId: string, toTabId: string, position: "before" | "after") => void;
  onToggleSplitDirection: () => void;
}

interface ContextMenuState {
  tabId: string;
  x: number;
  y: number;
}

interface DropIndicator {
  tabId: string;
  position: "before" | "after";
}

export function TabBar({
  tabs,
  collections,
  activeTabId,
  splitDirection,
  showSplitToggle,
  onActivate,
  onNewRequest,
  onRequestClose,
  onTogglePin,
  onDuplicateTab,
  onReorderTab,
  onToggleSplitDirection,
}: TabBarProps) {
  const [menu, setMenu] = useState<ContextMenuState | null>(null);
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [dropIndicator, setDropIndicator] = useState<DropIndicator | null>(null);
  const dragIdRef = useRef<string | null>(null);
  const tabButtonRefs = useRef<Map<string, HTMLButtonElement>>(new Map());

  const closeMenu = (restoreFocus = false) => {
    const targetTabId = menu?.tabId;
    setMenu(null);
    if (restoreFocus && targetTabId) {
      tabButtonRefs.current.get(targetTabId)?.focus();
    }
  };

  useEffect(() => {
    if (menu && !tabs.some((tab) => tab.id === menu.tabId)) {
      setMenu(null);
    }
  }, [menu, tabs]);

  const handleContextMenu = (event: MouseEvent, tabId: string) => {
    event.preventDefault();
    setMenu({
      tabId,
      x: Math.max(8, Math.min(event.clientX, (window.innerWidth || 1024) - 210)),
      y: Math.max(8, Math.min(event.clientY, (window.innerHeight || 768) - 240)),
    });
  };

  const handleTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    if (tabs.length === 0) return;
    let nextTabId: string | null = null;
    if (event.key === "ArrowRight") {
      nextTabId = tabs[(index + 1) % tabs.length].id;
    } else if (event.key === "ArrowLeft") {
      nextTabId = tabs[(index - 1 + tabs.length) % tabs.length].id;
    } else if (event.key === "Home") {
      nextTabId = tabs[0].id;
    } else if (event.key === "End") {
      nextTabId = tabs[tabs.length - 1].id;
    }
    if (nextTabId) {
      event.preventDefault();
      onActivate(nextTabId);
      tabButtonRefs.current.get(nextTabId)?.focus();
    }
  };

  const computeDropSide = (event: DragEvent<HTMLDivElement>): "before" | "after" => {
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width > 0) {
      return event.clientX - rect.left < rect.width / 2 ? "before" : "after";
    }
    return event.clientX > 0 ? "after" : "before";
  };

  const handleDragStart = (event: DragEvent<HTMLDivElement>, tabId: string) => {
    dragIdRef.current = tabId;
    setDraggingId(tabId);
    setDropIndicator(null);
    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = "move";
      try {
        event.dataTransfer.setData("application/x-kitepost-tab", tabId);
      } catch {
        // jsdom fallback
      }
    }
  };

  const handleDragOver = (event: DragEvent<HTMLDivElement>, targetTabId: string) => {
    const fromId = dragIdRef.current;
    if (!fromId || fromId === targetTabId) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    const position = computeDropSide(event);
    setDropIndicator({ tabId: targetTabId, position });
  };

  const handleDrop = (event: DragEvent<HTMLDivElement>, targetTabId: string) => {
    event.preventDefault();
    const fromId = dragIdRef.current;
    const position =
      dropIndicator && dropIndicator.tabId === targetTabId
        ? dropIndicator.position
        : computeDropSide(event);
    dragIdRef.current = null;
    setDraggingId(null);
    setDropIndicator(null);
    if (!fromId || fromId === targetTabId) return;
    onReorderTab(fromId, targetTabId, position);
  };

  const handleDragEnd = () => {
    dragIdRef.current = null;
    setDraggingId(null);
    setDropIndicator(null);
  };

  const menuTab = menu ? tabs.find((tab) => tab.id === menu.tabId) ?? null : null;
  const menuTabIndex = menuTab ? tabs.findIndex((tab) => tab.id === menuTab.id) : -1;
  const hasClosableOthers = menuTab
    ? tabs.some((tab) => tab.id !== menuTab.id && !tab.pinned)
    : false;
  const hasClosableRight =
    menuTabIndex >= 0 && tabs.slice(menuTabIndex + 1).some((tab) => !tab.pinned);
  const hasAnyUnpinned = tabs.some((tab) => !tab.pinned);

  const contextMenuEntries: PopoverMenuEntry[] = menuTab
    ? [
        {
          id: "pin",
          label: menuTab.pinned ? "取消固定" : "固定标签",
          icon: menuTab.pinned ? (
            <PinOff size={13} strokeWidth={1.8} aria-hidden="true" />
          ) : (
            <Pin size={13} strokeWidth={1.8} aria-hidden="true" />
          ),
          onSelect: () => onTogglePin(menuTab.id),
        },
        ...(menuTab.kind === "request"
          ? [
              {
                id: "duplicate",
                label: "复制标签",
                icon: <Copy size={13} strokeWidth={1.8} aria-hidden="true" />,
                onSelect: () => onDuplicateTab(menuTab.id),
              } as PopoverMenuEntry,
            ]
          : []),
        { type: "divider", id: "div-1" },
        {
          id: "close-single",
          label: "关闭当前",
          shortcut: formatShortcut("Mod+W"),
          onSelect: () => onRequestClose("single", menuTab.id),
        },
        {
          id: "close-others",
          label: "关闭其他",
          disabled: !hasClosableOthers,
          onSelect: () => onRequestClose("others", menuTab.id),
        },
        {
          id: "close-right",
          label: "关闭右侧",
          disabled: !hasClosableRight,
          onSelect: () => onRequestClose("right", menuTab.id),
        },
        { type: "divider", id: "div-2" },
        {
          id: "close-all",
          label: "全部关闭",
          disabled: !hasAnyUnpinned,
          danger: true,
          onSelect: () => onRequestClose("all"),
        },
      ]
    : [];

  return (
    <div className="tab-bar" data-testid="workbench-tabbar">
      <div className="tab-strip" role="tablist" aria-label="工作台标签页">
        {tabs.map((tab, index) => {
          const active = tab.id === activeTabId;
          const title = getTabTitle(tab);
          const tooltip = getTabTooltip(tab, collections);
          const loading = tab.kind === "request" && tab.response.loading;
          const isDragging = draggingId === tab.id;
          const dropClass =
            dropIndicator && dropIndicator.tabId === tab.id
              ? ` tab-drop-${dropIndicator.position}`
              : "";

          return (
            <div
              key={tab.id}
              draggable
              className={`workbench-tab${active ? " active" : ""}${tab.dirty ? " dirty" : ""}${tab.pinned ? " pinned" : ""}${isDragging ? " dragging" : ""}${dropClass}`}
              data-testid="workbench-tab"
              data-tab-id={tab.id}
              data-pinned={tab.pinned ? "true" : "false"}
              onDragStart={(event) => handleDragStart(event, tab.id)}
              onDragOver={(event) => handleDragOver(event, tab.id)}
              onDrop={(event) => handleDrop(event, tab.id)}
              onDragEnd={handleDragEnd}
              onMouseDown={(event) => {
                if (event.button === 1) {
                  event.preventDefault();
                }
              }}
              onAuxClick={(event) => {
                if (event.button === 1) {
                  event.preventDefault();
                  onRequestClose("single", tab.id);
                }
              }}
              onContextMenu={(event) => handleContextMenu(event, tab.id)}
            >
              <button
                ref={(el) => {
                  if (el) tabButtonRefs.current.set(tab.id, el);
                  else tabButtonRefs.current.delete(tab.id);
                }}
                type="button"
                role="tab"
                aria-selected={active}
                className="workbench-tab-trigger"
                title={tooltip}
                onClick={() => onActivate(tab.id)}
                onKeyDown={(event) => handleTabKeyDown(event, index)}
              >
                {tab.pinned && (
                  <Pin
                    size={11}
                    strokeWidth={2}
                    className="tab-pin-icon"
                    data-testid="tab-pinned-icon"
                    aria-hidden="true"
                  />
                )}
                {tab.kind === "request" ? (
                  <span className={`method-tag method-${tab.draft.method.toLowerCase()}`}>
                    {tab.draft.method}
                  </span>
                ) : tab.kind === "container" ? (
                  <span className="tab-kind-icon" aria-hidden="true">
                    {tab.target === "collection" ? (
                      <Layers size={12} strokeWidth={1.85} />
                    ) : (
                      <Folder size={12} strokeWidth={1.85} />
                    )}
                  </span>
                ) : (
                  <span className="tab-kind-icon env" aria-hidden="true">
                    <Globe size={12} strokeWidth={1.85} />
                  </span>
                )}
                <span className="workbench-tab-title">{title}</span>
                {loading && (
                  <span
                    className="tab-spinner"
                    aria-label="请求发送中"
                    data-testid="tab-loading-indicator"
                  />
                )}
                {tab.dirty && (
                  <span
                    className="tab-dirty-dot"
                    title="未保存修改"
                    aria-label="未保存修改"
                    data-testid="tab-dirty-dot"
                  />
                )}
              </button>
              {tab.pinned ? (
                <button
                  type="button"
                  className="tab-close-button tab-unpin-button"
                  aria-label={`取消固定标签 ${title}`}
                  title="取消固定"
                  onClick={() => onTogglePin(tab.id)}
                >
                  <PinOff size={11} strokeWidth={2} aria-hidden="true" />
                </button>
              ) : (
                <button
                  type="button"
                  className="tab-close-button"
                  aria-label={`关闭标签 ${title}`}
                  title={`关闭 (${formatShortcut("Mod+W")})`}
                  onClick={() => onRequestClose("single", tab.id)}
                >
                  <X size={12} strokeWidth={2} aria-hidden="true" />
                </button>
              )}
            </div>
          );
        })}

        <button
          type="button"
          className="tab-add-button"
          aria-label="新建标签页"
          title={`新建临时请求 (${formatShortcut("Mod+N")})`}
          onClick={onNewRequest}
        >
          <Plus size={14} strokeWidth={2} aria-hidden="true" />
        </button>
      </div>

      {showSplitToggle && (
        <div className="tab-bar-actions">
          <button
            type="button"
            className="icon-toggle-button"
            aria-label={splitDirection === "horizontal" ? "切换为上下分栏" : "切换为左右分栏"}
            title={`切换分栏布局 (${formatShortcut("Mod+\\")})`}
            data-testid="split-direction-toggle"
            onClick={onToggleSplitDirection}
          >
            {splitDirection === "horizontal" ? (
              <Rows2 size={14} strokeWidth={1.8} aria-hidden="true" />
            ) : (
              <Columns2 size={14} strokeWidth={1.8} aria-hidden="true" />
            )}
          </button>
        </div>
      )}

      {menu && menuTab && (
        <PopoverMenuSurface
          ariaLabel="标签页操作"
          entries={contextMenuEntries}
          onClose={closeMenu}
          className="tab-context-menu"
          style={{ left: `${menu.x}px`, top: `${menu.y}px`, position: "fixed" }}
        />
      )}
    </div>
  );
}
