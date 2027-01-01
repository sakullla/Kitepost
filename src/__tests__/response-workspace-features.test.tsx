import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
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
import type { DataDirInfo, RunProgress, RunResultDto } from "../types";

async function renderApp(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
}

function chooseOption(
  container: HTMLElement | typeof screen,
  comboboxLabel: string,
  optionLabel: string | RegExp,
) {
  const scope = container === screen ? screen : within(container as HTMLElement);
  fireEvent.click(scope.getByRole("combobox", { name: comboboxLabel }));
  const listbox = scope.getByRole("listbox", { name: comboboxLabel });
  fireEvent.click(within(listbox).getByRole("option", { name: optionLabel }));
}

function mockClipboard() {
  const writeText = vi.fn().mockResolvedValue(undefined);
  const original = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  return {
    writeText,
    restore: () => {
      if (original) Object.defineProperty(navigator, "clipboard", original);
      else Reflect.deleteProperty(navigator, "clipboard");
    },
  };
}

describe("R7 响应区 6 标签页、CodeMirror 只读、富媒体预览、2 MiB 大响应保护与二进制下载", () => {
  it("展示顶部摘要栏与 6 Tab（正文/响应头/Cookie/断言/脚本与错误/请求详情），支持换行持久化和全屏", async () => {
    const req = makeRequest({ name: "详情接口", method: "GET", url: "https://selfsigned.local/info" });
    const col = makeCollection("Demo", [makeRequestItem(req)]);
    const backend = new MemoryBackend({ collections: [col] });
    const clipboard = mockClipboard();

    vi.spyOn(backend, "sendRequest").mockResolvedValueOnce({
      request_seq: 1,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        path: "Demo / 详情接口",
        status: "failed",
        http_status: 200,
        sent_request: {
          method: "GET",
          url: "https://selfsigned.local/final",
          headers: [
            ["Authorization", "***REDACTED***"],
            ["X-Trace", "trace-1"],
          ],
          tls_verification_skipped: true,
          follow_redirects: true,
        },
        response: makeResponse({
          response_id: "resp-6tab",
          status: 200,
          status_text: "OK",
          headers: [
            ["content-type", "application/json"],
            ["x-custom", "first"],
            ["x-custom", "second"],
          ],
          content_type: "application/json",
          body_text: '{"ok":true,"count":3}',
          body_len: 2048,
          body_json: { ok: true, count: 3 },
          cookies: [
            {
              name: "sid",
              value: "super-secret-sid",
              domain: "selfsigned.local",
              path: "/",
              expires: "Wed, 21 Oct 2027 07:28:00 GMT",
              http_only: true,
              secure: true,
              same_site: "Lax",
            },
          ],
          url: "https://selfsigned.local/final",
          duration_ms: 42,
        }),
        assertions: [
          { name: "状态码为 200", passed: true },
          { name: "count 为 5", passed: false, message: "期望 5 实际 3", diff: "$.count: 5 !== 3" },
        ],
        script_errors: [
          {
            kind: "exception",
            message: "ReferenceError: x is not defined",
            path: "Demo / 详情接口",
            stage: "post_response",
            call: null,
            script_index: 0,
          },
        ],
      }),
    });

    try {
      await renderApp(backend);
      fireEvent.click(screen.getByRole("button", { name: /^GET\s+详情接口$/ }));
      fireEvent.click(screen.getByRole("button", { name: "发送" }));

      // Summary bar: semantic status class, readable size, TLS skipped badge
      const statusPill = await screen.findByTestId("response-status");
      expect(statusPill).toHaveClass("status-2xx");
      expect(screen.getByTestId("response-size")).toHaveTextContent("2.0 KB");
      expect(screen.getByTestId("tls-skipped-warning")).toHaveTextContent("已跳过 TLS 校验");

      // Body tab uses CodeMirror 6 with json language & wrap toggle persists to appPrefs
      const editor = await screen.findByTestId("response-body-editor");
      expect(editor).toHaveAttribute("data-language", "json");
      await waitFor(() => {
        expect(editor.querySelector(".cm-editor")).toBeTruthy();
        expect(editor.querySelector(".cm-foldGutter")).toBeTruthy();
      });

      const wrapBtn = screen.getByRole("button", { name: "自动换行" });
      expect(wrapBtn).toHaveAttribute("aria-pressed", "true");
      fireEvent.click(wrapBtn);
      await waitFor(() => {
        expect(backend.appPrefs.ui.response_wrap).toBe(false);
      });

      // Fullscreen toggle + Escape exits fullscreen
      fireEvent.click(screen.getByRole("button", { name: "全屏查看" }));
      expect(screen.getByTestId("response-panel")).toHaveClass("expanded");
      fireEvent.keyDown(window, { key: "Escape" });
      expect(screen.getByTestId("response-panel")).not.toHaveClass("expanded");

      // Headers tab: duplicate keys + filter + copy row
      fireEvent.click(screen.getByRole("tab", { name: /响应头/ }));
      const headersTable = screen.getByTestId("response-headers-table");
      expect(headersTable).toHaveTextContent("first");
      expect(headersTable).toHaveTextContent("second");
      fireEvent.change(screen.getByLabelText("过滤响应头"), { target: { value: "second" } });
      expect(headersTable).not.toHaveTextContent("first");
      expect(headersTable).toHaveTextContent("second");
      fireEvent.click(screen.getByRole("button", { name: "复制响应头 x-custom" }));
      expect(clipboard.writeText).toHaveBeenCalledWith("x-custom: second");

      // Cookie tab: structured attributes & value masked by default with explicit reveal
      fireEvent.click(screen.getByRole("tab", { name: /Cookie/ }));
      const cookiesTable = screen.getByTestId("response-cookies-table");
      expect(cookiesTable).toHaveTextContent("sid");
      expect(cookiesTable).toHaveTextContent("selfsigned.local");
      expect(cookiesTable).toHaveTextContent("HttpOnly");
      expect(cookiesTable).toHaveTextContent("Secure");
      expect(cookiesTable).toHaveTextContent("SameSite=Lax");
      expect(cookiesTable).not.toHaveTextContent("super-secret-sid");
      fireEvent.click(screen.getByRole("button", { name: "显示 Cookie sid 值" }));
      expect(cookiesTable).toHaveTextContent("super-secret-sid");

      // Assertions tab: filter all vs failed only
      fireEvent.click(screen.getByRole("tab", { name: /断言/ }));
      expect(screen.getAllByTestId("assertion-item")).toHaveLength(2);
      fireEvent.click(screen.getByRole("button", { name: /仅失败/ }));
      const failedOnly = screen.getAllByTestId("assertion-item");
      expect(failedOnly).toHaveLength(1);
      expect(failedOnly[0]).toHaveTextContent("count 为 5");

      // Diagnostics tab
      fireEvent.click(screen.getByRole("tab", { name: /脚本与错误/ }));
      expect(screen.getByTestId("script-error-item")).toHaveTextContent("ReferenceError: x is not defined");

      // Sent request details tab: redacted headers, final URL, TLS warning
      fireEvent.click(screen.getByRole("tab", { name: /请求详情/ }));
      const details = screen.getByTestId("sent-request-details");
      expect(details).toHaveTextContent("https://selfsigned.local/final");
      expect(details).toHaveTextContent("***REDACTED***");
      expect(details).toHaveTextContent("X-Trace");
      expect(details).toHaveTextContent("已跳过 TLS 证书校验");
    } finally {
      clipboard.restore();
    }
  });

  it("支持图片预览、沙箱 HTML 预览、2 MiB 大响应截断按需加载与二进制原始字节保存", async () => {
    const req = makeRequest({ name: "媒体测试", url: "http://127.0.0.1/media" });
    const col = makeCollection("Demo", [makeRequestItem(req)]);
    const backend = new MemoryBackend({ collections: [col] });
    backend.saveFilePath = "/tmp/downloaded.png";
    const sendSpy = vi.spyOn(backend, "sendRequest");

    // 1. PNG image response with data URL + save to file
    backend.responseBodies.set("resp-img", "PNG-RAW-BYTES");
    sendSpy.mockResolvedValueOnce({
      request_seq: 1,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        response: makeResponse({
          response_id: "resp-img",
          content_type: "image/png",
          body_text: "",
          body_len: 128,
          body_is_utf8: false,
          body_json: undefined,
          image_data_url: "data:image/png;base64,iVBORw0KGgo=",
          url: "http://127.0.0.1/logo.png",
        }),
      }),
    });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+媒体测试$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));

    const imgPreview = await screen.findByTestId("response-image-preview");
    const img = within(imgPreview).getByRole("img", { name: "响应图片预览" });
    expect(img).toHaveAttribute("src", "data:image/png;base64,iVBORw0KGgo=");

    fireEvent.click(screen.getByRole("button", { name: "保存为文件" }));
    await waitFor(() => {
      expect(backend.callsFor("saveResponseBody")).toHaveLength(1);
    });
    expect(backend.savedResponseFiles[0]).toMatchObject({
      responseId: "resp-img",
      path: "/tmp/downloaded.png",
      content: "PNG-RAW-BYTES",
    });

    // 2. HTML response sandboxed preview (strict empty sandbox attribute)
    sendSpy.mockResolvedValueOnce({
      request_seq: 2,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        response: makeResponse({
          response_id: "resp-html",
          content_type: "text/html; charset=utf-8",
          body_text: "<h1>Hello</h1><script>alert(1)</script>",
          body_len: 39,
          body_is_utf8: true,
          body_json: undefined,
          url: "http://127.0.0.1/page.html",
        }),
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-body");
    fireEvent.click(screen.getByRole("button", { name: "预览" }));
    const htmlPreview = await screen.findByTestId("response-html-preview");
    const iframe = htmlPreview.querySelector("iframe");
    expect(iframe).toBeTruthy();
    expect(iframe?.getAttribute("sandbox")).toBe("");

    // 3. Large truncated response (> 2 MiB) -> loads full text on demand
    backend.responseBodies.set("resp-big", "FULL_LARGE_TEXT_CONTENT_END");
    sendSpy.mockResolvedValueOnce({
      request_seq: 3,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        response: makeResponse({
          response_id: "resp-big",
          content_type: "text/plain",
          body_text: "TRUNCATED_PREVIEW...",
          body_len: 3 * 1024 * 1024,
          body_is_utf8: true,
          body_truncated: true,
          body_json: undefined,
          url: "http://127.0.0.1/large.txt",
        }),
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    const truncatedBanner = await screen.findByTestId("response-truncated-banner");
    expect(truncatedBanner).toHaveTextContent("3.00 MB");
    expect(screen.getByTestId("response-body")).toHaveTextContent("TRUNCATED_PREVIEW...");

    fireEvent.click(screen.getByRole("button", { name: "查看完整文本" }));
    await waitFor(() => {
      expect(backend.callsFor("getResponseFullText")[0]?.args[0]).toBe("resp-big");
      expect(screen.getByTestId("response-body")).toHaveTextContent("FULL_LARGE_TEXT_CONTENT_END");
    });
    expect(screen.queryByTestId("response-truncated-banner")).not.toBeInTheDocument();
  });
});

describe("R8 集合树拖拽、右键菜单、展开折叠、方法与历史状态筛选", () => {
  it("支持同集合拖拽移入文件夹与同级排序，禁止父文件夹拖入子文件夹与跨集合拖拽", async () => {
    const reqA = makeRequest({ name: "请求A", method: "GET", url: "/a" });
    const reqB = makeRequest({ name: "请求B", method: "POST", url: "/b" });
    const childFolder = makeFolder("子目录", []);
    const parentFolder = makeFolder("父目录", [childFolder]);
    const col1 = makeCollection("集合一", [
      makeRequestItem(reqA),
      makeRequestItem(reqB),
      parentFolder,
    ]);
    const otherReq = makeRequest({ name: "外部请求", method: "DELETE", url: "/other" });
    const col2 = makeCollection("集合二", [makeRequestItem(otherReq)]);
    const backend = new MemoryBackend({ collections: [col1, col2] });

    await renderApp(backend);

    // 1. Attempt dragging parentFolder into its own childFolder -> must be rejected!
    const parentRow = screen.getByTestId(`tree-row-folder-${parentFolder.id}`);
    const childRow = screen.getByTestId(`tree-row-folder-${childFolder.id}`);
    fireEvent.dragStart(parentRow);
    fireEvent.dragOver(childRow);
    fireEvent.drop(childRow);
    expect(backend.callsFor("moveItem")).toHaveLength(0);

    // 2. Attempt dragging reqA across collections onto col2 -> rejected!
    const reqARow = screen.getByTestId(`tree-row-request-${reqA.id}`);
    const col2Row = screen.getByTestId(`tree-row-collection-${col2.id}`);
    fireEvent.dragStart(reqARow);
    fireEvent.dragOver(col2Row);
    fireEvent.drop(col2Row);
    expect(backend.callsFor("moveItem")).toHaveLength(0);

    // 3. Reorder reqB before reqA (same parent, index 1 -> 0)
    const reqBRow = screen.getByTestId(`tree-row-request-${reqB.id}`);
    fireEvent.dragStart(reqBRow);
    fireEvent.dragOver(reqARow, { clientY: 0 });
    fireEvent.drop(reqARow, { clientY: 0 });
    await waitFor(() => {
      expect(backend.callsFor("moveItem")).toHaveLength(1);
    });
    expect(backend.callsFor("moveItem")[0].args[0]).toMatchObject({
      collection_id: col1.id,
      item_id: reqB.id,
      target_folder_id: null,
      target_index: 0,
    });

    // 4. Drag reqA into parentFolder
    const reqARowAfter = screen.getByTestId(`tree-row-request-${reqA.id}`);
    const parentRowAfter = screen.getByTestId(`tree-row-folder-${parentFolder.id}`);
    fireEvent.dragStart(reqARowAfter);
    fireEvent.dragOver(parentRowAfter);
    fireEvent.drop(parentRowAfter);
    await waitFor(() => {
      expect(backend.callsFor("moveItem")).toHaveLength(2);
    });
    expect(backend.callsFor("moveItem")[1].args[0]).toMatchObject({
      collection_id: col1.id,
      item_id: reqA.id,
      target_folder_id: parentFolder.id,
    });

    // 5. Expand all / Collapse all + HTTP method filter
    fireEvent.click(screen.getByRole("button", { name: "全部折叠" }));
    expect(screen.queryByRole("button", { name: /^POST\s+请求B$/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "全部展开" }));
    expect(screen.getByRole("button", { name: /^POST\s+请求B$/ })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("combobox", { name: "按 HTTP 方法筛选" }));
    fireEvent.click(screen.getByRole("option", { name: "POST" }));
    expect(screen.getByRole("button", { name: /^POST\s+请求B$/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^DELETE\s+外部请求$/ })).not.toBeInTheDocument();
  });

  it("右键集合/文件夹可直接触发批量运行；历史支持按状态码区间筛选", async () => {
    const req = makeRequest({ name: "登录", method: "POST", url: "/login" });
    const folder = makeFolder("认证", [makeRequestItem(req)]);
    const col = makeCollection("Demo", [folder]);
    const backend = new MemoryBackend({
      collections: [col],
      history: [
        makeHistoryEntry({ sent_at_ms: 3000, request_path: "成功项", status_code: 201 }),
        makeHistoryEntry({ sent_at_ms: 2000, request_path: "客户端错误", status_code: 404 }),
        makeHistoryEntry({ sent_at_ms: 1000, request_path: "服务端错误", status_code: 502 }),
      ],
    });
    const startSpy = vi.spyOn(backend, "startRun").mockResolvedValue({ run_id: "run-ctx", total: 1 });

    await renderApp(backend);

    // Right-click folder -> 运行此文件夹 opens drawer & calls startRun with folder path
    fireEvent.contextMenu(screen.getByTestId(`tree-row-folder-${folder.id}`));
    const menu = screen.getByRole("menu", { name: "文件夹操作" });
    fireEvent.click(within(menu).getByRole("menuitem", { name: "运行此文件夹" }));

    expect(screen.getByTestId("run-drawer")).not.toHaveAttribute("hidden");
    await waitFor(() => {
      expect(startSpy).toHaveBeenCalledTimes(1);
    });
    expect(startSpy.mock.calls[0][0]).toMatchObject({
      collection_id: col.id,
      folder: "认证",
    });

    // History status range filter
    fireEvent.click(screen.getByRole("tab", { name: "历史" }));
    const filterGroup = screen.getByRole("group", { name: "按状态码筛选历史" });
    fireEvent.click(within(filterGroup).getByRole("button", { name: "4xx" }));
    expect(screen.getByText("客户端错误")).toBeInTheDocument();
    expect(screen.queryByText("成功项")).not.toBeInTheDocument();
    expect(screen.queryByText("服务端错误")).not.toBeInTheDocument();

    fireEvent.click(within(filterGroup).getByRole("button", { name: "失败" }));
    expect(screen.getByText("客户端错误")).toBeInTheDocument();
    expect(screen.getByText("服务端错误")).toBeInTheDocument();
    expect(screen.queryByText("成功项")).not.toBeInTheDocument();
  });
});

describe("R8/R9/R10 设置面板、多本地工作区切换与诊断日志", () => {
  it("保存工作区超时/重定向/TLS/代理/Cookie 设置并查看脱敏诊断日志", async () => {
    const backend = new MemoryBackend({
      logs: [
        { timestamp_ms: 1000, level: "info", message: "发送请求 GET http://127.0.0.1/ok" },
        { timestamp_ms: 2000, level: "error", message: "代理认证失败 user:***REDACTED***" },
      ],
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: "工作区设置" }));
    const dialog = screen.getByRole("dialog", { name: "工作区设置与外观偏好" });

    fireEvent.change(within(dialog).getByLabelText("默认请求超时（毫秒）"), {
      target: { value: "1500" },
    });
    fireEvent.click(within(dialog).getByLabelText("默认自动跟随重定向"));
    fireEvent.click(within(dialog).getByLabelText("默认启用严格 TLS 证书校验"));
    expect(within(dialog).getByTestId("settings-tls-warning")).toBeInTheDocument();

    chooseOption(dialog, "代理模式", /自定义代理/);
    fireEvent.change(within(dialog).getByLabelText("代理地址"), {
      target: { value: "socks5://127.0.0.1:1080" },
    });
    fireEvent.change(within(dialog).getByLabelText("代理用户名"), { target: { value: "alice" } });
    fireEvent.change(within(dialog).getByLabelText("代理密码"), { target: { value: "proxy-pass" } });
    expect(within(dialog).getByLabelText("代理密码")).toHaveAttribute("type", "password");
    fireEvent.click(within(dialog).getByRole("button", { name: "显示代理密码" }));
    expect(within(dialog).getByLabelText("代理密码")).toHaveAttribute("type", "text");

    fireEvent.click(within(dialog).getByLabelText("将 Cookie 持久化到本地 cookies.json"));
    fireEvent.click(within(dialog).getByRole("button", { name: "保存工作区设置" }));

    await waitFor(() => {
      expect(backend.callsFor("saveSettings")).toHaveLength(1);
    });
    expect(backend.settings).toMatchObject({
      default_timeout_ms: 1500,
      follow_redirects: false,
      verify_tls: false,
      persist_cookies: true,
      proxy: {
        mode: "custom",
        url: "socks5://127.0.0.1:1080",
        username: "alice",
        password: "proxy-pass",
      },
    });

    // Diagnostic logs tab
    fireEvent.click(within(dialog).getByRole("tab", { name: "诊断日志" }));
    const logList = await within(dialog).findByTestId("diagnostic-log-list");
    expect(logList).toHaveTextContent("***REDACTED***");
    chooseOption(dialog, "日志级别筛选", "ERROR");
    expect(logList).toHaveTextContent("代理认证失败");
    expect(logList).not.toHaveTextContent("发送请求 GET");
  });

  it("多工作区切换在脏标签时确认、损坏目录失败不改动现状、成功切换并可切回默认工作区", async () => {
    const defaultReq = makeRequest({ name: "默认请求", url: "/default" });
    const projectReq = makeRequest({ name: "项目请求", url: "/project" });
    const backend = new MemoryBackend({
      collections: [makeCollection("默认集合", [makeRequestItem(defaultReq)])],
    });
    backend.workspaces.set("/repo/api-workspace", {
      collections: [makeCollection("项目集合", [makeRequestItem(projectReq)])],
      environments: [],
      settings: {},
      history: [],
      cookies: [],
      warnings: [],
    });

    await renderApp(backend);

    // Open and edit defaultReq to create a dirty tab.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+默认请求$/ }));
    fireEvent.change(screen.getByLabelText("请求 URL"), { target: { value: "/default-dirty" } });

    // Click top workspace indicator -> opens Settings directly on workspace tab.
    fireEvent.click(screen.getByRole("button", { name: "切换本地工作区" }));
    const dialog = screen.getByRole("dialog", { name: "工作区设置与外观偏好" });
    expect(within(dialog).getByTestId("workspace-data-dir")).toHaveTextContent("/data/kitepost");

    // Open in file manager
    fireEvent.click(within(dialog).getByRole("button", { name: "在文件管理器中打开" }));
    await waitFor(() => {
      expect(backend.callsFor("openDataDir")).toHaveLength(1);
    });

    // Attempt switching to a folder with dirty tab -> cancel preserves dirty tab!
    backend.folderPath = "/repo/api-workspace";
    fireEvent.click(within(dialog).getByRole("button", { name: "打开本地目录作为工作区" }));
    const confirmDialog = await screen.findByRole("dialog", { name: "切换工作区并放弃未保存的修改？" });
    fireEvent.click(within(confirmDialog).getByRole("button", { name: "取消" }));
    await waitFor(() => {
      expect(within(dialog).getByRole("button", { name: "打开本地目录作为工作区" })).toBeEnabled();
    });
    expect(backend.callsFor("switchWorkspace")).toHaveLength(0);
    expect(screen.getByLabelText("请求 URL")).toHaveValue("/default-dirty");

    // Corrupt target workspace fails atomically without altering current workspace or dirty tab!
    const switchSpy = vi.spyOn(backend, "switchWorkspace").mockRejectedValueOnce({
      kind: "corrupt_data",
      message: "集合 JSON 损坏",
      path: "/broken/collections/bad.json",
    });
    fireEvent.change(within(dialog).getByLabelText("工作区目录路径"), {
      target: { value: "/broken" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "切换工作区" }));
    const confirmDialog2 = await screen.findByRole("dialog", { name: "切换工作区并放弃未保存的修改？" });
    fireEvent.click(within(confirmDialog2).getByRole("button", { name: "放弃并切换" }));

    const switchErr = await within(dialog).findByTestId("workspace-switch-error");
    expect(switchErr).toHaveTextContent("集合 JSON 损坏");
    expect(switchErr).toHaveTextContent("/broken/collections/bad.json");
    expect(screen.getByLabelText("请求 URL")).toHaveValue("/default-dirty");
    expect(backend.dataDir).toBe("/data/kitepost");
    switchSpy.mockRestore();

    // Valid switch succeeds after confirming dirty tabs.
    fireEvent.click(within(dialog).getByRole("button", { name: "打开本地目录作为工作区" }));
    const confirmDialog3 = await screen.findByRole("dialog", { name: "切换工作区并放弃未保存的修改？" });
    fireEvent.click(within(confirmDialog3).getByRole("button", { name: "放弃并切换" }));

    await waitFor(() => {
      expect(within(dialog).getByTestId("workspace-data-dir")).toHaveTextContent("/repo/api-workspace");
    });
    expect(screen.getByRole("button", { name: /^GET\s+项目请求$/ })).toBeInTheDocument();
    expect(screen.queryByLabelText("请求 URL")).not.toBeInTheDocument();

    // Reset back to default workspace
    fireEvent.click(within(dialog).getByRole("button", { name: "切回默认工作区" }));
    await waitFor(() => {
      expect(within(dialog).getByTestId("workspace-data-dir")).toHaveTextContent("/data/kitepost");
    });
    expect(screen.getByRole("button", { name: /^GET\s+默认请求$/ })).toBeInTheDocument();
  });
});

describe("R11 Cookie 管理器、R12 OpenAPI 导入、R13 6 语言代码片段与 R8 批量运行报告导出", () => {
  it("Cookie 管理器支持按域分组、搜索、遮罩显隐、新建/编辑/删除与清空", async () => {
    const backend = new MemoryBackend({
      cookies: [
        {
          name: "sid",
          value: "secret-sid-value",
          domain: "api.local",
          host_only: true,
          path: "/",
          expires_at_ms: null,
          http_only: true,
          secure: false,
          same_site: "Lax",
        },
        {
          name: "prefs",
          value: "dark",
          domain: "other.local",
          host_only: true,
          path: "/",
          expires_at_ms: null,
          http_only: false,
          secure: false,
          same_site: null,
        },
      ],
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: "打开 Cookie 管理器" }));
    const dialog = await screen.findByRole("dialog", { name: "Cookie 管理器" });
    expect(await within(dialog).findAllByTestId("cookie-domain-group")).toHaveLength(2);
    // Masked by default
    expect(within(dialog).queryByText("secret-sid-value")).not.toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "显示 Cookie sid 值" }));
    expect(within(dialog).getByText("secret-sid-value")).toBeInTheDocument();

    // Create a new cookie
    fireEvent.click(within(dialog).getByRole("button", { name: "新建 Cookie" }));
    fireEvent.change(within(dialog).getByLabelText("Cookie 域名"), { target: { value: "api.local" } });
    fireEvent.change(within(dialog).getByLabelText("Cookie 名称"), { target: { value: "csrf" } });
    fireEvent.change(within(dialog).getByLabelText("Cookie 值"), { target: { value: "tok-123" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存 Cookie" }));
    expect(await within(dialog).findByText("csrf")).toBeInTheDocument();

    // Delete single cookie
    fireEvent.click(within(dialog).getByRole("button", { name: "删除 Cookie csrf" }));
    await waitFor(() => {
      expect(within(dialog).queryByText("csrf")).not.toBeInTheDocument();
    });

    // Clear single domain
    fireEvent.click(within(dialog).getByRole("button", { name: "清空域名 other.local 的 Cookie" }));
    await waitFor(() => {
      expect(within(dialog).queryByText("prefs")).not.toBeInTheDocument();
    });
    expect(within(dialog).getByText("sid")).toBeInTheDocument();

    // Clear all
    fireEvent.click(within(dialog).getByRole("button", { name: "清空全部 Cookie" }));
    expect(await within(dialog).findByTestId("cookie-empty")).toBeInTheDocument();
  });

  it("支持 OpenAPI 3.x / Swagger 2.0 文本与文件导入（Tag/路径分组与警告展示）", async () => {
    const backend = new MemoryBackend({});
    const importedCol = makeCollection("Petstore", [
      makeFolder("pets", [makeRequestItem(makeRequest({ name: "列出宠物", url: "{{baseUrl}}/pets" }))]),
    ]);
    backend.importOpenApiResult = {
      kind: "collection",
      collection: importedCol,
      warnings: [{ path: "components.securitySchemes.oauth", reason: "不支持 OAuth2 流程" }],
      saved: true,
    };

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "导入/导出" }));
    const dialog = screen.getByRole("dialog", { name: "导入导出" });

    fireEvent.click(within(dialog).getByRole("tab", { name: "OpenAPI / Swagger" }));
    chooseOption(dialog, "OpenAPI 分组方式", "按路径层级分组");
    fireEvent.change(within(dialog).getByLabelText("OpenAPI 文档文本"), {
      target: { value: "openapi: 3.0.3\ninfo:\n  title: Petstore\n  version: 1.0.0\npaths: {}" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "导入 OpenAPI 文本" }));

    expect(await within(dialog).findByTestId("import-success")).toHaveTextContent("集合「Petstore」");
    expect(within(dialog).getByTestId("import-warnings")).toHaveTextContent("不支持 OAuth2 流程");
    expect(backend.callsFor("importOpenApiText")[0]?.args[1]).toBe("path");

    // File import (give a distinct collection to avoid duplicate IDs in memoryBackend)
    backend.importOpenApiResult = {
      kind: "collection",
      collection: makeCollection("Petstore YAML", []),
      warnings: [],
      saved: true,
    };
    backend.openFilePath = "/tmp/openapi.yaml";
    fireEvent.click(within(dialog).getByRole("button", { name: "从文件导入 OpenAPI" }));
    await waitFor(() => {
      expect(backend.callsFor("importOpenApiFile")[0]?.args).toEqual(["/tmp/openapi.yaml", "path"]);
    });
  });

  it("代码片段弹窗支持 6 种语言实时切换、默认脱敏与显式明文安全警告", async () => {
    const req = makeRequest({ name: "创建用户", method: "POST", url: "{{baseUrl}}/users" });
    const col = makeCollection("Demo", [makeRequestItem(req)], {
      auth: { type: "bearer", token: "secret-token" },
    });
    const env = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://127.0.0.1:8787", enabled: true, secret: false },
    ]);
    const backend = new MemoryBackend({
      collections: [col],
      environments: [env],
      settings: { active_environment_id: env.id },
    });
    const snippetSpy = vi.spyOn(backend, "generateSnippet");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^POST\s+创建用户$/ }));
    fireEvent.click(screen.getByRole("button", { name: "代码片段" }));

    const dialog = await screen.findByRole("dialog", { name: "代码片段" });
    expect(within(dialog).getByTestId("code-snippet-output")).toHaveAttribute("data-language", "shell");

    const targets: Array<[string, string, string]> = [
      ["JavaScript (fetch)", "javascript", "fetch("],
      ["Python (requests)", "python", "requests.request("],
      ["Go (net/http)", "go", "http.NewRequest("],
      ["Rust (reqwest)", "rust", "reqwest::Method::POST"],
      ["HTTP (原始报文)", "http", "HTTP/1.1"],
    ];

    for (const [tabLabel, cmLang, expectedToken] of targets) {
      fireEvent.click(within(dialog).getByRole("tab", { name: tabLabel }));
      await waitFor(() => {
        const out = within(dialog).getByTestId("code-snippet-output");
        expect(out).toHaveAttribute("data-language", cmLang);
        expect(out.textContent).toContain(expectedToken);
        expect(out.textContent).toContain("redact=true");
      });
    }

    // Verify collection_id & environment_id were passed to backend
    expect(snippetSpy.mock.calls[0][0]).toMatchObject({
      collection_id: col.id,
      environment_id: env.id,
      redact_secrets: true,
    });

    // Enable include secrets -> shows explicit warning and regenerates with redact=false
    fireEvent.click(within(dialog).getByLabelText("cURL 包含敏感明文"));
    expect(within(dialog).getByTestId("snippet-secret-warning")).toBeInTheDocument();
    await waitFor(() => {
      expect(within(dialog).getByTestId("code-snippet-output").textContent).toContain("redact=false");
    });
  });

  it("批量运行支持按状态筛选、查看脱敏响应摘要及导出 JSON/文本报告", async () => {
    const col = makeCollection("Demo", [
      makeRequestItem(makeRequest({ name: "健康检查", url: "/health" })),
      makeRequestItem(makeRequest({ name: "失败接口", url: "/fail" })),
    ]);
    const backend = new MemoryBackend({ collections: [col] });
    backend.saveFilePath = "/tmp/run-report.json";
    const startSpy = vi.spyOn(backend, "startRun").mockResolvedValue({ run_id: "run-export", total: 2 });

    const runResult: RunResultDto = {
      run_id: "run-export",
      collection_id: col.id,
      collection_name: "Demo",
      started_at_ms: 1000,
      duration_ms: 55,
      stopped: false,
      summary: {
        total: 2,
        passed: 1,
        failed: 1,
        cancelled: 0,
        not_executed: 0,
        requests_sent: 2,
        assertions_total: 1,
        assertions_passed: 0,
        assertions_failed: 1,
        script_failures: 0,
      },
      requests: [
        makeResult({
          request_id: "r1",
          name: "健康检查",
          path: "Demo / 健康检查",
          status: "passed",
          http_status: 200,
          response: null,
          response_summary: {
            status: 200,
            status_text: "OK",
            content_type: "application/json",
            body_len: 16,
            body_preview: '{"status":"ok"}',
            body_truncated: false,
            url: "http://127.0.0.1/health",
            duration_ms: 12,
          },
        }),
        makeResult({
          request_id: "r2",
          name: "失败接口",
          path: "Demo / 失败接口",
          status: "failed",
          http_status: 500,
          response: null,
          response_summary: {
            status: 500,
            status_text: "Internal Server Error",
            content_type: "application/json",
            body_len: 28,
            body_preview: '{"token":"***REDACTED***"}',
            body_truncated: true,
            url: "http://127.0.0.1/fail",
            duration_ms: 33,
          },
        }),
      ],
      exit_code: 2,
      exit_reason: "存在失败请求",
      finished: true,
    };
    backend.runs.set("run-export", runResult);

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "批量运行" }));
    await waitFor(() => {
      expect(backend.listeners.get("run_finished")?.size ?? 0).toBeGreaterThan(0);
    });

    fireEvent.click(screen.getByRole("button", { name: "开始运行" }));
    await waitFor(() => {
      expect(startSpy).toHaveBeenCalledTimes(1);
    });

    const finishedProgress: RunProgress = {
      run_id: "run-export",
      total: 2,
      processed: 2,
      passed: 1,
      failed: 1,
      cancelled: 0,
      not_executed: 0,
      assertions_total: 1,
      assertions_passed: 0,
      assertions_failed: 1,
      script_failures: 0,
      finished: true,
    };
    await act(async () => {
      backend.emit("run_finished", {
        type: "run_finished",
        run_id: "run-export",
        progress: finishedProgress,
      });
    });

    await screen.findByTestId("run-result");
    expect(screen.getAllByTestId("run-request-item")).toHaveLength(2);

    // Filter failed only
    const filterGroup = screen.getByRole("group", { name: "按结果状态筛选" });
    fireEvent.click(within(filterGroup).getByRole("button", { name: /仅失败/ }));
    const failedItems = screen.getAllByTestId("run-request-item");
    expect(failedItems).toHaveLength(1);
    expect(failedItems[0]).toHaveTextContent("失败接口");

    // Click failed item -> inspect response summary
    fireEvent.click(failedItems[0]);
    const respSummary = await screen.findByTestId("run-response-summary");
    expect(respSummary).toHaveTextContent("500 Internal Server Error");
    expect(respSummary).toHaveTextContent("***REDACTED***");
    expect(respSummary).toHaveTextContent("响应摘要已截断");

    // Filter passed only
    fireEvent.click(within(filterGroup).getByRole("button", { name: /仅通过/ }));
    expect(screen.getAllByTestId("run-request-item")).toHaveLength(1);
    expect(screen.getAllByTestId("run-request-item")[0]).toHaveTextContent("健康检查");

    // Export JSON & Text reports
    fireEvent.click(screen.getByRole("button", { name: "导出 JSON 报告" }));
    await waitFor(() => {
      expect(backend.callsFor("exportRunReport")[0]?.args).toEqual(["run-export", "json"]);
      expect(backend.exportedFiles).toHaveLength(1);
    });
    expect(screen.getByTestId("run-export-status")).toHaveTextContent("已导出报告到");

    backend.saveFilePath = "/tmp/run-report.txt";
    fireEvent.click(screen.getByRole("button", { name: "导出文本报告" }));
    await waitFor(() => {
      expect(backend.callsFor("exportRunReport")[1]?.args).toEqual(["run-export", "text"]);
      expect(backend.exportedFiles).toHaveLength(2);
    });
  });

  it("回归：编辑 Cookie 变更主键（名称/域名/路径）时删除旧条目，仅修改大小写或值时不误删", async () => {
    const backend = new MemoryBackend({
      cookies: [
        {
          name: "sid",
          value: "old-val",
          domain: "api.local",
          host_only: true,
          path: "/",
          expires_at_ms: null,
          http_only: true,
          secure: false,
          same_site: "Lax",
        },
      ],
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: "打开 Cookie 管理器" }));
    const dialog = await screen.findByRole("dialog", { name: "Cookie 管理器" });
    expect(await within(dialog).findByText("sid")).toBeInTheDocument();

    // Edit cookie and change name, domain, and path -> old cookie must be removed.
    fireEvent.click(within(dialog).getByRole("button", { name: "编辑 Cookie sid" }));
    fireEvent.change(within(dialog).getByLabelText("Cookie 域名"), { target: { value: "auth.local" } });
    fireEvent.change(within(dialog).getByLabelText("Cookie 路径"), { target: { value: "/v1" } });
    fireEvent.change(within(dialog).getByLabelText("Cookie 名称"), { target: { value: "session_id" } });
    fireEvent.change(within(dialog).getByLabelText("Cookie 值"), { target: { value: "new-val" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存 Cookie" }));

    await waitFor(() => {
      expect(within(dialog).getByText("session_id")).toBeInTheDocument();
      expect(within(dialog).queryByText("sid")).not.toBeInTheDocument();
    });
    expect(backend.callsFor("deleteCookie")).toHaveLength(1);
    expect(backend.callsFor("deleteCookie")[0]?.args).toEqual(["api.local", "/", "sid"]);
    expect(backend.cookies).toHaveLength(1);
    expect(backend.cookies[0]).toMatchObject({
      domain: "auth.local",
      path: "/v1",
      name: "session_id",
      value: "new-val",
    });

    // Edit same cookie changing only domain casing & value -> must NOT call deleteCookie.
    fireEvent.click(within(dialog).getByRole("button", { name: "编辑 Cookie session_id" }));
    fireEvent.change(within(dialog).getByLabelText("Cookie 域名"), { target: { value: ".AUTH.LOCAL." } });
    fireEvent.change(within(dialog).getByLabelText("Cookie 值"), { target: { value: "updated-val" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存 Cookie" }));

    await waitFor(() => {
      expect(backend.cookies[0]?.value).toBe("updated-val");
    });
    expect(backend.callsFor("deleteCookie")).toHaveLength(1);
    expect(backend.cookies).toHaveLength(1);
  });

  it("回归：响应区存在内容时，在请求体与脚本 CodeMirror 编辑器按 Ctrl+F 不被响应搜索框抢占焦点", async () => {
    const req = makeRequest({
      name: "编辑器查找测试",
      method: "POST",
      url: "http://127.0.0.1:8787/search",
      body: { type: "raw", content_type: "application/json", text: '{"needle": 1}' },
      scripts: {
        events: [{ stage: "post_response", code: 'pm.test("ok", () => { pm.expect(1).to.eql(1); });' }],
      },
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^POST\s+编辑器查找测试$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    const responseSearch = await screen.findByLabelText("查找响应正文");
    const requestPane = document.querySelector(".request-pane") as HTMLElement;
    expect(requestPane).toBeTruthy();

    // 1. Focus inside Request Body CodeMirror editor -> Ctrl+F must NOT focus response search.
    fireEvent.click(within(requestPane).getByRole("tab", { name: /^请求体/ }));
    const bodyCmContent = await waitFor(() => {
      const el = requestPane.querySelector(".cm-editor .cm-content") as HTMLElement | null;
      expect(el).toBeTruthy();
      return el!;
    });
    bodyCmContent.focus();
    fireEvent.keyDown(bodyCmContent, { key: "f", ctrlKey: true, bubbles: true });
    expect(responseSearch).not.toHaveFocus();

    // 2. Switch to Scripts tab -> focus inside Scripts CodeMirror editor -> Ctrl+F must NOT focus response search.
    fireEvent.click(within(requestPane).getByRole("tab", { name: /^脚本/ }));
    const scriptCmContent = await waitFor(() => {
      const el = requestPane.querySelector(".cm-editor .cm-content") as HTMLElement | null;
      expect(el).toBeTruthy();
      return el!;
    });
    scriptCmContent.focus();
    fireEvent.keyDown(scriptCmContent, { key: "f", ctrlKey: true, bubbles: true });
    expect(responseSearch).not.toHaveFocus();

    // 3. Pressing Ctrl+F outside .request-pane .cm-editor still focuses response search.
    fireEvent.keyDown(window, { key: "f", ctrlKey: true });
    expect(responseSearch).toHaveFocus();
  });

  it("回归：切换本地工作区立即更新默认工作区状态（即使 getDataDir 延迟）并清空批量运行面板旧结果", async () => {
    const defaultReq = makeRequest({ id: "r-def", name: "默认接口", url: "/default" });
    const defaultCol = makeCollection("默认集合", [makeRequestItem(defaultReq)]);
    const projectCol = makeCollection("项目集合", [
      makeRequestItem(makeRequest({ id: "r-proj", name: "项目接口", url: "/project" })),
    ]);

    const backend = new MemoryBackend({ collections: [defaultCol] });
    backend.workspaces.set("/repo/api-workspace", {
      collections: [projectCol],
      environments: [],
      settings: {},
      history: [],
      cookies: [],
      warnings: [],
    });

    const runResult: RunResultDto = {
      run_id: "run-old-ws",
      collection_id: defaultCol.id,
      collection_name: defaultCol.name,
      environment_name: null,
      started_at_ms: 1700000000000,
      duration_ms: 100,
      stopped: false,
      summary: {
        total: 1,
        passed: 1,
        failed: 0,
        cancelled: 0,
        not_executed: 0,
        requests_sent: 1,
        assertions_total: 0,
        assertions_passed: 0,
        assertions_failed: 0,
        script_failures: 0,
      },
      requests: [
        makeResult({
          request_id: "r-def",
          name: "默认接口",
          path: "默认集合 / 默认接口",
          status: "passed",
          http_status: 200,
        }),
      ],
      exit_code: 0,
      exit_reason: "全部通过",
      finished: true,
    };
    backend.runs.set("run-old-ws", runResult);
    const startSpy = vi.spyOn(backend, "startRun").mockResolvedValue({
      run_id: "run-old-ws",
      total: 1,
    });

    await renderApp(backend);

    // Run collection in default workspace via Sidebar context menu (sets externalRunTrigger too).
    fireEvent.contextMenu(screen.getByTestId(`tree-row-collection-${defaultCol.id}`));
    const menu = await screen.findByRole("menu", { name: "集合操作" });
    fireEvent.click(within(menu).getByRole("menuitem", { name: "运行此集合" }));

    await waitFor(() => {
      expect(startSpy).toHaveBeenCalledTimes(1);
    });
    await act(async () => {
      backend.emit("run_finished", {
        type: "run_finished",
        run_id: "run-old-ws",
        progress: {
          run_id: "run-old-ws",
          total: 1,
          processed: 1,
          passed: 1,
          failed: 0,
          cancelled: 0,
          not_executed: 0,
          assertions_total: 0,
          assertions_passed: 0,
          assertions_failed: 0,
          script_failures: 0,
          finished: true,
        },
      });
    });
    await screen.findByTestId("run-result");
    expect(screen.getByTestId("run-result")).toHaveTextContent("默认接口");

    // Open Settings -> workspace tab; delay getDataDir on subsequent calls to simulate async race.
    fireEvent.click(screen.getByRole("button", { name: "切换本地工作区" }));
    const dialog = screen.getByRole("dialog", { name: "工作区设置与外观偏好" });
    await waitFor(() => {
      expect(within(dialog).getByText("默认工作区")).toBeInTheDocument();
    });

    const deferredDataDir: { resolve: ((value: DataDirInfo) => void) | null } = { resolve: null };
    const dataDirSpy = vi.spyOn(backend, "getDataDir").mockImplementation(
      () =>
        new Promise<DataDirInfo>((resolve) => {
          deferredDataDir.resolve = resolve;
        }),
    );

    fireEvent.change(within(dialog).getByLabelText("工作区目录路径"), {
      target: { value: "/repo/api-workspace" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "切换工作区" }));

    await waitFor(() => {
      expect(within(dialog).getByTestId("workspace-data-dir")).toHaveTextContent("/repo/api-workspace");
    });

    // Even before delayed getDataDir resolves, badge & reset button must reflect custom workspace.
    expect(within(dialog).getByText("自定义本地工作区")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "切回默认工作区" })).toBeEnabled();

    // Old workspace's RunPanel result must be cleared and not re-triggered.
    expect(screen.queryByTestId("run-result")).not.toBeInTheDocument();
    expect(startSpy).toHaveBeenCalledTimes(1);

    // Click reset immediately even while getDataDir is still pending.
    dataDirSpy.mockRestore();
    deferredDataDir.resolve?.({
      data_dir: "/repo/api-workspace",
      workspace_dir: "/repo/api-workspace",
      default_data_dir: "/data/kitepost",
      is_default: false,
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "切回默认工作区" }));
    await waitFor(() => {
      expect(within(dialog).getByTestId("workspace-data-dir")).toHaveTextContent("/data/kitepost");
    });
    expect(within(dialog).getByText("默认工作区")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "切回默认工作区" })).toBeDisabled();
  });

  it("回归：编辑器字号同步到 CSS 变量 --editor-font-size，且顶栏工作区按钮不挂载会被窄窗隐藏的 offline-pill", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);

    // Top-bar workspace indicator uses standalone workspace-pill (not offline-pill).
    const workspaceBtn = screen.getByRole("button", { name: "切换本地工作区" });
    expect(workspaceBtn).toHaveClass("workspace-pill");
    expect(workspaceBtn).not.toHaveClass("offline-pill");

    // Default editor font size synced to document root CSS variable.
    expect(document.documentElement.style.getPropertyValue("--editor-font-size")).toBe("13px");

    // Changing editor font size in Appearance settings updates CSS variable & persists prefs.
    fireEvent.click(screen.getByRole("button", { name: "工作区设置" }));
    const dialog = screen.getByRole("dialog", { name: "工作区设置与外观偏好" });
    fireEvent.click(within(dialog).getByRole("tab", { name: "外观与布局" }));
    chooseOption(dialog, "编辑器字号", "15px");

    await waitFor(() => {
      expect(document.documentElement.style.getPropertyValue("--editor-font-size")).toBe("15px");
      expect(backend.appPrefs.ui.editor_font_size).toBe(15);
    });
  });
});
