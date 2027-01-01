import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import { formatShortcut } from "../hooks/useShortcuts";
import {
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
import type { SendResponse } from "../types";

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
    expect(await screen.findByText(/"from": "B"/)).toBeInTheDocument();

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
    expect(screen.getByText(/"from": "B"/)).toBeInTheDocument();
    expect(screen.queryByText(/"from": "A"/)).not.toBeInTheDocument();

    // Switch back to A -> A's edited draft AND response are both preserved!
    fireEvent.click(screen.getByRole("tab", { name: /接口A/ }));
    expect(screen.getByLabelText("请求 URL")).toHaveValue("http://127.0.0.1/a-edited");
    expect(screen.getByText(/"from": "A"/)).toBeInTheDocument();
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
    fireEvent.click(screen.getByRole("button", { name: /📁 目录1/ }));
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
    expect((screen.getByLabelText("环境切换器") as HTMLSelectElement).value).toBe(prod.id);

    // Open environment in a workbench tab via command palette.
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input3 = screen.getByLabelText("搜索请求、环境或命令");
    fireEvent.change(input3, { target: { value: "编辑环境 生产" } });
    fireEvent.keyDown(input3, { key: "Enter" });
    expect(screen.getByLabelText("环境设置")).toBeInTheDocument();
    expect(screen.getByLabelText("标签环境名称")).toHaveValue("生产环境");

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
