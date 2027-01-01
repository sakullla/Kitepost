import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";

import { formatShortcut, isImeComposing } from "../hooks/useShortcuts";
import {
  THEME_MODES,
  THEME_PRESETS,
  UI_DENSITIES,
  densityLabel,
  resolveEffectivePreset,
  themeModeLabel,
} from "../theme";
import type {
  Collection,
  Environment,
  Folder,
  HttpMethod,
  Item,
  Request,
  SplitDirection,
  ThemeMode,
  ThemePreset,
  UiDensity,
} from "../types";
import { Modal } from "./Modal";
import { Search } from "./ui/Icons";

export interface CommandPaletteItem {
  id: string;
  category: "request" | "container" | "environment" | "action";
  title: string;
  subtitle?: string;
  badge?: string;
  method?: HttpMethod;
  shortcut?: string;
  keywords: string;
  execute: () => void;
}

interface CommandPaletteProps {
  collections: Collection[];
  environments: Environment[];
  activeEnvironmentId: string | null;
  themeMode: ThemeMode;
  themePreset: ThemePreset;
  density: UiDensity;
  splitDirection: SplitDirection;
  sidebarCollapsed: boolean;
  runVisible: boolean;
  onClose: () => void;
  onOpenRequest: (collection: Collection, request: Request) => void;
  onOpenCollection: (collection: Collection) => void;
  onOpenFolder: (collection: Collection, folder: Folder) => void;
  onOpenEnvironment: (environment: Environment) => void;
  onSelectEnvironment: (environmentId: string | null) => void;
  onNewRequest: () => void;
  onSetTheme: (mode: ThemeMode) => void;
  onSetThemePreset: (preset: ThemePreset) => void;
  onSetDensity: (density: UiDensity) => void;
  onToggleSplitDirection: () => void;
  onToggleSidebar: () => void;
  onToggleRunDrawer: () => void;
  onOpenSettings: () => void;
  onOpenImportExport: () => void;
  onOpenCurlImport: () => void;
  onOpenCookieManager: () => void;
}

function subsequenceScore(needle: string, haystack: string): number {
  let hi = 0;
  let score = 0;
  let streak = 0;
  for (let ni = 0; ni < needle.length; ni += 1) {
    const ch = needle[ni];
    const found = haystack.indexOf(ch, hi);
    if (found < 0) return -1;
    if (found === hi) {
      streak += 1;
      score += 4 + streak;
    } else {
      streak = 0;
      score += found === 0 ? 5 : 1;
    }
    hi = found + 1;
  }
  return score;
}

export function matchCommandItem(query: string, item: CommandPaletteItem): number {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return 1;

  const title = item.title.toLowerCase();
  const subtitle = (item.subtitle ?? "").toLowerCase();
  const keywords = item.keywords.toLowerCase();
  const combined = `${title} ${subtitle} ${keywords}`;

  const tokens = trimmed.split(/\s+/).filter(Boolean);
  let total = 0;

  for (const token of tokens) {
    if (title.startsWith(token)) {
      total += 120;
    } else if (title.includes(token)) {
      total += 90;
    } else if (subtitle.includes(token)) {
      total += 60;
    } else if (keywords.includes(token)) {
      total += 45;
    } else {
      const subTitleScore = subsequenceScore(token, title);
      if (subTitleScore >= 0) {
        total += 30 + subTitleScore;
      } else {
        const subCombined = subsequenceScore(token, combined);
        if (subCombined >= 0) {
          total += 10 + subCombined;
        } else {
          return -1;
        }
      }
    }
  }
  return total;
}

function categoryLabel(category: CommandPaletteItem["category"]): string {
  switch (category) {
    case "request":
      return "请求";
    case "container":
      return "集合与文件夹";
    case "environment":
      return "环境";
    case "action":
      return "常用操作";
  }
}

export function CommandPalette(props: CommandPaletteProps) {
  const {
    collections,
    environments,
    activeEnvironmentId,
    themeMode,
    themePreset,
    density,
    splitDirection,
    sidebarCollapsed,
    runVisible,
    onClose,
    onOpenRequest,
    onOpenCollection,
    onOpenFolder,
    onOpenEnvironment,
    onSelectEnvironment,
    onNewRequest,
    onSetTheme,
    onSetThemePreset,
    onSetDensity,
    onToggleSplitDirection,
    onToggleSidebar,
    onToggleRunDrawer,
    onOpenSettings,
    onOpenImportExport,
    onOpenCurlImport,
    onOpenCookieManager,
  } = props;

  const [query, setQuery] = useState("");
  const [selectedIndex, setSelectedIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const itemRefs = useRef<Map<string, HTMLLIElement>>(new Map());
  const effectivePreset = resolveEffectivePreset(themeMode, themePreset);

  const items = useMemo<CommandPaletteItem[]>(() => {
    const out: CommandPaletteItem[] = [];

    for (const collection of collections) {
      out.push({
        id: `col:${collection.id}`,
        category: "container",
        title: collection.name,
        subtitle: "集合设置",
        badge: "集合",
        keywords: `collection 集合 ${collection.name}`,
        execute: () => onOpenCollection(collection),
      });

      const walk = (nodes: Item[], segments: string[]) => {
        for (const node of nodes) {
          if (node.type === "folder") {
            const path = [...segments, node.name].join(" / ");
            out.push({
              id: `folder:${node.id}`,
              category: "container",
              title: node.name,
              subtitle: path,
              badge: "文件夹",
              keywords: `folder 文件夹 目录 ${path}`,
              execute: () => onOpenFolder(collection, node),
            });
            walk(node.items, [...segments, node.name]);
          } else {
            const path = [...segments, node.name].join(" / ");
            out.push({
              id: `req:${node.id}`,
              category: "request",
              title: node.name,
              subtitle: `${path}${node.url ? ` · ${node.url}` : ""}`,
              method: node.method,
              keywords: `request 请求 ${node.method} ${path} ${node.url}`,
              execute: () => onOpenRequest(collection, node),
            });
          }
        }
      };

      walk(collection.items, [collection.name]);
    }

    for (const env of environments) {
      const isActive = env.id === activeEnvironmentId;
      out.push({
        id: `env-switch:${env.id}`,
        category: "environment",
        title: `切换环境：${env.name}`,
        subtitle: isActive ? "当前已激活" : "设为当前活动环境",
        badge: isActive ? "当前" : "切换",
        keywords: `env environment switch 切换 环境 ${env.name}`,
        execute: () => onSelectEnvironment(env.id),
      });
      out.push({
        id: `env-edit:${env.id}`,
        category: "environment",
        title: `编辑环境：${env.name}`,
        subtitle: "在标签页中编辑环境变量",
        badge: "编辑",
        keywords: `env environment edit 编辑 环境变量 ${env.name}`,
        execute: () => onOpenEnvironment(env),
      });
    }

    if (activeEnvironmentId !== null) {
      out.push({
        id: "env-switch:none",
        category: "environment",
        title: "切换环境：无环境",
        subtitle: "取消当前活动环境",
        badge: "切换",
        keywords: "env environment none clear 取消 无环境",
        execute: () => onSelectEnvironment(null),
      });
    }

    out.push(
      {
        id: "action:new-request",
        category: "action",
        title: "新建临时请求",
        subtitle: "打开新的空白请求标签页",
        shortcut: formatShortcut("Mod+N"),
        keywords: "new request temp draft 新建 请求 草稿",
        execute: onNewRequest,
      },
      {
        id: "action:toggle-split",
        category: "action",
        title: splitDirection === "horizontal" ? "切换为上下分栏布局" : "切换为左右分栏布局",
        subtitle: `当前：${splitDirection === "horizontal" ? "左右分栏" : "上下分栏"}`,
        shortcut: formatShortcut("Mod+\\"),
        keywords: "split layout horizontal vertical 分栏 布局 左右 上下",
        execute: onToggleSplitDirection,
      },
      {
        id: "action:toggle-sidebar",
        category: "action",
        title: sidebarCollapsed ? "展开侧栏" : "折叠侧栏",
        subtitle: "显示或隐藏左侧导航栏",
        shortcut: formatShortcut("Mod+B"),
        keywords: "sidebar collapse expand toggle 侧栏 折叠 展开",
        execute: onToggleSidebar,
      },
      {
        id: "action:toggle-run",
        category: "action",
        title: runVisible ? "收起批量运行面板" : "打开批量运行面板",
        subtitle: "切换右侧批量运行抽屉",
        keywords: "run batch runner collection drawer 批量运行 运行 抽屉",
        execute: onToggleRunDrawer,
      },
      {
        id: "action:settings",
        category: "action",
        title: "打开工作区设置",
        subtitle: "主题、分栏布局、快捷键与本地工作区信息",
        shortcut: formatShortcut("Mod+,"),
        keywords: "settings preferences config workspace 设置 偏好 配置",
        execute: onOpenSettings,
      },
      {
        id: "action:import-export",
        category: "action",
        title: "打开导入 / 导出",
        subtitle: "导入 Postman / OpenAPI / Insomnia / HAR 或导出文档",
        keywords: "import export postman openapi insomnia har markdown json 导入 导出",
        execute: onOpenImportExport,
      },
      {
        id: "action:import-curl",
        category: "action",
        title: "导入 cURL 命令",
        subtitle: "解析 cURL 命令并打开草稿标签页",
        keywords: "curl import paste 导入 命令",
        execute: onOpenCurlImport,
      },
      {
        id: "action:cookies",
        category: "action",
        title: "打开 Cookie 管理器",
        subtitle: "查看与管理当前工作区 Cookie",
        keywords: "cookie jar manager cookies 管理器",
        execute: onOpenCookieManager,
      },
    );

    for (const mode of THEME_MODES) {
      out.push({
        id: `action:theme-${mode.id}`,
        category: "action",
        title: `切换主题：${mode.label}`,
        subtitle:
          themeMode === mode.id
            ? `当前主题：${themeModeLabel(themeMode)}`
            : "立即切换并持久化外观主题",
        badge: themeMode === mode.id ? "当前" : undefined,
        keywords: mode.keywords,
        execute: () => onSetTheme(mode.id),
      });
    }

    for (const preset of THEME_PRESETS) {
      out.push({
        id: `action:preset-${preset.id}`,
        category: "action",
        title: `配色方案：${preset.label}`,
        subtitle: preset.description,
        badge: effectivePreset === preset.id ? "当前" : "配色",
        keywords: preset.keywords,
        execute: () => onSetThemePreset(preset.id),
      });
    }

    for (const d of UI_DENSITIES) {
      out.push({
        id: `action:density-${d.id}`,
        category: "action",
        title: `界面密度：${d.label}`,
        subtitle:
          density === d.id
            ? `当前密度：${densityLabel(density)}`
            : "调整控件间距与列表紧凑度",
        badge: density === d.id ? "当前" : "密度",
        keywords: d.keywords,
        execute: () => onSetDensity(d.id),
      });
    }

    return out;
  }, [
    activeEnvironmentId,
    collections,
    density,
    effectivePreset,
    environments,
    onNewRequest,
    onOpenCollection,
    onOpenCookieManager,
    onOpenCurlImport,
    onOpenEnvironment,
    onOpenFolder,
    onOpenImportExport,
    onOpenRequest,
    onOpenSettings,
    onSelectEnvironment,
    onSetDensity,
    onSetTheme,
    onSetThemePreset,
    onToggleRunDrawer,
    onToggleSidebar,
    onToggleSplitDirection,
    runVisible,
    sidebarCollapsed,
    splitDirection,
    themeMode,
  ]);

  const filtered = useMemo(() => {
    if (!query.trim()) {
      return items;
    }
    return items
      .map((item, idx) => ({ item, idx, score: matchCommandItem(query, item) }))
      .filter((entry) => entry.score >= 0)
      .sort((a, b) => b.score - a.score || a.idx - b.idx)
      .map((entry) => entry.item);
  }, [items, query]);

  useEffect(() => {
    setSelectedIndex(0);
  }, [query]);

  useEffect(() => {
    if (selectedIndex >= filtered.length && filtered.length > 0) {
      setSelectedIndex(0);
    }
  }, [filtered.length, selectedIndex]);

  useEffect(() => {
    const activeItem = filtered[selectedIndex];
    if (!activeItem) return;
    itemRefs.current.get(activeItem.id)?.scrollIntoView?.({ block: "nearest" });
  }, [filtered, selectedIndex]);

  const runItem = (item: CommandPaletteItem) => {
    onClose();
    item.execute();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposing(event.nativeEvent)) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (filtered.length > 0) {
        setSelectedIndex((current) => (current + 1) % filtered.length);
      }
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (filtered.length > 0) {
        setSelectedIndex((current) => (current - 1 + filtered.length) % filtered.length);
      }
    } else if (event.key === "Enter") {
      event.preventDefault();
      const target = filtered[selectedIndex];
      if (target) {
        runItem(target);
      }
    }
  };

  return (
    <Modal label="全局命令面板" className="command-palette-modal" onClose={onClose}>
      <div className="command-palette" data-testid="command-palette">
        <div className="command-palette-input-row">
          <Search size={15} strokeWidth={1.85} className="command-palette-search-icon" aria-hidden="true" />
          <input
            ref={inputRef}
            autoFocus
            type="search"
            className="command-palette-input"
            aria-label="搜索请求、环境或命令"
            placeholder="搜索请求、文件夹、环境或命令…"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={handleKeyDown}
          />
          <kbd className="shortcut-kbd">Esc</kbd>
        </div>

        <ul className="command-palette-list" role="listbox" aria-label="命令结果">
          {filtered.length === 0 && (
            <li className="command-palette-empty">未找到匹配的请求、环境或命令</li>
          )}
          {filtered.map((item, index) => {
            const active = index === selectedIndex;
            return (
              <li
                key={item.id}
                ref={(node) => {
                  if (node) itemRefs.current.set(item.id, node);
                  else itemRefs.current.delete(item.id);
                }}
                role="option"
                aria-selected={active}
                className={`command-palette-item${active ? " active" : ""}`}
                onMouseEnter={() => setSelectedIndex(index)}
              >
                <button
                  type="button"
                  className="command-palette-item-button"
                  onClick={() => runItem(item)}
                >
                  <span className="command-palette-item-main">
                    {item.method ? (
                      <span className={`method-tag method-${item.method.toLowerCase()}`}>
                        {item.method}
                      </span>
                    ) : (
                      <span className="command-palette-category">
                        {item.badge ?? categoryLabel(item.category)}
                      </span>
                    )}
                    <span className="command-palette-item-text">
                      <span className="command-palette-item-title">{item.title}</span>
                      {item.subtitle && (
                        <span className="command-palette-item-subtitle">{item.subtitle}</span>
                      )}
                    </span>
                  </span>
                  {item.shortcut && <kbd className="shortcut-kbd">{item.shortcut}</kbd>}
                </button>
              </li>
            );
          })}
        </ul>
      </div>
    </Modal>
  );
}
