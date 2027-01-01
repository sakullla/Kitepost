import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import App from "../App";
import { groupHistoryByDate } from "../components/Sidebar";
import { PopoverMenu } from "../components/ui/PopoverMenu";
import { SelectMenu } from "../components/ui/SelectMenu";
import {
  DENSITY_CACHE_KEY,
  THEME_CACHE_KEY,
  THEME_PRESET_CACHE_KEY,
  normalizeAppPreferences,
} from "../theme";
import {
  makeCollection,
  makeEnvironment,
  makeFolder,
  makeHistoryEntry,
  makeRequest,
  makeRequestItem,
} from "../test/fixtures";
import { MemoryBackend } from "../test/memoryBackend";

afterEach(() => {
  window.localStorage.removeItem(THEME_CACHE_KEY);
  window.localStorage.removeItem(THEME_PRESET_CACHE_KEY);
  window.localStorage.removeItem(DENSITY_CACHE_KEY);
  delete document.documentElement.dataset.theme;
  delete document.documentElement.dataset.themeMode;
  delete document.documentElement.dataset.themePreset;
  delete document.documentElement.dataset.density;
});

async function renderApp(backend: MemoryBackend) {
  const rendered = render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
  return rendered;
}

describe("T4 现代视觉系统、多主题预设、密度与自定义无障碍控件", () => {
  it("模块化 CSS 拆分完整并通过 src/styles.css 统一汇入", async () => {
    const fsModuleName = "node:fs";
    const { readFileSync, existsSync } = (await import(/* @vite-ignore */ fsModuleName)) as {
      readFileSync: (path: string, encoding: string) => string;
      existsSync: (path: string) => boolean;
    };
    const entryCss = readFileSync("src/styles.css", "utf8");
    const modules = ["tokens.css", "themes.css", "shell.css", "editor.css", "response.css", "modals.css"];
    for (const file of modules) {
      expect(existsSync(`src/styles/${file}`)).toBe(true);
      expect(entryCss).toContain(`./styles/${file}`);
    }
    const themesCss = readFileSync("src/styles/themes.css", "utf8");
    for (const preset of ["porcelain", "obsidian", "nord", "tokyo_night", "catppuccin"]) {
      expect(themesCss).toContain(`data-theme-preset="${preset}"`);
    }
    const responseCss = readFileSync("src/styles/response.css", "utf8");
    expect(responseCss).toMatch(/\.run-request-list[\s\S]*?list-style:\s*none;/);
  });

  it("支持 5 套主题预设与舒适/紧凑密度即时切换并跨重启持久化", async () => {
    const backend = new MemoryBackend({});
    const { unmount } = await renderApp(backend);

    // Switch theme preset via StatusBar PopoverMenu -> Tokyo Night.
    fireEvent.click(screen.getByTestId("theme-preset-trigger"));
    const menu = screen.getByRole("menu", { name: "配色主题方案" });
    expect(within(menu).getAllByRole("menuitem")).toHaveLength(5);
    fireEvent.click(within(menu).getByRole("menuitem", { name: /Tokyo Night/ }));

    expect(document.documentElement.dataset.themePreset).toBe("tokyo_night");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(THEME_PRESET_CACHE_KEY)).toBe("tokyo_night");

    // Switch to Nord via Command Palette.
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const paletteInput = screen.getByLabelText("搜索请求、环境或命令");
    fireEvent.change(paletteInput, { target: { value: "Nord" } });
    fireEvent.keyDown(paletteInput, { key: "Enter" });
    expect(document.documentElement.dataset.themePreset).toBe("nord");
    expect(document.documentElement.dataset.theme).toBe("dark");

    // Toggle density comfortable -> compact via StatusBar.
    expect(document.documentElement.dataset.density).toBe("comfortable");
    fireEvent.click(screen.getByTestId("density-toggle"));
    expect(document.documentElement.dataset.density).toBe("compact");
    expect(window.localStorage.getItem(DENSITY_CACHE_KEY)).toBe("compact");

    await waitFor(() => {
      expect(backend.appPrefs.ui.theme_preset).toBe("nord");
      expect(backend.appPrefs.ui.density).toBe("compact");
    });

    // Restart app -> Nord + compact persist!
    unmount();
    delete document.documentElement.dataset.themePreset;
    delete document.documentElement.dataset.density;

    await renderApp(backend);
    expect(document.documentElement.dataset.themePreset).toBe("nord");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(document.documentElement.dataset.density).toBe("compact");

    // Verify normalizeAppPreferences coerces hyphenated presets & invalid density safely.
    const norm = normalizeAppPreferences({
      ui: {
        theme: "dark",
        theme_preset: "tokyo-night",
        density: "giant",
      } as never,
    });
    expect(norm.ui.theme_preset).toBe("tokyo_night");
    expect(norm.ui.density).toBe("comfortable");
  });

  it("壳层界面全面使用 Lucide 矢量图标，无原始 Emoji 或符号残余", async () => {
    const req = makeRequest({ name: "健康检查", url: "/health" });
    const folder = makeFolder("系统", [makeRequestItem(req)]);
    const col = makeCollection("核心服务", [folder]);
    const backend = new MemoryBackend({ collections: [col] });
    await renderApp(backend);

    const shellText = document.body.textContent ?? "";
    for (const forbidden of ["📦", "📁", "▸", "▾", "◂", "⋯"]) {
      expect(shellText).not.toContain(forbidden);
    }
    expect(document.querySelectorAll("svg.lucide").length).toBeGreaterThan(10);
  });

  it("SelectMenu 与 PopoverMenu 支持纯键盘导航、Enter 确认与 Escape 关闭并恢复焦点", () => {
    let selected = "a";
    const onSelect = (val: string) => {
      selected = val;
    };
    const { rerender } = render(
      <div>
        <SelectMenu
          ariaLabel="测试下拉"
          value={selected}
          options={[
            { value: "a", label: "选项A" },
            { value: "b", label: "选项B" },
            { value: "c", label: "选项C" },
          ]}
          onChange={onSelect}
        />
        <PopoverMenu
          ariaLabel="打开操作菜单"
          menuLabel="测试菜单"
          triggerContent="菜单"
          entries={[
            { id: "m1", label: "动作一", onSelect: () => {} },
            { id: "m2", label: "动作二", onSelect: () => {} },
          ]}
        />
      </div>,
    );

    const combobox = screen.getByRole("combobox", { name: "测试下拉" });
    combobox.focus();
    fireEvent.keyDown(combobox, { key: "ArrowDown" });
    expect(screen.getByRole("listbox", { name: "测试下拉" })).toBeInTheDocument();

    // Escape closes and restores focus to trigger.
    fireEvent.keyDown(combobox, { key: "Escape" });
    expect(screen.queryByRole("listbox", { name: "测试下拉" })).not.toBeInTheDocument();
    expect(combobox).toHaveFocus();

    // Open again, navigate down twice to C, Enter selects C.
    fireEvent.keyDown(combobox, { key: "Enter" });
    fireEvent.keyDown(combobox, { key: "ArrowDown" });
    fireEvent.keyDown(combobox, { key: "ArrowDown" });
    fireEvent.keyDown(combobox, { key: "Enter" });
    expect(selected).toBe("c");
    expect(combobox).toHaveFocus();

    rerender(
      <PopoverMenu
        ariaLabel="打开操作菜单"
        menuLabel="测试菜单"
        triggerContent="菜单"
        entries={[
          { id: "m1", label: "动作一", onSelect: () => {} },
          { id: "m2", label: "动作二", onSelect: () => {} },
        ]}
      />,
    );
    const menuTrigger = screen.getByRole("button", { name: "打开操作菜单" });
    menuTrigger.focus();
    fireEvent.click(menuTrigger);
    const menu = screen.getByRole("menu", { name: "测试菜单" });
    const items = within(menu).getAllByRole("menuitem");
    expect(items[0]).toHaveFocus();
    fireEvent.keyDown(menu, { key: "ArrowDown" });
    expect(items[1]).toHaveFocus();
    fireEvent.keyDown(menu, { key: "Escape" });
    expect(screen.queryByRole("menu", { name: "测试菜单" })).not.toBeInTheDocument();
    expect(menuTrigger).toHaveFocus();
  });

  it("PopoverMenu 在真实浏览器 mousedown -> click 事件序列下再次点击触发器可正常关闭，且切到另一菜单时互斥关闭", () => {
    render(
      <div>
        <PopoverMenu
          ariaLabel="菜单一触发器"
          menuLabel="菜单一"
          triggerContent={<span data-testid="trigger-one-inner">一</span>}
          entries={[{ id: "a1", label: "项一", onSelect: () => {} }]}
        />
        <PopoverMenu
          ariaLabel="菜单二触发器"
          menuLabel="菜单二"
          triggerContent="二"
          entries={[{ id: "b1", label: "项二", onSelect: () => {} }]}
        />
      </div>,
    );

    const trigger1 = screen.getByRole("button", { name: "菜单一触发器" });
    const trigger1Inner = screen.getByTestId("trigger-one-inner");
    const trigger2 = screen.getByRole("button", { name: "菜单二触发器" });

    // Open menu 1 via realistic mouseDown -> click.
    fireEvent.mouseDown(trigger1);
    fireEvent.click(trigger1);
    expect(screen.getByRole("menu", { name: "菜单一" })).toBeInTheDocument();
    expect(trigger1).toHaveAttribute("aria-expanded", "true");

    // Clicking trigger 1 again (including inner element) with mouseDown -> click closes it without reopening.
    fireEvent.mouseDown(trigger1Inner);
    fireEvent.click(trigger1Inner);
    expect(screen.queryByRole("menu", { name: "菜单一" })).not.toBeInTheDocument();
    expect(trigger1).toHaveAttribute("aria-expanded", "false");

    // Re-open menu 1, then click trigger 2 -> menu 1 closes and menu 2 opens.
    fireEvent.mouseDown(trigger1);
    fireEvent.click(trigger1);
    expect(screen.getByRole("menu", { name: "菜单一" })).toBeInTheDocument();

    fireEvent.mouseDown(trigger2);
    fireEvent.click(trigger2);
    expect(screen.queryByRole("menu", { name: "菜单一" })).not.toBeInTheDocument();
    expect(screen.getByRole("menu", { name: "菜单二" })).toBeInTheDocument();

    // Clicking outside closes menu 2.
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole("menu", { name: "菜单二" })).not.toBeInTheDocument();
  });
});

describe("T4 四段式极简壳层、增强标签栏与会话恢复", () => {
  it("呈现左侧活动栏、极简顶栏、状态栏与高颜值欢迎工作台", async () => {
    const backend = new MemoryBackend({
      cookies: [
        {
          name: "sid",
          value: "abc",
          domain: "example.test",
          host_only: true,
          path: "/",
          expires_at_ms: null,
          http_only: true,
          secure: false,
          same_site: null,
        },
      ],
    });
    await renderApp(backend);

    const topbar = screen.getByTestId("app-topbar");
    const activityBar = screen.getByTestId("activity-bar");
    const statusBar = screen.getByTestId("app-statusbar");
    const welcome = screen.getByTestId("welcome-canvas");

    // TopBar is minimalist: workspace switcher + command palette + env switcher (no batch run / cookie buttons).
    expect(within(topbar).getByRole("button", { name: "切换本地工作区" })).toBeInTheDocument();
    expect(within(topbar).getByRole("button", { name: "打开命令面板" })).toBeInTheDocument();
    expect(within(topbar).getByRole("combobox", { name: "环境切换器" })).toBeInTheDocument();
    expect(within(topbar).queryByRole("button", { name: "批量运行" })).not.toBeInTheDocument();
    expect(within(topbar).queryByRole("button", { name: "工作区设置" })).not.toBeInTheDocument();

    // ActivityBar hosts views & tools.
    expect(within(activityBar).getByRole("tab", { name: "集合" })).toBeInTheDocument();
    expect(within(activityBar).getByRole("tab", { name: "环境" })).toBeInTheDocument();
    expect(within(activityBar).getByRole("tab", { name: "历史" })).toBeInTheDocument();
    expect(within(activityBar).getByRole("button", { name: "批量运行" })).toBeInTheDocument();
    expect(within(activityBar).getByRole("button", { name: "WebDAV 同步" })).toBeInTheDocument();
    expect(within(activityBar).getByRole("button", { name: "工作区设置" })).toBeInTheDocument();

    // StatusBar shows offline status & live cookie count.
    expect(within(statusBar).getByTestId("statusbar-sync")).toHaveTextContent("本地离线");
    await waitFor(() => {
      expect(within(statusBar).getByTestId("statusbar-cookies")).toHaveTextContent("Cookie 1");
    });

    // WelcomeCanvas shows quick start actions.
    expect(within(welcome).getByRole("button", { name: /新建临时请求/ })).toBeInTheDocument();
    expect(within(welcome).getByRole("button", { name: /粘贴 cURL/ })).toBeInTheDocument();
    expect(within(welcome).getByRole("button", { name: /导入 API 集合/ })).toBeInTheDocument();

    // Collapsing sidebar then clicking ActivityBar "历史" auto-expands sidebar.
    fireEvent.click(within(statusBar).getByRole("button", { name: "折叠侧栏" }));
    expect(screen.queryByTestId("sidebar-container")).not.toBeInTheDocument();
    fireEvent.click(within(activityBar).getByRole("tab", { name: "历史" }));
    expect(screen.getByTestId("sidebar-container")).toBeInTheDocument();
  });

  it("支持标签拖拽重排、固定标签防误关、复制标签及重启会话自动恢复（跳过已删除条目）", async () => {
    const req1 = makeRequest({ name: "接口一", url: "https://api.test/1" });
    const req2 = makeRequest({ name: "接口二", url: "https://api.test/2" });
    const req3 = makeRequest({ name: "接口三", url: "https://api.test/3" });
    const col = makeCollection("核心", [
      makeRequestItem(req1),
      makeRequestItem(req2),
      makeRequestItem(req3),
    ]);
    const env = makeEnvironment("开发", []);
    const backend = new MemoryBackend({ collections: [col], environments: [env] });

    const { unmount } = await renderApp(backend);

    // Open 3 requests.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+接口一$/ }));
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+接口二$/ }));
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+接口三$/ }));

    const titles = () =>
      screen.getAllByTestId("workbench-tab").map((el) => el.textContent?.trim() ?? "");
    expect(titles().map((t) => t.replace("GET", ""))).toEqual(["接口一", "接口二", "接口三"]);

    // Drag 接口三 before 接口一 -> [接口三, 接口一, 接口二].
    const tabsBeforeDrag = screen.getAllByTestId("workbench-tab");
    fireEvent.dragStart(tabsBeforeDrag[2]);
    fireEvent.dragOver(tabsBeforeDrag[0], { clientX: 0 });
    fireEvent.drop(tabsBeforeDrag[0], { clientX: 0 });
    expect(titles().map((t) => t.replace("GET", ""))).toEqual(["接口三", "接口一", "接口二"]);

    // Pin 接口一 -> pinned moves to left: [接口一(pinned), 接口三, 接口二].
    fireEvent.contextMenu(screen.getAllByTestId("workbench-tab")[1]);
    fireEvent.click(screen.getByRole("menuitem", { name: "固定标签" }));
    const afterPin = screen.getAllByTestId("workbench-tab");
    expect(afterPin[0]).toHaveAttribute("data-pinned", "true");
    expect(afterPin[0]).toHaveTextContent("接口一");
    expect(within(afterPin[0]).getByTestId("tab-pinned-icon")).toBeInTheDocument();

    // Activate 接口二 so active tab is persisted as 接口二.
    fireEvent.click(within(afterPin[2]).getByRole("tab"));
    expect(screen.getByLabelText("请求名称")).toHaveValue("接口二");

    // Verify session saved in backend appPrefs.
    await waitFor(() => {
      const saved = backend.appPrefs.workspace_sessions?.[backend.dataDir];
      expect(saved?.open_tabs.map((t) => `${t.entity_id}:${t.pinned}`)).toEqual([
        `${req1.id}:true`,
        `${req3.id}:false`,
        `${req2.id}:false`,
      ]);
      expect(saved?.active_tab_key).toBe(`request:${req2.id}`);
    });

    // Simulate restart -> order, pinned flag, and active tab all restore!
    unmount();
    const { unmount: unmount2 } = await renderApp(backend);
    const restoredTabs = screen.getAllByTestId("workbench-tab");
    expect(restoredTabs).toHaveLength(3);
    expect(restoredTabs[0]).toHaveTextContent("接口一");
    expect(restoredTabs[0]).toHaveAttribute("data-pinned", "true");
    expect(restoredTabs[1]).toHaveTextContent("接口三");
    expect(restoredTabs[2]).toHaveTextContent("接口二");
    expect(screen.getByLabelText("请求名称")).toHaveValue("接口二");

    // Right-click 接口二 -> "关闭其他" must NOT close pinned 接口一!
    fireEvent.contextMenu(restoredTabs[2]);
    fireEvent.click(screen.getByRole("menuitem", { name: "关闭其他" }));
    const afterCloseOthers = screen.getAllByTestId("workbench-tab");
    expect(afterCloseOthers).toHaveLength(2);
    expect(afterCloseOthers[0]).toHaveTextContent("接口一");
    expect(afterCloseOthers[1]).toHaveTextContent("接口二");

    // Duplicate 接口二 via context menu -> creates independent draft copy.
    fireEvent.contextMenu(afterCloseOthers[1]);
    fireEvent.click(screen.getByRole("menuitem", { name: "复制标签" }));
    expect(screen.getAllByTestId("workbench-tab")).toHaveLength(3);
    expect(screen.getByLabelText("请求名称")).toHaveValue("接口二 副本");

    // Delete req2 on disk before next restart -> gracefully skipped on restore!
    await backend.deleteRequest(col.id, req2.id);
    unmount2();
    await renderApp(backend);
    const afterDeleteRestore = screen.getAllByTestId("workbench-tab");
    expect(afterDeleteRestore).toHaveLength(1);
    expect(afterDeleteRestore[0]).toHaveTextContent("接口一");
    expect(afterDeleteRestore[0]).toHaveAttribute("data-pinned", "true");
  });
});

describe("T4 侧栏集合树快捷新建、历史日期分组与弹窗保存为集合请求", () => {
  it("集合树包含缩进引导容器与悬停快捷 + 新建请求按钮", async () => {
    const folder = makeFolder("认证", []);
    const col = makeCollection("平台 API", [folder]);
    const backend = new MemoryBackend({ collections: [col] });
    await renderApp(backend);

    expect(document.querySelector(".tree-children")).toBeTruthy();

    // Quick + button on folder creates request directly inside that folder.
    fireEvent.click(screen.getByRole("button", { name: "快捷在 认证 新建请求" }));
    fireEvent.change(screen.getByLabelText("名称输入"), { target: { value: "刷新令牌" } });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));

    expect(await screen.findByRole("button", { name: /^GET\s+刷新令牌$/ })).toBeInTheDocument();
    const updatedFolder = backend.collections[0].items[0] as { items: Array<{ name: string }> };
    expect(updatedFolder.items.some((item) => item.name === "刷新令牌")).toBe(true);
  });

  it("历史列表按今天/昨天/7天内/更早分组，并支持通过 SaveRequestModal 保存到指定集合与文件夹", async () => {
    const now = new Date();
    const todayMs = new Date(now.getFullYear(), now.getMonth(), now.getDate(), 10, 0).getTime();
    const yesterdayMs = todayMs - 24 * 60 * 60 * 1000;
    const threeDaysAgoMs = todayMs - 3 * 24 * 60 * 60 * 1000;
    const twentyDaysAgoMs = todayMs - 20 * 24 * 60 * 60 * 1000;

    // Pure function check
    const hToday = makeHistoryEntry({
      sent_at_ms: todayMs,
      request_path: "今天请求",
      status_code: 200,
      duration_ms: 34,
      request: makeRequest({ name: "今天请求", method: "POST", url: "https://api.test/today" }),
    });
    const hYesterday = makeHistoryEntry({
      sent_at_ms: yesterdayMs,
      request_path: "昨天请求",
      status_code: 201,
    });
    const hWeek = makeHistoryEntry({
      sent_at_ms: threeDaysAgoMs,
      request_path: "三天前请求",
      status_code: 204,
    });
    const hOlder = makeHistoryEntry({
      sent_at_ms: twentyDaysAgoMs,
      request_path: "更早请求",
      status_code: 500,
    });

    const groups = groupHistoryByDate([hToday, hYesterday, hWeek, hOlder], todayMs + 60_000);
    expect(groups.map((g) => g.label)).toEqual(["今天", "昨天", "7 天内", "更早"]);

    const subFolder = makeFolder("订单模块", []);
    const col = makeCollection("电商服务", [subFolder]);
    const backend = new MemoryBackend({
      collections: [col],
      history: [hToday, hYesterday, hWeek, hOlder],
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("tab", { name: "历史" }));
    expect(screen.getByTestId("history-group-today")).toHaveTextContent("今天");
    expect(screen.getByTestId("history-group-yesterday")).toHaveTextContent("昨天");
    expect(screen.getByTestId("history-group-week")).toHaveTextContent("7 天内");
    expect(screen.getByTestId("history-group-older")).toHaveTextContent("更早");

    // Save the "今天" history entry into 电商服务 / 订单模块 via SaveRequestModal!
    const todaySection = screen.getByTestId("history-group-today");
    fireEvent.click(within(todaySection).getByRole("button", { name: "保存为集合请求" }));

    const dialog = screen.getByRole("dialog", { name: "保存历史记录为集合请求" });
    fireEvent.change(within(dialog).getByLabelText("保存请求名称"), {
      target: { value: "已归档请求" },
    });
    fireEvent.click(within(dialog).getByRole("combobox", { name: "目标保存文件夹" }));
    fireEvent.click(screen.getByRole("option", { name: /订单模块/ }));
    fireEvent.click(within(dialog).getByRole("button", { name: "确认保存" }));

    await waitFor(() => {
      const targetFolder = backend.collections[0].items[0] as {
        items: Array<{ name: string; method: string; url: string }>;
      };
      expect(targetFolder.items).toHaveLength(1);
      expect(targetFolder.items[0]).toMatchObject({
        name: "已归档请求",
        method: "POST",
        url: "https://api.test/today",
      });
    });

    // Floating ToastHost confirms save.
    expect(screen.getByTestId("app-notice")).toHaveTextContent("已保存请求「已归档请求」");
  });

  it("SaveRequestModal 支持在无集合时内联新建集合并完成保存，状态栏准确反映 WebDAV 冲突/已同步状态", async () => {
    const hToday = makeHistoryEntry({
      sent_at_ms: Date.now(),
      request_path: "快速测试",
      status_code: 200,
      request: makeRequest({ name: "快速测试", method: "GET", url: "https://api.test/quick" }),
    });
    const backend = new MemoryBackend({ collections: [], history: [hToday] });
    backend.webdavConfig.enabled = true;
    backend.webdavConfig.remote_url = "https://dav.example.test/remote";
    backend.webdavPendingConflicts = [
      {
        key: "collection:c1",
        entity_kind: "collection",
        id: "c1",
        name: "主集合",
        conflict_kind: "modify_modify",
        local_summary: "local",
        remote_summary: "remote",
      },
    ];

    await renderApp(backend);

    // StatusBar reflects WebDAV conflict count.
    await waitFor(() => {
      expect(screen.getByTestId("statusbar-sync")).toHaveTextContent("同步冲突 (1)");
    });

    // Save history entry into a brand-new collection created inline inside SaveRequestModal.
    fireEvent.click(screen.getByRole("tab", { name: "历史" }));
    fireEvent.click(screen.getByRole("button", { name: "保存为集合请求" }));
    const dialog = screen.getByRole("dialog", { name: "保存历史记录为集合请求" });
    fireEvent.change(within(dialog).getByLabelText("保存请求名称"), {
      target: { value: "首个接口" },
    });
    fireEvent.change(within(dialog).getByLabelText("新建集合名称"), {
      target: { value: "全新集合" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "确认保存" }));

    await waitFor(() => {
      expect(backend.collections).toHaveLength(1);
      expect(backend.collections[0].name).toBe("全新集合");
      expect(backend.collections[0].items).toHaveLength(1);
      expect(backend.collections[0].items[0].name).toBe("首个接口");
    });
  });

  it("SaveRequestModal 在已有集合时切到新建集合需填写新名称，直接提交会创建新集合并保存到新集合根目录（不落入旧集合/旧文件夹）", async () => {
    const existingFolder = makeFolder("旧目录", []);
    const existingCol = makeCollection("旧集合", [existingFolder]);
    const hToday = makeHistoryEntry({
      sent_at_ms: Date.now(),
      request_path: "历史接口",
      status_code: 200,
      request: makeRequest({ name: "历史接口", method: "POST", url: "https://api.test/users" }),
    });
    const backend = new MemoryBackend({ collections: [existingCol], history: [hToday] });
    await renderApp(backend);

    // Also verify StatusBar theme PopoverMenu closes on realistic mousedown -> click re-click.
    const themeTrigger = screen.getByTestId("theme-preset-trigger");
    fireEvent.mouseDown(themeTrigger);
    fireEvent.click(themeTrigger);
    expect(screen.getByRole("menu", { name: "配色主题方案" })).toBeInTheDocument();
    fireEvent.mouseDown(themeTrigger);
    fireEvent.click(themeTrigger);
    expect(screen.queryByRole("menu", { name: "配色主题方案" })).not.toBeInTheDocument();

    // Open SaveRequestModal from history while existingCol already exists.
    fireEvent.click(screen.getByRole("tab", { name: "历史" }));
    fireEvent.click(screen.getByRole("button", { name: "保存为集合请求" }));
    const dialog = screen.getByRole("dialog", { name: "保存历史记录为集合请求" });

    // Select an existing folder first to ensure switching to "新建集合" will not reuse stale folderId.
    fireEvent.click(within(dialog).getByRole("combobox", { name: "目标保存文件夹" }));
    fireEvent.click(screen.getByRole("option", { name: /旧目录/ }));

    // Switch to "新建集合". Empty name must disable submit even though existingCol was selected.
    fireEvent.click(within(dialog).getByRole("button", { name: "新建集合" }));
    const submitBtn = within(dialog).getByRole("button", { name: "确认保存" });
    expect(submitBtn).toBeDisabled();

    // Fill new collection name and submit directly without clicking "创建并选中".
    fireEvent.change(within(dialog).getByLabelText("保存请求名称"), {
      target: { value: "创建用户" },
    });
    fireEvent.change(within(dialog).getByLabelText("新建集合名称"), {
      target: { value: "用户服务" },
    });
    expect(submitBtn).not.toBeDisabled();
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(backend.collections).toHaveLength(2);
      const createdCol = backend.collections.find((c) => c.name === "用户服务");
      expect(createdCol).toBeDefined();
      expect(createdCol!.items).toHaveLength(1);
      expect(createdCol!.items[0]).toMatchObject({
        type: "request",
        name: "创建用户",
        method: "POST",
        url: "https://api.test/users",
      });
    });

    // Existing collection and its folder remain completely untouched.
    const untouchedCol = backend.collections.find((c) => c.id === existingCol.id)!;
    expect(untouchedCol.items).toHaveLength(1);
    const untouchedFolder = untouchedCol.items[0] as { items: unknown[] };
    expect(untouchedFolder.items).toHaveLength(0);
  });
});
