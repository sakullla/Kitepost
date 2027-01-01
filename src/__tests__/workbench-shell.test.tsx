import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import App from "../App";
import { SidebarResizer, SplitPane } from "../components/SplitPane";
import { formatShortcut } from "../hooks/useShortcuts";
import {
  THEME_CACHE_KEY,
  clampSidebarWidth,
  clampSplitRatio,
  nextThemeMode,
  normalizeAppPreferences,
} from "../theme";
import {
  makeCollection,
  makeEnvironment,
  makeFolder,
  makeHistoryEntry,
  makeRequest,
  makeRequestItem,
  makeResponse,
  makeResult,
} from "../test/fixtures";
import { MemoryBackend } from "../test/memoryBackend";
import type { AppPreferences, SendResponse } from "../types";

afterEach(() => {
  window.localStorage.removeItem(THEME_CACHE_KEY);
  delete document.documentElement.dataset.theme;
  delete document.documentElement.dataset.themeMode;
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function renderApp(backend: MemoryBackend) {
  const rendered = render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
  return rendered;
}

describe("R1 视觉设计系统、主题切换与无障碍焦点", () => {
  it("偏好规范化与范围限制保障主题、侧栏宽度与分栏比例合法", () => {
    expect(clampSidebarWidth(100)).toBe(220);
    expect(clampSidebarWidth(900)).toBe(460);
    expect(clampSplitRatio(0.05)).toBe(0.25);
    expect(clampSplitRatio(0.95)).toBe(0.75);
    expect(nextThemeMode("system")).toBe("light");
    expect(nextThemeMode("light")).toBe("dark");
    expect(nextThemeMode("dark")).toBe("system");

    const normalized = normalizeAppPreferences({
      ui: {
        theme: "invalid" as never,
        split_direction: "diagonal" as never,
        sidebar_width: 999,
        split_ratio: 0.01,
        sidebar_collapsed: false,
        response_wrap: true,
        editor_font_size: 13,
      },
    });
    expect(normalized.ui.theme).toBe("system");
    expect(normalized.ui.split_direction).toBe("horizontal");
    expect(normalized.ui.sidebar_width).toBe(460);
    expect(normalized.ui.split_ratio).toBe(0.25);
  });

  it("支持浅色、深色与跟随系统主题实时切换、响应系统偏好变更并在重启后持久化", async () => {
    const listeners = new Set<(e: MediaQueryListEvent) => void>();
    let systemDark = false;
    const originalMatchMedia = window.matchMedia;
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: (query: string): MediaQueryList => ({
        get matches() {
          return query === "(prefers-color-scheme: dark)" ? systemDark : false;
        },
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: (_type: string, cb: EventListenerOrEventListenerObject) => {
          if (typeof cb === "function") listeners.add(cb as (e: MediaQueryListEvent) => void);
        },
        removeEventListener: (_type: string, cb: EventListenerOrEventListenerObject) => {
          if (typeof cb === "function") listeners.delete(cb as (e: MediaQueryListEvent) => void);
        },
        dispatchEvent: () => false,
      }),
    });

    try {
      const backend = new MemoryBackend({});
      const { unmount } = await renderApp(backend);

      // Starts in system (light).
      expect(document.documentElement.dataset.themeMode).toBe("system");
      expect(document.documentElement.dataset.theme).toBe("light");

      // System theme switches to dark while mode is "system".
      act(() => {
        systemDark = true;
        for (const cb of listeners) {
          cb({ matches: true } as MediaQueryListEvent);
        }
      });
      expect(document.documentElement.dataset.theme).toBe("dark");

      // Cycle system -> light -> dark via header button.
      fireEvent.click(screen.getByTestId("theme-toggle"));
      expect(document.documentElement.dataset.themeMode).toBe("light");
      expect(document.documentElement.dataset.theme).toBe("light");

      fireEvent.click(screen.getByTestId("theme-toggle"));
      expect(document.documentElement.dataset.themeMode).toBe("dark");
      expect(document.documentElement.dataset.theme).toBe("dark");

      await waitFor(() => {
        expect(backend.appPrefs.ui.theme).toBe("dark");
      });

      // Simulate restart with same backend preferences.
      unmount();
      document.documentElement.dataset.theme = "light";
      await renderApp(backend);
      expect(document.documentElement.dataset.themeMode).toBe("dark");
      expect(document.documentElement.dataset.theme).toBe("dark");
    } finally {
      window.matchMedia = originalMatchMedia;
    }
  });

  it("弹窗支持焦点捕获（Tab/Shift+Tab）及 Escape 关闭后焦点恢复", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);

    const settingsBtn = screen.getByRole("button", { name: "工作区设置" });
    settingsBtn.focus();
    expect(settingsBtn).toHaveFocus();

    fireEvent.click(settingsBtn);
    const dialog = screen.getByRole("dialog", { name: "工作区设置与外观偏好" });
    expect(dialog.contains(document.activeElement)).toBe(true);

    const focusable = Array.from(
      dialog.querySelectorAll<HTMLElement>("button:not([disabled])"),
    );
    const first = focusable[0];
    const last = focusable[focusable.length - 1];

    last.focus();
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(first).toHaveFocus();

    fireEvent.keyDown(dialog, { key: "Tab", shiftKey: true });
    expect(last).toHaveFocus();

    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "工作区设置与外观偏好" })).not.toBeInTheDocument();
    expect(settingsBtn).toHaveFocus();
  });
});

describe("R2 多标签工作台、并发请求隔离、可拖拽分栏与批量运行抽屉", () => {
  it("并行打开请求 A 与 B：切换标签保留各自草稿与响应，慢请求不被误取消且不串台", async () => {
    const reqA = makeRequest({ name: "接口A", method: "GET", url: "http://127.0.0.1/a" });
    const reqB = makeRequest({ name: "接口B", method: "POST", url: "http://127.0.0.1/b" });
    const collection = makeCollection("Demo", [makeRequestItem(reqA), makeRequestItem(reqB)]);
    const backend = new MemoryBackend({ collections: [collection] });

    const slowA = deferred<SendResponse>();
    const fastB = deferred<SendResponse>();
    const sendSpy = vi
      .spyOn(backend, "sendRequest")
      .mockImplementationOnce(() => slowA.promise)
      .mockImplementationOnce(() => fastB.promise);
    const cancelSpy = vi.spyOn(backend, "cancelRequest");

    await renderApp(backend);

    // Open A, edit draft, and start slow request.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+接口A$/ }));
    fireEvent.change(screen.getByLabelText("请求 URL"), {
      target: { value: "http://127.0.0.1/a-edited" },
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(screen.getByTestId("response-loading")).toBeInTheDocument();

    // Open B while A is still in flight. A must NOT be cancelled.
    fireEvent.click(screen.getByRole("button", { name: /^POST\s+接口B$/ }));
    expect(cancelSpy).not.toHaveBeenCalled();
    expect(screen.getByLabelText("请求 URL")).toHaveValue("http://127.0.0.1/b");
    expect(screen.getByTestId("tab-loading-indicator")).toBeInTheDocument();

    // Send B and resolve B.
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(sendSpy).toHaveBeenCalledTimes(2);
    const tabIdA = sendSpy.mock.calls[0][0].tab_id;
    const tabIdB = sendSpy.mock.calls[1][0].tab_id;
    expect(tabIdA).toBeTruthy();
    expect(tabIdB).toBeTruthy();
    expect(tabIdA).not.toBe(tabIdB);

    await act(async () => {
      fastB.resolve({
        tab_id: tabIdB!,
        request_seq: 2,
        request_id: reqB.id,
        accepted: true,
        result: makeResult({
          request_id: reqB.id,
          response: makeResponse({ body_text: '{"from":"B"}', body_json: { from: "B" } }),
        }),
      });
      await fastB.promise;
    });
    expect(await screen.findByTestId("response-body")).toHaveTextContent(/"from": "B"/);

    // Now resolve A while still viewing B -> B's response must remain intact!
    await act(async () => {
      slowA.resolve({
        tab_id: tabIdA!,
        request_seq: 1,
        request_id: reqA.id,
        accepted: true,
        result: makeResult({
          request_id: reqA.id,
          response: makeResponse({ body_text: '{"from":"A"}', body_json: { from: "A" } }),
        }),
      });
      await slowA.promise;
    });
    expect(screen.getByTestId("response-body")).toHaveTextContent(/"from": "B"/);
    expect(screen.getByTestId("response-body")).not.toHaveTextContent(/"from": "A"/);

    // Switch back to A -> A's edited draft AND response are both preserved!
    fireEvent.click(screen.getByRole("tab", { name: /接口A/ }));
    expect(screen.getByLabelText("请求 URL")).toHaveValue("http://127.0.0.1/a-edited");
    expect(screen.getByTestId("response-body")).toHaveTextContent(/"from": "A"/);
  });

  it("支持多类型标签页、中键关闭、脏关闭确认、右键批量关闭及资源释放", async () => {
    const req1 = makeRequest({ name: "请求1", url: "/1" });
    const req2 = makeRequest({ name: "请求2", url: "/2" });
    const req3 = makeRequest({ name: "请求3", url: "/3" });
    const folder = makeFolder("目录1", [makeRequestItem(req3)]);
    const collection = makeCollection("集合1", [
      makeRequestItem(req1),
      makeRequestItem(req2),
      folder,
    ]);
    const hist = makeHistoryEntry({
      request_path: "历史1",
      request: makeRequest({ name: "历史草稿1", url: "/hist" }),
    });
    const backend = new MemoryBackend({ collections: [collection], history: [hist] });
    const releaseSpy = vi.spyOn(backend, "releaseResponse");

    await renderApp(backend);

    // Open 3 requests + folder + collection.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+请求1$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");
    // Dirty req1.
    fireEvent.change(screen.getByLabelText("请求 URL"), { target: { value: "/1-dirty" } });

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+请求2$/ }));
    fireEvent.click(screen.getByRole("button", { name: "文件夹 目录1" }));
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+请求3$/ }));

    expect(screen.getAllByTestId("workbench-tab")).toHaveLength(4);

    // Middle-click clean tab (请求2) closes immediately.
    const tab2 = screen.getAllByTestId("workbench-tab")[1];
    fireEvent(tab2, new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 1 }));
    expect(screen.getAllByTestId("workbench-tab")).toHaveLength(3);

    // Right-click on 目录1 -> 关闭右侧 (closes 请求3).
    const folderTab = screen.getAllByTestId("workbench-tab")[1];
    fireEvent.contextMenu(folderTab);
    fireEvent.click(screen.getByRole("menuitem", { name: "关闭右侧" }));
    expect(screen.getAllByTestId("workbench-tab")).toHaveLength(2);

    // Try closing dirty 请求1 via × -> confirm dialog appears; Cancel keeps it.
    fireEvent.click(screen.getByRole("button", { name: "关闭标签 请求1" }));
    expect(screen.getByRole("dialog")).toHaveTextContent("请求1");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.getAllByTestId("workbench-tab")).toHaveLength(2);

    // Context menu -> 全部关闭 triggers confirmation for dirty tab, confirm closes all & releases response.
    fireEvent.contextMenu(screen.getAllByTestId("workbench-tab")[0]);
    fireEvent.click(screen.getByRole("menuitem", { name: "全部关闭" }));
    fireEvent.click(screen.getByRole("button", { name: "放弃并关闭" }));
    expect(screen.queryAllByTestId("workbench-tab")).toHaveLength(0);
    expect(releaseSpy).toHaveBeenCalledTimes(1);
  });

  it("支持拖拽调整侧栏宽度与分栏比例、一键切换分栏方向、折叠侧栏与批量运行抽屉，重启后持久化", async () => {
    const req = makeRequest({ name: "接口", url: "/x" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    const { unmount } = await renderApp(backend);

    // Run drawer starts collapsed; toggle opens & closes it.
    expect(screen.getByTestId("run-drawer")).toHaveAttribute("hidden");
    fireEvent.click(screen.getByRole("button", { name: "批量运行" }));
    expect(screen.getByTestId("run-drawer")).not.toHaveAttribute("hidden");
    fireEvent.click(screen.getByRole("button", { name: "收起批量运行面板" }));
    expect(screen.getByTestId("run-drawer")).toHaveAttribute("hidden");

    // Drag sidebar resizer from x=280 to x=340 -> width 340.
    const sidebarResizer = screen.getByTestId("sidebar-resizer");
    fireEvent.mouseDown(sidebarResizer, { button: 0, clientX: 280 });
    fireEvent.mouseMove(window, { clientX: 340 });
    fireEvent.mouseUp(window);
    expect(screen.getByTestId("sidebar-container")).toHaveStyle({ width: "340px" });
    await waitFor(() => expect(backend.appPrefs.ui.sidebar_width).toBe(340));

    // Open request and test split direction toggle + drag ratio.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+接口$/ }));
    expect(screen.getByTestId("request-response-split")).toHaveAttribute(
      "data-direction",
      "horizontal",
    );

    const splitResizer = screen.getByTestId("split-resizer");
    fireEvent.keyDown(splitResizer, { key: "ArrowRight" });
    await waitFor(() => expect(backend.appPrefs.ui.split_ratio).toBe(0.55));

    fireEvent.click(screen.getByTestId("split-direction-toggle"));
    expect(screen.getByTestId("request-response-split")).toHaveAttribute(
      "data-direction",
      "vertical",
    );
    await waitFor(() => expect(backend.appPrefs.ui.split_direction).toBe("vertical"));

    // Collapse sidebar via shortcut Ctrl+B.
    fireEvent.keyDown(window, { key: "b", ctrlKey: true });
    expect(screen.queryByTestId("sidebar-container")).not.toBeInTheDocument();
    await waitFor(() => expect(backend.appPrefs.ui.sidebar_collapsed).toBe(true));

    // Simulate restart: layout preferences persist!
    unmount();
    await renderApp(backend);
    expect(screen.queryByTestId("sidebar-container")).not.toBeInTheDocument();
    // Expand sidebar again to verify persisted width.
    fireEvent.click(screen.getByRole("button", { name: "展开侧栏" }));
    expect(screen.getByTestId("sidebar-container")).toHaveStyle({ width: "340px" });
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+接口$/ }));
    expect(screen.getByTestId("request-response-split")).toHaveAttribute(
      "data-direction",
      "vertical",
    );
    expect(screen.getByTestId("split-resizer")).toHaveAttribute("aria-valuenow", "55");
  });
});

describe("R3 全局命令面板与统一快捷键中心", () => {
  it("Ctrl/⌘+K 唤起命令面板，支持中英文模糊搜索跳转请求、切换环境与执行常用动作", async () => {
    const loginReq = makeRequest({ name: "用户登录", method: "POST", url: "{{baseUrl}}/auth/login" });
    const collection = makeCollection("核心服务", [makeRequestItem(loginReq)]);
    const dev = makeEnvironment("开发环境", []);
    const prod = makeEnvironment("生产环境", []);
    const backend = new MemoryBackend({
      collections: [collection],
      environments: [dev, prod],
      settings: { active_environment_id: dev.id },
    });

    await renderApp(backend);

    // Open command palette via Ctrl+K and search request by URL keyword.
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const palette = screen.getByTestId("command-palette");
    const input = within(palette).getByLabelText("搜索请求、环境或命令");
    expect(input).toHaveFocus();

    fireEvent.change(input, { target: { value: "auth/login" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(screen.queryByTestId("command-palette")).not.toBeInTheDocument();
    expect(screen.getByLabelText("请求名称")).toHaveValue("用户登录");

    // Reopen and switch active environment by Chinese name.
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const input2 = screen.getByLabelText("搜索请求、环境或命令");
    fireEvent.change(input2, { target: { value: "切换 生产环境" } });
    fireEvent.keyDown(input2, { key: "Enter" });
    await waitFor(() => {
      expect(backend.settings.active_environment_id).toBe(prod.id);
    });
    expect(screen.getByRole("combobox", { name: "环境切换器" })).toHaveAttribute("data-value", prod.id);

    // Open environment in a workbench tab via command palette.
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input3 = screen.getByLabelText("搜索请求、环境或命令");
    fireEvent.change(input3, { target: { value: "编辑环境 生产" } });
    fireEvent.keyDown(input3, { key: "Enter" });
    expect(screen.getByLabelText("环境设置")).toBeInTheDocument();
    expect(screen.getByLabelText("环境名称")).toHaveValue("生产环境");

    // English fuzzy match for dark theme.
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input4 = screen.getByLabelText("搜索请求、环境或命令");
    fireEvent.change(input4, { target: { value: "dark theme" } });
    fireEvent.keyDown(input4, { key: "Enter" });
    expect(document.documentElement.dataset.theme).toBe("dark");
  });

  it("统一快捷键覆盖聚焦 URL、切标签、发送/取消与设置，且严格避让 IME 组合态和弹窗", async () => {
    const req1 = makeRequest({ name: "第一接口", url: "http://127.0.0.1/1" });
    const req2 = makeRequest({ name: "第二接口", url: "http://127.0.0.1/2" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req1), makeRequestItem(req2)])],
    });
    const pending = deferred<SendResponse>();
    vi.spyOn(backend, "sendRequest").mockImplementationOnce(() => pending.promise);
    const cancelSpy = vi.spyOn(backend, "cancelRequest");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+第一接口$/ }));
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+第二接口$/ }));

    // Ctrl+Tab cycles tabs.
    fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
    expect(screen.getByLabelText("请求名称")).toHaveValue("第一接口");
    fireEvent.keyDown(window, { key: "Tab", ctrlKey: true, shiftKey: true });
    expect(screen.getByLabelText("请求名称")).toHaveValue("第二接口");

    // Ctrl+L focuses URL input.
    fireEvent.keyDown(window, { key: "l", ctrlKey: true });
    expect(screen.getByLabelText("请求 URL")).toHaveFocus();

    // IME composition blocks shortcuts!
    fireEvent.keyDown(window, { key: "k", ctrlKey: true, isComposing: true });
    expect(screen.queryByTestId("command-palette")).not.toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Enter", ctrlKey: true, isComposing: true });
    expect(backend.callsFor("sendRequest")).toHaveLength(0);

    // Ctrl+Enter sends, and pressing Ctrl+Enter again while loading cancels!
    fireEvent.keyDown(window, { key: "Enter", ctrlKey: true });
    expect(screen.getByTestId("response-loading")).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Enter", ctrlKey: true });
    expect(screen.getByTestId("cancelled-state")).toBeInTheDocument();
    expect(cancelSpy).toHaveBeenCalledTimes(1);

    // Ctrl+, opens settings; while open, Ctrl+W does not close tabs.
    fireEvent.keyDown(window, { key: ",", ctrlKey: true });
    expect(screen.getByRole("dialog", { name: "工作区设置与外观偏好" })).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "w", ctrlKey: true });
    expect(screen.getAllByTestId("workbench-tab")).toHaveLength(2);

    // Platform shortcut formatting.
    expect(formatShortcut("Mod+K", false)).toBe("Ctrl+K");
    expect(formatShortcut("Mod+K", true)).toBe("⌘K");
    expect(formatShortcut("Ctrl+Tab", false)).toBe("Ctrl+Tab");
    expect(formatShortcut("Ctrl+Tab", true)).toBe("⌃Tab");
    expect(formatShortcut("Ctrl+Shift+Tab", false)).toBe("Ctrl+Shift+Tab");
    expect(formatShortcut("Ctrl+Shift+Tab", true)).toBe("⌃⇧Tab");
  });

  it("关闭在途请求标签自动取消该标签请求；命令面板可打开 Cookie 管理器", async () => {
    const req1 = makeRequest({ name: "慢接口", url: "http://127.0.0.1/slow" });
    const req2 = makeRequest({ name: "普通接口", url: "http://127.0.0.1/ok" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req1), makeRequestItem(req2)])],
      cookies: [
        {
          name: "sid",
          value: "secret-cookie",
          domain: "127.0.0.1",
          host_only: true,
          path: "/",
          expires_at_ms: null,
          http_only: true,
          secure: false,
          same_site: "Lax",
        },
      ],
    });
    const slow = deferred<SendResponse>();
    vi.spyOn(backend, "sendRequest").mockImplementationOnce(() => slow.promise);
    const cancelSpy = vi.spyOn(backend, "cancelRequest");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+慢接口$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(screen.getByTestId("response-loading")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+普通接口$/ }));
    // Right-click 普通接口 -> 关闭其他 (closes 慢接口 and cancels its in-flight send).
    fireEvent.contextMenu(screen.getAllByTestId("workbench-tab")[1]);
    fireEvent.click(screen.getByRole("menuitem", { name: "关闭其他" }));
    expect(screen.getAllByTestId("workbench-tab")).toHaveLength(1);
    expect(cancelSpy).toHaveBeenCalledTimes(1);
    expect(cancelSpy.mock.calls[0][1]).toBe(req1.id);
    expect(cancelSpy.mock.calls[0][2]).toBeTruthy();

    // Open Cookie Manager via Command Palette.
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input = screen.getByLabelText("搜索请求、环境或命令");
    fireEvent.change(input, { target: { value: "cookie" } });
    fireEvent.keyDown(input, { key: "Enter" });
    const cookieDialog = await screen.findByRole("dialog", { name: "Cookie 管理器" });
    expect(await within(cookieDialog).findByText("sid")).toBeInTheDocument();
    // Cookie values are not exposed as plaintext in the summary table.
    expect(within(cookieDialog).queryByText("secret-cookie")).not.toBeInTheDocument();
  });
});

describe("T4-A2 返修回归验证（焦点恢复、首帧主题、状态码语义色、拖拽清理、环境同步与资源释放）", () => {
  it("CommandPalette 关闭后恢复原触发控件焦点，执行聚焦新控件的命令时不抢回焦点；TabBar 右键菜单支持 Escape 恢复焦点与 Tab 关闭", async () => {
    const req = makeRequest({ name: "接口1", url: "http://127.0.0.1/1" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    await renderApp(backend);

    // 1. Escape on CommandPalette (with autoFocus input) restores focus to trigger button.
    const triggerBtn = screen.getByRole("button", { name: "打开命令面板" });
    triggerBtn.focus();
    expect(triggerBtn).toHaveFocus();

    fireEvent.click(triggerBtn);
    const paletteInput = screen.getByLabelText("搜索请求、环境或命令");
    expect(paletteInput).toHaveFocus();

    fireEvent.keyDown(paletteInput, { key: "Escape" });
    expect(screen.queryByTestId("command-palette")).not.toBeInTheDocument();
    expect(triggerBtn).toHaveFocus();

    // 2. Executing "新建临时请求" keeps focus on the auto-focused URL input (not stolen back to triggerBtn).
    fireEvent.click(triggerBtn);
    const paletteInput2 = screen.getByLabelText("搜索请求、环境或命令");
    fireEvent.change(paletteInput2, { target: { value: "新建临时请求" } });
    fireEvent.keyDown(paletteInput2, { key: "Enter" });
    expect(screen.queryByTestId("command-palette")).not.toBeInTheDocument();
    expect(screen.getByLabelText("请求 URL")).toHaveFocus();

    // 3. Opening another Modal from CommandPalette restores focus to original trigger on Escape.
    triggerBtn.focus();
    fireEvent.click(triggerBtn);
    const paletteInput3 = screen.getByLabelText("搜索请求、环境或命令");
    fireEvent.change(paletteInput3, { target: { value: "打开工作区设置" } });
    fireEvent.keyDown(paletteInput3, { key: "Enter" });
    const settingsDialog = screen.getByRole("dialog", { name: "工作区设置与外观偏好" });
    expect(settingsDialog.contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(settingsDialog, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "工作区设置与外观偏好" })).not.toBeInTheDocument();
    expect(triggerBtn).toHaveFocus();

    // 4. TabBar context menu: Escape closes menu and restores focus to the tab button; Tab closes menu.
    const tabWrapper = screen.getAllByTestId("workbench-tab")[0];
    const tabTrigger = within(tabWrapper).getByRole("tab");
    fireEvent.contextMenu(tabWrapper);
    const menu = screen.getByRole("menu", { name: "标签页操作" });
    expect(menu.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(menu, { key: "Escape" });
    expect(screen.queryByRole("menu", { name: "标签页操作" })).not.toBeInTheDocument();
    expect(tabTrigger).toHaveFocus();

    fireEvent.contextMenu(tabWrapper);
    const menu2 = screen.getByRole("menu", { name: "标签页操作" });
    fireEvent.keyDown(menu2, { key: "Tab" });
    expect(screen.queryByRole("menu", { name: "标签页操作" })).not.toBeInTheDocument();
  });

  it("重启首帧立即应用本地缓存深色主题不闪烁，待 getAppPrefs 返回后以 preferences.json 为准对齐", async () => {
    const backend = new MemoryBackend({});
    const { unmount } = await renderApp(backend);

    // Switch to dark theme (cycles system -> light -> dark).
    fireEvent.click(screen.getByTestId("theme-toggle"));
    fireEvent.click(screen.getByTestId("theme-toggle"));
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(THEME_CACHE_KEY)).toBe("dark");
    unmount();

    // Simulate cold restart with pending getAppPrefs() IPC.
    delete document.documentElement.dataset.theme;
    delete document.documentElement.dataset.themeMode;
    const pendingPrefs = deferred<AppPreferences>();
    vi.spyOn(backend, "getAppPrefs").mockImplementationOnce(() => pendingPrefs.promise);

    render(<App backend={backend} />);
    // Even BEFORE getAppPrefs resolves, root already has dark theme from cache (no light flash).
    expect(document.documentElement.dataset.themeMode).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");

    // When preferences.json returns "light", DOM and cache align to preferences.json.
    await act(async () => {
      pendingPrefs.resolve({
        ...backend.appPrefs,
        ui: { ...backend.appPrefs.ui, theme: "light" },
      });
      await pendingPrefs.promise;
    });
    expect(document.documentElement.dataset.themeMode).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(window.localStorage.getItem(THEME_CACHE_KEY)).toBe("light");
  });

  it("CSS 提供 prefers-color-scheme 深色兜底，且状态码语义类不被 .status-pill 覆盖", async () => {
    const fsModuleName = "node:fs";
    const { readFileSync } = (await import(/* @vite-ignore */ fsModuleName)) as {
      readFileSync: (path: string, encoding: string) => string;
    };
    const stylesCss = readFileSync("src/styles.css", "utf8");
    expect(stylesCss).toMatch(
      /@media\s*\(prefers-color-scheme:\s*dark\)\s*\{\s*:root:not\(\[data-theme\]\)/,
    );

    const statusPillIndex = stylesCss.indexOf(".status-pill {");
    expect(statusPillIndex).toBeGreaterThan(-1);
    for (const cls of [".status-2xx", ".status-3xx", ".status-4xx", ".status-5xx"]) {
      const idx = stylesCss.indexOf(cls);
      expect(idx).toBeGreaterThan(statusPillIndex);
      expect(stylesCss).toContain(`.status-pill${cls}`);
    }
  });

  it("SplitPane 与 SidebarResizer 拖拽期间卸载时彻底解绑 window 监听器且不再触发回调", () => {
    const addSpy = vi.spyOn(window, "addEventListener");
    const removeSpy = vi.spyOn(window, "removeEventListener");

    // 1. SplitPane unmount mid-drag.
    const onChangeRatio = vi.fn();
    const onCommitRatio = vi.fn();
    const split = render(
      <SplitPane
        direction="horizontal"
        ratio={0.5}
        first={<div>first</div>}
        second={<div>second</div>}
        onChangeRatio={onChangeRatio}
        onCommitRatio={onCommitRatio}
      />,
    );
    const splitBefore = addSpy.mock.calls.length;
    fireEvent.mouseDown(screen.getByTestId("split-resizer"), { button: 0, clientX: 500, clientY: 100 });
    const addedForSplit = addSpy.mock.calls.slice(splitBefore);
    expect(addedForSplit).toHaveLength(5);

    split.unmount();
    for (const [type, handler] of addedForSplit) {
      expect(removeSpy).toHaveBeenCalledWith(type, handler);
    }

    fireEvent.mouseMove(window, { clientX: 650, clientY: 100 });
    fireEvent.mouseUp(window);
    expect(onChangeRatio).not.toHaveBeenCalled();
    expect(onCommitRatio).not.toHaveBeenCalled();

    // 2. SidebarResizer unmount mid-drag.
    addSpy.mockClear();
    removeSpy.mockClear();
    const onChangeWidth = vi.fn();
    const onCommitWidth = vi.fn();
    const sidebar = render(
      <SidebarResizer
        width={280}
        onChangeWidth={onChangeWidth}
        onCommitWidth={onCommitWidth}
      />,
    );
    const sidebarBefore = addSpy.mock.calls.length;
    fireEvent.mouseDown(screen.getByTestId("sidebar-resizer"), { button: 0, clientX: 280 });
    const addedForSidebar = addSpy.mock.calls.slice(sidebarBefore);
    expect(addedForSidebar).toHaveLength(5);

    sidebar.unmount();
    for (const [type, handler] of addedForSidebar) {
      expect(removeSpy).toHaveBeenCalledWith(type, handler);
    }

    fireEvent.mouseMove(window, { clientX: 350 });
    fireEvent.mouseUp(window);
    expect(onChangeWidth).not.toHaveBeenCalled();
    expect(onCommitWidth).not.toHaveBeenCalled();

    addSpy.mockRestore();
    removeSpy.mockRestore();
  });

  it("干净的 EnvironmentTab 在工作区刷新后自动同步最新变量，不覆盖脚本或侧栏写入的新变量；脏标签保留未保存草稿", async () => {
    const req = makeRequest({ name: "登录接口", method: "POST", url: "http://127.0.0.1/login" });
    const dev = makeEnvironment("开发环境", [
      { key: "baseUrl", value: "http://127.0.0.1", enabled: true, secret: false },
    ]);
    const staging = makeEnvironment("预发环境", [
      { key: "host", value: "staging.local", enabled: true, secret: false },
    ]);
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
      environments: [dev, staging],
      settings: { active_environment_id: dev.id },
    });

    // Simulate post-response script writing a new variable into "开发环境" on sendRequest.
    const originalSend = backend.sendRequest.bind(backend);
    vi.spyOn(backend, "sendRequest").mockImplementationOnce(async (args) => {
      const target = backend.environments.find((item) => item.id === dev.id)!;
      target.variables.push({ key: "token", value: "from-script", enabled: true, secret: false });
      return originalSend(args);
    });

    await renderApp(backend);

    // Open both environments as tabs; keep 开发环境 clean, make 预发环境 dirty.
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    fireEvent.change(screen.getByLabelText("搜索请求、环境或命令"), {
      target: { value: "编辑环境 开发环境" },
    });
    fireEvent.keyDown(screen.getByLabelText("搜索请求、环境或命令"), { key: "Enter" });
    expect(screen.getByLabelText("变量名 1")).toHaveValue("baseUrl");

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    fireEvent.change(screen.getByLabelText("搜索请求、环境或命令"), {
      target: { value: "编辑环境 预发环境" },
    });
    fireEvent.keyDown(screen.getByLabelText("搜索请求、环境或命令"), { key: "Enter" });
    fireEvent.change(screen.getByLabelText("环境名称"), { target: { value: "预发环境-草稿" } });

    // Open request and send it -> triggers reloadWorkspace() with new "token" variable.
    fireEvent.click(screen.getByRole("button", { name: /^POST\s+登录接口$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");

    // Switch back to clean 开发环境 tab -> must display the newly written "token" variable!
    fireEvent.click(screen.getByRole("tab", { name: /开发环境/ }));
    expect(await screen.findByLabelText("变量名 2")).toHaveValue("token");
    expect(screen.getByLabelText("变量值 2")).toHaveValue("from-script");

    // Edit name and save -> token written by script must be preserved!
    fireEvent.change(screen.getByLabelText("环境名称"), { target: { value: "开发环境-已改名" } });
    fireEvent.click(screen.getByRole("button", { name: "保存环境" }));
    await waitFor(() => {
      const saved = backend.environments.find((item) => item.id === dev.id)!;
      expect(saved.name).toBe("开发环境-已改名");
      expect(saved.variables.some((v) => v.key === "token" && v.value === "from-script")).toBe(true);
    });

    // Dirty 预发环境 tab preserved its unsaved draft across workspace reloads.
    fireEvent.click(screen.getByRole("tab", { name: /预发环境-草稿/ }));
    expect(screen.getByLabelText("环境名称")).toHaveValue("预发环境-草稿");
  });

  it("CommandPalette 与 Modal 避让 WebKitGTK keyCode=229 输入法组合态，方向键导航自动滚入可视区", async () => {
    const requests = Array.from({ length: 12 }, (_, idx) =>
      makeRequestItem(makeRequest({ name: `接口-${idx + 1}`, url: `/api/${idx + 1}` })),
    );
    const backend = new MemoryBackend({
      collections: [makeCollection("大集合", requests)],
    });
    const scrollSpy = vi.spyOn(Element.prototype, "scrollIntoView");

    await renderApp(backend);
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const paletteInput = screen.getByLabelText("搜索请求、环境或命令");

    // keyCode 229 Enter must NOT execute command or close palette.
    fireEvent.keyDown(paletteInput, { key: "Enter", keyCode: 229 });
    expect(screen.getByTestId("command-palette")).toBeInTheDocument();

    // keyCode 229 Escape must NOT close Modal.
    const dialog = screen.getByRole("dialog", { name: "全局命令面板" });
    fireEvent.keyDown(dialog, { key: "Escape", keyCode: 229 });
    expect(screen.getByTestId("command-palette")).toBeInTheDocument();

    // ArrowDown scrolls active option into view.
    scrollSpy.mockClear();
    fireEvent.keyDown(paletteInput, { key: "ArrowDown" });
    expect(scrollSpy).toHaveBeenCalledWith({ block: "nearest" });

    scrollSpy.mockRestore();
  });

  it("在途请求被取消或后端返回过时响应时释放新分配的 response_id 缓存", async () => {
    const req1 = makeRequest({ name: "竞态接口1", url: "http://127.0.0.1/race1" });
    const req2 = makeRequest({ name: "竞态接口2", url: "http://127.0.0.1/race2" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req1), makeRequestItem(req2)])],
    });

    const deferred1 = deferred<SendResponse>();
    const deferred2 = deferred<SendResponse>();
    const deferred3 = deferred<SendResponse>();
    vi.spyOn(backend, "sendRequest")
      .mockImplementationOnce(() => deferred1.promise)
      .mockImplementationOnce(() => deferred2.promise)
      .mockImplementationOnce(() => deferred3.promise);
    const releaseSpy = vi.spyOn(backend, "releaseResponse");

    await renderApp(backend);

    // 1. Cancelled in-flight request resolves late with a response_id -> must be released.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+竞态接口1$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    fireEvent.click(screen.getByRole("button", { name: "取消请求" }));

    await act(async () => {
      deferred1.resolve({
        tab_id: "t1",
        request_seq: 1,
        request_id: req1.id,
        accepted: true,
        result: makeResult({
          request_id: req1.id,
          response: makeResponse({ response_id: "resp-orphan-cancelled" }),
        }),
      });
      await deferred1.promise;
    });
    expect(releaseSpy).toHaveBeenCalledWith("resp-orphan-cancelled");

    // 2. Closing a tab mid-flight and receiving a late response_id -> must be released.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+竞态接口2$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    fireEvent.click(screen.getByRole("button", { name: "关闭标签 竞态接口2" }));
    await act(async () => {
      deferred2.resolve({
        tab_id: "t2",
        request_seq: 2,
        request_id: req2.id,
        accepted: true,
        result: makeResult({
          request_id: req2.id,
          response: makeResponse({ response_id: "resp-orphan-closed" }),
        }),
      });
      await deferred2.promise;
    });
    expect(releaseSpy).toHaveBeenCalledWith("resp-orphan-closed");

    // 3. Rejected (accepted: false) response carrying a response_id -> must be released.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+竞态接口2$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await act(async () => {
      deferred3.resolve({
        tab_id: "t3",
        request_seq: 3,
        request_id: req2.id,
        accepted: false,
        result: makeResult({
          request_id: req2.id,
          response: makeResponse({ response_id: "resp-orphan-rejected" }),
        }),
      });
      await deferred3.promise;
    });
    expect(releaseSpy).toHaveBeenCalledWith("resp-orphan-rejected");
  });
});
