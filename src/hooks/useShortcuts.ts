import { useEffect, useRef } from "react";

export function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const platform =
    (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform ??
    navigator.platform ??
    navigator.userAgent ??
    "";
  return /mac|iphone|ipad|ipod/i.test(platform);
}

export function formatShortcut(spec: string, mac = isMacPlatform()): string {
  return spec
    .split("+")
    .map((part) => {
      switch (part) {
        case "Mod":
          return mac ? "⌘" : "Ctrl";
        case "Ctrl":
          return mac ? "⌃" : "Ctrl";
        case "Alt":
          return mac ? "⌥" : "Alt";
        case "Shift":
          return mac ? "⇧" : "Shift";
        case "Enter":
          return "Enter";
        default:
          return part;
      }
    })
    .join(mac ? "" : "+");
}

export interface ShortcutDefinition {
  id: string;
  label: string;
  spec: string;
}

export const SHORTCUT_DEFINITIONS: ReadonlyArray<ShortcutDefinition> = [
  { id: "command_palette", label: "打开命令面板", spec: "Mod+K" },
  { id: "new_request", label: "新建临时请求", spec: "Mod+N" },
  { id: "close_tab", label: "关闭当前标签页", spec: "Mod+W" },
  { id: "next_tab", label: "下一个标签页", spec: "Ctrl+Tab" },
  { id: "prev_tab", label: "上一个标签页", spec: "Ctrl+Shift+Tab" },
  { id: "focus_url", label: "聚焦 URL 输入框", spec: "Mod+L" },
  { id: "send_or_cancel", label: "发送 / 取消请求", spec: "Mod+Enter" },
  { id: "save", label: "保存当前项", spec: "Mod+S" },
  { id: "toggle_sidebar", label: "展开 / 折叠侧栏", spec: "Mod+B" },
  { id: "toggle_split", label: "切换分栏布局方向", spec: "Mod+\\" },
  { id: "open_settings", label: "打开工作区设置", spec: "Mod+," },
  { id: "find_response", label: "查找响应正文", spec: "Mod+F" },
];

export interface GlobalShortcutHandlers {
  enabled: boolean;
  modalOpen: boolean;
  commandPaletteOpen: boolean;
  onToggleCommandPalette: () => void;
  onNewRequest: () => void;
  onCloseActiveTab: () => void;
  onNextTab: () => void;
  onPrevTab: () => void;
  onFocusUrl: () => void;
  onSendOrCancel: () => void;
  onSaveCurrent: () => void;
  onToggleSidebar: () => void;
  onToggleSplitDirection: () => void;
  onOpenSettings: () => void;
}

export function isImeComposing(event: KeyboardEvent): boolean {
  return event.isComposing || event.keyCode === 229 || event.key === "Process";
}

function hasOpenModal(): boolean {
  if (typeof document === "undefined") return false;
  return Boolean(document.querySelector('dialog[open], [aria-modal="true"]'));
}

export function useShortcuts(handlers: GlobalShortcutHandlers): void {
  const handlersRef = useRef(handlers);
  handlersRef.current = handlers;

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const current = handlersRef.current;
      if (!current.enabled) return;
      if (event.defaultPrevented || isImeComposing(event)) return;

      const mod = event.ctrlKey || event.metaKey;
      const key = event.key.toLowerCase();

      // Mod+K toggles the command palette even when the palette itself is open,
      // but yields to other modal dialogs.
      if (mod && !event.altKey && !event.shiftKey && key === "k") {
        if (current.modalOpen && !current.commandPaletteOpen) return;
        if (!current.commandPaletteOpen && hasOpenModal()) return;
        event.preventDefault();
        if (!event.repeat) current.onToggleCommandPalette();
        return;
      }

      if (current.modalOpen || current.commandPaletteOpen || hasOpenModal()) return;

      // Tab switching: Ctrl+Tab / Ctrl+Shift+Tab (and Mod+Alt+ArrowLeft/Right)
      if (event.ctrlKey && !event.metaKey && !event.altKey && event.key === "Tab") {
        event.preventDefault();
        if (event.shiftKey) {
          current.onPrevTab();
        } else {
          current.onNextTab();
        }
        return;
      }

      if (mod && event.altKey && !event.shiftKey) {
        if (event.key === "ArrowRight") {
          event.preventDefault();
          current.onNextTab();
          return;
        }
        if (event.key === "ArrowLeft") {
          event.preventDefault();
          current.onPrevTab();
          return;
        }
      }

      if (!mod || event.altKey || event.shiftKey) return;

      if (key === "n") {
        event.preventDefault();
        if (!event.repeat) current.onNewRequest();
        return;
      }

      if (key === "w") {
        event.preventDefault();
        if (!event.repeat) current.onCloseActiveTab();
        return;
      }

      if (key === "l") {
        event.preventDefault();
        if (!event.repeat) current.onFocusUrl();
        return;
      }

      if (key === "b") {
        event.preventDefault();
        if (!event.repeat) current.onToggleSidebar();
        return;
      }

      if (event.key === "\\" || event.code === "Backslash") {
        event.preventDefault();
        if (!event.repeat) current.onToggleSplitDirection();
        return;
      }

      if (event.key === "," || event.code === "Comma") {
        event.preventDefault();
        if (!event.repeat) current.onOpenSettings();
        return;
      }

      const targetInSidebarOrRun =
        event.target instanceof Element && Boolean(event.target.closest(".sidebar, .run-panel"));

      if (event.key === "Enter") {
        if (targetInSidebarOrRun) return;
        event.preventDefault();
        if (!event.repeat) current.onSendOrCancel();
        return;
      }

      if (key === "s") {
        if (targetInSidebarOrRun) return;
        event.preventDefault();
        if (!event.repeat) current.onSaveCurrent();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}
