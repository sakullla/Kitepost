import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";

import { formatShortcut, isImeComposing } from "../hooks/useShortcuts";
import { getTabTitle, type CloseTabScope, type WorkbenchTab } from "../state/workbench";
import type { SplitDirection } from "../types";

interface TabBarProps {
  tabs: WorkbenchTab[];
  activeTabId: string | null;
  splitDirection: SplitDirection;
  showSplitToggle: boolean;
  onActivate: (tabId: string) => void;
  onNewRequest: () => void;
  onRequestClose: (scope: CloseTabScope, tabId?: string) => void;
  onToggleSplitDirection: () => void;
}

interface ContextMenuState {
  tabId: string;
  x: number;
  y: number;
}

export function TabBar({
  tabs,
  activeTabId,
  splitDirection,
  showSplitToggle,
  onActivate,
  onNewRequest,
  onRequestClose,
  onToggleSplitDirection,
}: TabBarProps) {
  const [menu, setMenu] = useState<ContextMenuState | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const tabButtonRefs = useRef<Map<string, HTMLButtonElement>>(new Map());

  const closeMenu = (restoreFocus = false) => {
    const targetTabId = menu?.tabId;
    setMenu(null);
    if (restoreFocus && targetTabId) {
      tabButtonRefs.current.get(targetTabId)?.focus();
    }
  };

  useEffect(() => {
    if (!menu) return;
    const handlePointerDown = (event: globalThis.MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(event.target as Node)) {
        setMenu(null);
      }
    };
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (isImeComposing(event)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        const targetTabId = menu.tabId;
        setMenu(null);
        tabButtonRefs.current.get(targetTabId)?.focus();
      }
    };
    window.addEventListener("mousedown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("mousedown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [menu]);

  useEffect(() => {
    if (menu && !tabs.some((tab) => tab.id === menu.tabId)) {
      setMenu(null);
    }
  }, [menu, tabs]);

  useEffect(() => {
    if (!menu || !menuRef.current) return;
    const first = menuRef.current.querySelector<HTMLButtonElement>("button:not([disabled])");
    first?.focus();
  }, [menu]);

  const handleContextMenu = (event: MouseEvent, tabId: string) => {
    event.preventDefault();
    setMenu({
      tabId,
      x: Math.max(8, Math.min(event.clientX, (window.innerWidth || 1024) - 180)),
      y: Math.max(8, Math.min(event.clientY, (window.innerHeight || 768) - 180)),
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

  const handleMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposing(event.nativeEvent)) return;
    if (event.key === "Tab") {
      closeMenu(true);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
      return;
    }
    const items = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>("button:not([disabled])") ?? [],
    );
    if (items.length === 0) return;
    const currentIndex = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown") {
      event.preventDefault();
      items[(currentIndex + 1 + items.length) % items.length]?.focus();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      items[(currentIndex - 1 + items.length) % items.length]?.focus();
    } else if (event.key === "Home") {
      event.preventDefault();
      items[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      items[items.length - 1]?.focus();
    }
  };

  const menuTabIndex = menu ? tabs.findIndex((tab) => tab.id === menu.tabId) : -1;
  const hasOthers = tabs.length > 1;
  const hasRight = menuTabIndex >= 0 && menuTabIndex < tabs.length - 1;

  return (
    <div className="tab-bar" data-testid="workbench-tabbar">
      <div className="tab-strip" role="tablist" aria-label="工作台标签页">
        {tabs.map((tab, index) => {
          const active = tab.id === activeTabId;
          const title = getTabTitle(tab);
          const loading = tab.kind === "request" && tab.response.loading;

          return (
            <div
              key={tab.id}
              className={`workbench-tab${active ? " active" : ""}${tab.dirty ? " dirty" : ""}`}
              data-testid="workbench-tab"
              data-tab-id={tab.id}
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
                title={title}
                onClick={() => onActivate(tab.id)}
                onKeyDown={(event) => handleTabKeyDown(event, index)}
              >
                {tab.kind === "request" ? (
                  <span className={`method-tag method-${tab.draft.method.toLowerCase()}`}>
                    {tab.draft.method}
                  </span>
                ) : tab.kind === "container" ? (
                  <span className="tab-kind-badge">
                    {tab.target === "collection" ? "集合" : "目录"}
                  </span>
                ) : (
                  <span className="tab-kind-badge env">环境</span>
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
              <button
                type="button"
                className="tab-close-button"
                aria-label={`关闭标签 ${title}`}
                title={`关闭 (${formatShortcut("Mod+W")})`}
                onClick={() => onRequestClose("single", tab.id)}
              >
                ×
              </button>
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
          ＋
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
            {splitDirection === "horizontal" ? "上下分栏" : "左右分栏"}
          </button>
        </div>
      )}

      {menu && (
        <div
          ref={menuRef}
          className="tab-context-menu"
          role="menu"
          aria-label="标签页操作"
          style={{ left: `${menu.x}px`, top: `${menu.y}px` }}
          onKeyDown={handleMenuKeyDown}
        >
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              const id = menu.tabId;
              setMenu(null);
              onRequestClose("single", id);
            }}
          >
            关闭当前
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!hasOthers}
            onClick={() => {
              const id = menu.tabId;
              setMenu(null);
              onRequestClose("others", id);
            }}
          >
            关闭其他
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!hasRight}
            onClick={() => {
              const id = menu.tabId;
              setMenu(null);
              onRequestClose("right", id);
            }}
          >
            关闭右侧
          </button>
          <div className="menu-divider" role="separator" />
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              setMenu(null);
              onRequestClose("all");
            }}
          >
            全部关闭
          </button>
        </div>
      )}
    </div>
  );
}
