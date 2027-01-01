import type { AppPreferences, SplitDirection, ThemeMode, UiPreferences } from "./types";

export type ResolvedTheme = "light" | "dark";

export const SIDEBAR_MIN_WIDTH = 220;
export const SIDEBAR_MAX_WIDTH = 460;
export const SIDEBAR_DEFAULT_WIDTH = 280;

export const SPLIT_MIN_RATIO = 0.25;
export const SPLIT_MAX_RATIO = 0.75;
export const SPLIT_DEFAULT_RATIO = 0.5;

export const DEFAULT_UI_PREFS: UiPreferences = {
  theme: "system",
  split_direction: "horizontal",
  sidebar_width: SIDEBAR_DEFAULT_WIDTH,
  split_ratio: SPLIT_DEFAULT_RATIO,
  sidebar_collapsed: false,
  response_wrap: true,
  editor_font_size: 13,
};

export const DEFAULT_APP_PREFS: AppPreferences = {
  active_workspace_dir: null,
  recent_workspaces: [],
  ui: { ...DEFAULT_UI_PREFS },
};

export const THEME_MODES: ReadonlyArray<{ id: ThemeMode; label: string; keywords: string }> = [
  { id: "system", label: "跟随系统", keywords: "system auto theme 主题 跟随系统" },
  { id: "light", label: "浅色", keywords: "light theme day 浅色 亮色 主题" },
  { id: "dark", label: "深色", keywords: "dark theme night 深色 暗色 夜间 主题" },
];

export function clampSidebarWidth(width: number): number {
  if (!Number.isFinite(width)) return SIDEBAR_DEFAULT_WIDTH;
  return Math.round(Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, width)));
}

export function clampSplitRatio(ratio: number): number {
  if (!Number.isFinite(ratio)) return SPLIT_DEFAULT_RATIO;
  const clamped = Math.min(SPLIT_MAX_RATIO, Math.max(SPLIT_MIN_RATIO, ratio));
  return Math.round(clamped * 1000) / 1000;
}

export function isThemeMode(value: unknown): value is ThemeMode {
  return value === "system" || value === "light" || value === "dark";
}

export function isSplitDirection(value: unknown): value is SplitDirection {
  return value === "horizontal" || value === "vertical";
}

export function normalizeUiPreferences(ui?: Partial<UiPreferences> | null): UiPreferences {
  return {
    theme: isThemeMode(ui?.theme) ? ui.theme : DEFAULT_UI_PREFS.theme,
    split_direction: isSplitDirection(ui?.split_direction)
      ? ui.split_direction
      : DEFAULT_UI_PREFS.split_direction,
    sidebar_width: clampSidebarWidth(ui?.sidebar_width ?? DEFAULT_UI_PREFS.sidebar_width),
    split_ratio: clampSplitRatio(ui?.split_ratio ?? DEFAULT_UI_PREFS.split_ratio),
    sidebar_collapsed:
      typeof ui?.sidebar_collapsed === "boolean"
        ? ui.sidebar_collapsed
        : DEFAULT_UI_PREFS.sidebar_collapsed,
    response_wrap:
      typeof ui?.response_wrap === "boolean"
        ? ui.response_wrap
        : DEFAULT_UI_PREFS.response_wrap,
    editor_font_size:
      typeof ui?.editor_font_size === "number" &&
      Number.isFinite(ui.editor_font_size) &&
      ui.editor_font_size >= 11 &&
      ui.editor_font_size <= 22
        ? Math.round(ui.editor_font_size)
        : DEFAULT_UI_PREFS.editor_font_size,
  };
}

export function normalizeAppPreferences(prefs?: Partial<AppPreferences> | null): AppPreferences {
  return {
    active_workspace_dir:
      typeof prefs?.active_workspace_dir === "string" ? prefs.active_workspace_dir : null,
    recent_workspaces: Array.isArray(prefs?.recent_workspaces)
      ? prefs.recent_workspaces.filter((item): item is string => typeof item === "string")
      : [],
    ui: normalizeUiPreferences(prefs?.ui),
  };
}

const DARK_MEDIA_QUERY = "(prefers-color-scheme: dark)";
export const THEME_CACHE_KEY = "kitepost:theme-mode";

export function readCachedThemeMode(): ThemeMode | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(THEME_CACHE_KEY);
    return isThemeMode(raw) ? raw : null;
  } catch {
    return null;
  }
}

export function writeCachedThemeMode(mode: ThemeMode): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(THEME_CACHE_KEY, mode);
  } catch {
    // Ignore storage quota or restricted storage errors.
  }
}

export function getInitialThemeMode(): ThemeMode {
  return readCachedThemeMode() ?? DEFAULT_UI_PREFS.theme;
}

export function getSystemTheme(): ResolvedTheme {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return "light";
  }
  return window.matchMedia(DARK_MEDIA_QUERY).matches ? "dark" : "light";
}

export function resolveTheme(mode: ThemeMode): ResolvedTheme {
  return mode === "system" ? getSystemTheme() : mode;
}

export function applyTheme(mode: ThemeMode): ResolvedTheme {
  const resolved = resolveTheme(mode);
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.dataset.theme = resolved;
    document.documentElement.dataset.themeMode = mode;
    document.documentElement.style.colorScheme = resolved;
  }
  return resolved;
}

// Synchronously apply any cached theme before the first React render to avoid
// a light-to-dark flash while preferences.json loads asynchronously.
if (typeof document !== "undefined") {
  const cachedTheme = readCachedThemeMode();
  if (cachedTheme) {
    applyTheme(cachedTheme);
  }
}

export function subscribeSystemTheme(listener: (theme: ResolvedTheme) => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return () => {};
  }
  const media = window.matchMedia(DARK_MEDIA_QUERY);
  const handleChange = (event?: MediaQueryListEvent) => {
    const matches = event ? event.matches : media.matches;
    listener(matches ? "dark" : "light");
  };
  if (typeof media.addEventListener === "function") {
    media.addEventListener("change", handleChange);
    return () => media.removeEventListener("change", handleChange);
  }
  if (typeof media.addListener === "function") {
    media.addListener(handleChange);
    return () => media.removeListener(handleChange);
  }
  return () => {};
}

export function nextThemeMode(mode: ThemeMode): ThemeMode {
  switch (mode) {
    case "system":
      return "light";
    case "light":
      return "dark";
    case "dark":
      return "system";
  }
}

export function themeModeLabel(mode: ThemeMode): string {
  switch (mode) {
    case "system":
      return "跟随系统";
    case "light":
      return "浅色";
    case "dark":
      return "深色";
  }
}
