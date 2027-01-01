import type {
  AppPreferences,
  PersistedTabKind,
  PersistedTabRef,
  SplitDirection,
  ThemeMode,
  ThemePreset,
  UiDensity,
  UiPreferences,
  WorkspaceSession,
} from "./types";

export type ResolvedTheme = "light" | "dark";

export const SIDEBAR_MIN_WIDTH = 220;
export const SIDEBAR_MAX_WIDTH = 460;
export const SIDEBAR_DEFAULT_WIDTH = 264;

export const SPLIT_MIN_RATIO = 0.25;
export const SPLIT_MAX_RATIO = 0.75;
export const SPLIT_DEFAULT_RATIO = 0.5;

export const DEFAULT_UI_PREFS: UiPreferences = {
  theme: "system",
  theme_preset: "porcelain",
  density: "comfortable",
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
  workspace_sessions: {},
};

export const THEME_MODES: ReadonlyArray<{ id: ThemeMode; label: string; keywords: string }> = [
  { id: "system", label: "跟随系统", keywords: "system auto theme 主题 跟随系统" },
  { id: "light", label: "浅色", keywords: "light theme day porcelain 浅色 亮色 主题" },
  { id: "dark", label: "深色", keywords: "dark theme night obsidian 深色 暗色 夜间 主题" },
];

export interface ThemePresetDefinition {
  id: ThemePreset;
  label: string;
  shortLabel: string;
  description: string;
  colorScheme: ResolvedTheme;
  swatches: [string, string, string];
  keywords: string;
}

export const THEME_PRESETS: ReadonlyArray<ThemePresetDefinition> = [
  {
    id: "porcelain",
    label: "Porcelain 瓷白",
    shortLabel: "Porcelain",
    description: "明亮通透的极简浅色工坊",
    colorScheme: "light",
    swatches: ["#f8f9fb", "#ffffff", "#4f46e5"],
    keywords: "porcelain light 浅色 瓷白 主题 theme",
  },
  {
    id: "obsidian",
    label: "Obsidian 黑曜石",
    shortLabel: "Obsidian",
    description: "Linear / Yaak 风格克制深炭",
    colorScheme: "dark",
    swatches: ["#0d0f13", "#151821", "#6366f1"],
    keywords: "obsidian dark linear yaak 黑曜石 深色 主题 theme",
  },
  {
    id: "nord",
    label: "Nord 北欧极光",
    shortLabel: "Nord",
    description: "沉静低饱和冰蓝暗色",
    colorScheme: "dark",
    swatches: ["#242933", "#2e3440", "#88c0d0"],
    keywords: "nord arctic dark 北欧 极光 深色 主题 theme",
  },
  {
    id: "tokyo_night",
    label: "Tokyo Night 东京夜色",
    shortLabel: "Tokyo Night",
    description: "霓虹靛蓝高对比夜间配色",
    colorScheme: "dark",
    swatches: ["#16161e", "#1a1b26", "#7aa2f7"],
    keywords: "tokyo night tokyo_night dark 东京 夜色 深色 主题 theme",
  },
  {
    id: "catppuccin",
    label: "Catppuccin 摩卡",
    shortLabel: "Catppuccin",
    description: "柔和紫灰护眼暖暗色",
    colorScheme: "dark",
    swatches: ["#181825", "#1e1e2e", "#cba6f7"],
    keywords: "catppuccin mocha dark 摩卡 深色 主题 theme",
  },
];

export const UI_DENSITIES: ReadonlyArray<{ id: UiDensity; label: string; keywords: string }> = [
  { id: "comfortable", label: "舒适", keywords: "comfortable density spacing 舒适 宽松 密度" },
  { id: "compact", label: "紧凑", keywords: "compact density spacing 紧凑 密度" },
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

export function isThemePreset(value: unknown): value is ThemePreset {
  return (
    value === "porcelain" ||
    value === "obsidian" ||
    value === "nord" ||
    value === "tokyo_night" ||
    value === "catppuccin"
  );
}

export function normalizeThemePreset(value: unknown, fallbackMode: ThemeMode = "system"): ThemePreset {
  if (typeof value === "string") {
    const normalized = value.trim().toLowerCase().replace(/-/g, "_");
    if (isThemePreset(normalized)) {
      return normalized;
    }
  }
  return fallbackMode === "dark" ? "obsidian" : "porcelain";
}

export function isUiDensity(value: unknown): value is UiDensity {
  return value === "comfortable" || value === "compact";
}

export function isSplitDirection(value: unknown): value is SplitDirection {
  return value === "horizontal" || value === "vertical";
}

export function getPresetDefinition(preset: ThemePreset): ThemePresetDefinition {
  return THEME_PRESETS.find((item) => item.id === preset) ?? THEME_PRESETS[0];
}

export function presetColorScheme(preset: ThemePreset): ResolvedTheme {
  return getPresetDefinition(preset).colorScheme;
}

export function normalizeUiPreferences(ui?: Partial<UiPreferences> | null): UiPreferences {
  const theme: ThemeMode = isThemeMode(ui?.theme) ? ui.theme : DEFAULT_UI_PREFS.theme;
  const theme_preset = normalizeThemePreset(ui?.theme_preset, theme);
  const density: UiDensity = isUiDensity(ui?.density) ? ui.density : "comfortable";
  return {
    theme,
    theme_preset,
    density,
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

function isPersistedTabKind(value: unknown): value is PersistedTabKind {
  return (
    value === "request" ||
    value === "collection" ||
    value === "folder" ||
    value === "environment"
  );
}

export function normalizeWorkspaceSession(session?: Partial<WorkspaceSession> | null): WorkspaceSession {
  const open_tabs: PersistedTabRef[] = [];
  const seen = new Set<string>();
  if (Array.isArray(session?.open_tabs)) {
    for (const raw of session.open_tabs) {
      if (!raw || typeof raw !== "object") continue;
      if (!isPersistedTabKind(raw.kind)) continue;
      const entity_id = typeof raw.entity_id === "string" ? raw.entity_id.trim() : "";
      if (!entity_id) continue;
      const dedupeKey = `${raw.kind}:${entity_id}`;
      if (seen.has(dedupeKey)) continue;
      seen.add(dedupeKey);
      const collection_id =
        typeof raw.collection_id === "string" && raw.collection_id.trim()
          ? raw.collection_id.trim()
          : null;
      open_tabs.push({
        kind: raw.kind,
        entity_id,
        collection_id,
        pinned: Boolean(raw.pinned),
      });
    }
  }
  const active_tab_key =
    typeof session?.active_tab_key === "string" && session.active_tab_key.trim()
      ? session.active_tab_key.trim()
      : null;
  return { open_tabs, active_tab_key };
}

export function normalizeAppPreferences(prefs?: Partial<AppPreferences> | null): AppPreferences {
  const workspace_sessions: Record<string, WorkspaceSession> = {};
  if (prefs?.workspace_sessions && typeof prefs.workspace_sessions === "object") {
    for (const [dir, rawSession] of Object.entries(prefs.workspace_sessions)) {
      if (typeof dir === "string" && dir.trim()) {
        workspace_sessions[dir] = normalizeWorkspaceSession(rawSession);
      }
    }
  }
  return {
    active_workspace_dir:
      typeof prefs?.active_workspace_dir === "string" ? prefs.active_workspace_dir : null,
    recent_workspaces: Array.isArray(prefs?.recent_workspaces)
      ? prefs.recent_workspaces.filter((item): item is string => typeof item === "string")
      : [],
    ui: normalizeUiPreferences(prefs?.ui),
    workspace_sessions,
  };
}

const DARK_MEDIA_QUERY = "(prefers-color-scheme: dark)";
export const THEME_CACHE_KEY = "kitepost:theme-mode";
export const THEME_PRESET_CACHE_KEY = "kitepost:theme-preset";
export const DENSITY_CACHE_KEY = "kitepost:density";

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

export function readCachedThemePreset(): ThemePreset | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(THEME_PRESET_CACHE_KEY);
    if (!raw) return null;
    const normalized = raw.trim().toLowerCase().replace(/-/g, "_");
    return isThemePreset(normalized) ? normalized : null;
  } catch {
    return null;
  }
}

export function writeCachedThemePreset(preset: ThemePreset): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(THEME_PRESET_CACHE_KEY, preset);
  } catch {
    // Ignore storage quota or restricted storage errors.
  }
}

export function readCachedDensity(): UiDensity | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(DENSITY_CACHE_KEY);
    return isUiDensity(raw) ? raw : null;
  } catch {
    return null;
  }
}

export function writeCachedDensity(density: UiDensity): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(DENSITY_CACHE_KEY, density);
  } catch {
    // Ignore storage quota or restricted storage errors.
  }
}

export function getInitialThemeMode(): ThemeMode {
  return readCachedThemeMode() ?? DEFAULT_UI_PREFS.theme;
}

export function getInitialThemePreset(): ThemePreset {
  return readCachedThemePreset() ?? DEFAULT_UI_PREFS.theme_preset ?? "porcelain";
}

export function getInitialDensity(): UiDensity {
  return readCachedDensity() ?? DEFAULT_UI_PREFS.density ?? "comfortable";
}

export function getSystemTheme(): ResolvedTheme {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return "light";
  }
  return window.matchMedia(DARK_MEDIA_QUERY).matches ? "dark" : "light";
}

export function resolveTheme(mode: ThemeMode, preset?: ThemePreset): ResolvedTheme {
  if (mode === "system") {
    return getSystemTheme();
  }
  if (mode === "light") {
    return "light";
  }
  if (mode === "dark") {
    return "dark";
  }
  return preset ? presetColorScheme(preset) : "light";
}

export function resolveEffectivePreset(mode: ThemeMode, preset?: ThemePreset): ThemePreset {
  const resolved = resolveTheme(mode, preset);
  if (resolved === "light") {
    return "porcelain";
  }
  if (preset && presetColorScheme(preset) === "dark") {
    return preset;
  }
  return "obsidian";
}

export function applyTheme(mode: ThemeMode, preset?: ThemePreset): ResolvedTheme {
  const resolved = resolveTheme(mode, preset);
  const effectivePreset = resolveEffectivePreset(mode, preset);
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.dataset.theme = resolved;
    document.documentElement.dataset.themeMode = mode;
    document.documentElement.dataset.themePreset = effectivePreset;
    document.documentElement.style.colorScheme = resolved;
  }
  return resolved;
}

export function applyDensity(density: UiDensity): UiDensity {
  const safe: UiDensity = isUiDensity(density) ? density : "comfortable";
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.dataset.density = safe;
  }
  return safe;
}

// Synchronously apply any cached theme, preset, and density before the first
// React render to avoid a light-to-dark or spacing flash while preferences.json loads.
if (typeof document !== "undefined") {
  const cachedTheme = readCachedThemeMode();
  const cachedPreset = readCachedThemePreset();
  const cachedDensity = readCachedDensity();
  if (cachedTheme || cachedPreset) {
    applyTheme(cachedTheme ?? DEFAULT_UI_PREFS.theme, cachedPreset ?? undefined);
  }
  if (cachedDensity) {
    applyDensity(cachedDensity);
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

export function nextDensity(density: UiDensity): UiDensity {
  return density === "compact" ? "comfortable" : "compact";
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

export function themePresetLabel(preset: ThemePreset): string {
  return getPresetDefinition(preset).shortLabel;
}

export function densityLabel(density: UiDensity): string {
  return density === "compact" ? "紧凑" : "舒适";
}
