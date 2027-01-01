import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import { MAX_RESPONSE_HISTORY, pushResponseSnapshot } from "../state/workbench";
import {
  makeCollection,
  makeEnvironment,
  makeFolder,
  makeRequest,
  makeRequestItem,
  makeResponse,
  makeResult,
} from "../test/fixtures";
import { MemoryBackend } from "../test/memoryBackend";
import type { RequestTimeline, SyncConflict } from "../types";
import {
  buildAssertionSnippet,
  evaluateJsonPath,
  jsonPathToJsAccessor,
} from "../utils/jsonPath";
import { computeTextDiff } from "../utils/textDiff";

async function renderApp(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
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

describe("T6 纯工具单元测试：JSONPath 求值与文本 Diff", () => {
  it("JSONPath 支持点路径、通配符、负索引、切片、递归下降、过滤表达式及非法语法温和报错", () => {
    const sample = {
      data: {
        token: "tok-xyz",
        "user-name": "Alice",
        items: [
          { id: 101, name: "alpha", active: true },
          { id: 102, name: "beta", active: false },
          { id: 103, name: "gamma", active: true },
        ],
      },
    };

    const single = evaluateJsonPath(sample, "$.data.token");
    expect(single.ok).toBe(true);
    if (single.ok) {
      expect(single.values).toEqual(["tok-xyz"]);
      expect(single.isMultiSelector).toBe(false);
    }

    const bracket = evaluateJsonPath(sample, "$.data['user-name']");
    expect(bracket.ok && bracket.values).toEqual(["Alice"]);

    const wildcard = evaluateJsonPath(sample, "$.data.items[*].id");
    expect(wildcard.ok).toBe(true);
    if (wildcard.ok) {
      expect(wildcard.values).toEqual([101, 102, 103]);
      expect(wildcard.isMultiSelector).toBe(true);
    }

    const neg = evaluateJsonPath(sample, "$.data.items[-1].name");
    expect(neg.ok && neg.values).toEqual(["gamma"]);

    const slice = evaluateJsonPath(sample, "$.data.items[0:2]");
    expect(slice.ok && slice.values.length).toBe(2);

    const recursive = evaluateJsonPath(sample, "$..id");
    expect(recursive.ok && recursive.values).toEqual([101, 102, 103]);

    const filtered = evaluateJsonPath(sample, "$.data.items[?(@.active == true)].name");
    expect(filtered.ok && filtered.values).toEqual(["alpha", "gamma"]);

    const bad = evaluateJsonPath(sample, "data.items");
    expect(bad.ok).toBe(false);

    const unclosed = evaluateJsonPath(sample, "$.data.items[0");
    expect(unclosed.ok).toBe(false);

    expect(jsonPathToJsAccessor("$.data.items[0]['user-name']")).toBe(
      'data?.data?.items?.[0]?.["user-name"]',
    );
    const snippet = buildAssertionSnippet("$.data.token", "tok-xyz");
    expect(snippet).toContain('pm.test("校验 $.data.token"');
    expect(snippet).toContain('pm.expect(data?.data?.token).to.eql("tok-xyz")');
  });

  it("textDiff 正确计算增删改行与并排配对行，完全一致时零差异", () => {
    const same = computeTextDiff('{"a":1}\n{"b":2}', '{"a":1}\n{"b":2}');
    expect(same.added).toBe(0);
    expect(same.removed).toBe(0);
    expect(same.unchanged).toBe(2);

    const changed = computeTextDiff(
      '{\n  "id": 1,\n  "status": "draft"\n}',
      '{\n  "id": 1,\n  "status": "published",\n  "extra": true\n}',
    );
    expect(changed.removed).toBe(1);
    expect(changed.added).toBe(2);
    expect(changed.rows.some((r) => r.left.kind === "remove" && r.right.kind === "add")).toBe(true);
  });

  it("pushResponseSnapshot 仅保留最近 10 次响应快照", () => {
    let history = [] as ReturnType<typeof pushResponseSnapshot>;
    for (let i = 1; i <= 13; i += 1) {
      history = pushResponseSnapshot(
        history,
        makeResult({
          response: makeResponse({
            response_id: `resp-${i}`,
            body_text: `{"seq":${i}}`,
            body_json: { seq: i },
          }),
        }),
        1000 + i,
      );
    }
    expect(history).toHaveLength(MAX_RESPONSE_HISTORY);
    expect(history[0].id).toBe("resp-13");
    expect(history[9].id).toBe("resp-4");
  });
});

describe("R6 响应深度调试：头体体积细分、JSONPath 实时过滤、树形提取/断言与会话双版本 Diff", () => {
  it("支持全高响应工作台、头/体大小细分、JSONPath 实时过滤与清除、树形视图一键复制/提取环境变量/生成 pm.test 断言", async () => {
    const req = makeRequest({ name: "查询订单", method: "GET", url: "http://127.0.0.1/orders" });
    const col = makeCollection("电商", [makeRequestItem(req)]);
    const env = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://127.0.0.1:8787", enabled: true, secret: false },
    ]);
    const backend = new MemoryBackend({
      collections: [col],
      environments: [env],
      settings: { active_environment_id: env.id },
    });
    const clipboard = mockClipboard();

    const bodyObj = {
      data: {
        token: "live-session-token",
        items: [
          { id: 101, title: "键盘" },
          { id: 102, title: "显示器" },
        ],
      },
    };
    const bodyText = JSON.stringify(bodyObj);

    vi.spyOn(backend, "sendRequest").mockResolvedValueOnce({
      request_seq: 1,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        response: makeResponse({
          response_id: "resp-json-deep",
          status: 200,
          status_text: "OK",
          headers: [
            ["content-type", "application/json"],
            ["x-request-id", "req-999"],
          ],
          headers_len: 128,
          content_type: "application/json",
          body_text: bodyText,
          body_len: bodyText.length,
          body_json: bodyObj,
          duration_ms: 35,
        }),
      }),
    });

    try {
      await renderApp(backend);
      fireEvent.click(screen.getByRole("button", { name: /^GET\s+查询订单$/ }));
      fireEvent.click(screen.getByRole("button", { name: "发送" }));

      // Header/Body size breakdown & fill-height CodeEditor
      const breakdown = await screen.findByTestId("response-size-breakdown");
      expect(breakdown).toHaveTextContent("头 128 B");
      const editor = screen.getByTestId("response-body-editor");
      expect(editor).toHaveClass("fill-height");

      // JSONPath real-time filtering
      const jpInput = screen.getByLabelText("JSONPath 过滤");
      fireEvent.change(jpInput, { target: { value: "$.data.items[*].id" } });
      expect(screen.getByTestId("jsonpath-match-count")).toHaveTextContent("命中 2 项");
      await waitFor(() => {
        const bodyContent = screen.getByTestId("response-body").textContent ?? "";
        expect(bodyContent).toContain("101");
        expect(bodyContent).toContain("102");
        expect(bodyContent).not.toContain("live-session-token");
      });

      // Invalid JSONPath shows gentle non-blocking hint
      fireEvent.change(jpInput, { target: { value: "$.data.items[" } });
      expect(screen.getByTestId("jsonpath-error")).toBeInTheDocument();

      // Clear restores full body
      fireEvent.click(screen.getByRole("button", { name: "清空 JSONPath" }));
      await waitFor(() => {
        expect(screen.getByTestId("response-body").textContent).toContain("live-session-token");
      });

      // Switch to Tree inspector
      fireEvent.click(screen.getByRole("button", { name: "树形" }));
      const tree = await screen.findByTestId("json-inspector-tree");

      // Copy path & value
      fireEvent.click(within(tree).getByRole("button", { name: "复制路径 $.data.token" }));
      expect(clipboard.writeText).toHaveBeenCalledWith("$.data.token");
      fireEvent.click(within(tree).getByRole("button", { name: "复制值 $.data.token" }));
      expect(clipboard.writeText).toHaveBeenCalledWith("live-session-token");

      // Extract to active environment variable (token auto-marked secret)
      fireEvent.click(within(tree).getByRole("button", { name: "提取到环境变量 $.data.token" }));
      const extractForm = within(tree).getByTestId("json-extract-form");
      expect(within(extractForm).getByLabelText("目标变量名")).toHaveValue("token");
      expect(within(extractForm).getByLabelText("标记为敏感变量")).toBeChecked();
      fireEvent.click(within(extractForm).getByRole("button", { name: "确认写入" }));

      await waitFor(() => {
        const updatedEnv = backend.environments.find((e) => e.id === env.id);
        expect(updatedEnv?.variables).toContainEqual({
          key: "token",
          value: "live-session-token",
          enabled: true,
          secret: true,
        });
      });

      // Generate pm.test assertion into current request post_response script
      fireEvent.click(within(tree).getByRole("button", { name: "生成断言 $.data.token" }));
      const requestPane = document.querySelector(".request-pane") as HTMLElement;
      fireEvent.click(within(requestPane).getByRole("tab", { name: /^脚本/ }));
      await waitFor(() => {
        const scriptEditor = requestPane.querySelector(".cm-content");
        expect(scriptEditor?.textContent).toContain('pm.test("校验 $.data.token"');
        expect(scriptEditor?.textContent).toContain('pm.expect(data?.data?.token).to.eql("live-session-token")');
      });
    } finally {
      clipboard.restore();
    }
  });

  it("内存会话保留响应快照支持并排与行内 Diff 对比，且绝不落盘 history/", async () => {
    const req = makeRequest({ name: "版本对比", method: "GET", url: "http://127.0.0.1/status" });
    const col = makeCollection("Demo", [makeRequestItem(req)]);
    const backend = new MemoryBackend({ collections: [col] });
    const sendSpy = vi.spyOn(backend, "sendRequest");

    sendSpy.mockResolvedValueOnce({
      request_seq: 1,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        response: makeResponse({
          response_id: "resp-v1",
          status: 200,
          status_text: "OK",
          duration_ms: 60,
          body_text: '{"version":1,"state":"pending"}',
          body_len: 31,
          body_json: { version: 1, state: "pending" },
        }),
      }),
    });
    sendSpy.mockResolvedValueOnce({
      request_seq: 2,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        response: makeResponse({
          response_id: "resp-v2",
          status: 201,
          status_text: "Created",
          duration_ms: 25,
          body_text: '{"version":2,"state":"ready","ok":true}',
          body_len: 39,
          body_json: { version: 2, state: "ready", ok: true },
        }),
      }),
    });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+版本对比$/ }));

    // 1st send
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");

    // 2nd send
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await waitFor(() => {
      expect(screen.getByTestId("response-status")).toHaveTextContent("201 Created");
    });

    // Switch to Diff tab inside ResponsePanel
    const responsePanel = screen.getByTestId("response-panel");
    fireEvent.click(within(responsePanel).getByRole("tab", { name: /对比/ }));
    const diffView = await screen.findByTestId("response-diff-view");
    const metrics = within(diffView).getByTestId("response-diff-metrics");
    expect(metrics).toHaveTextContent("200");
    expect(metrics).toHaveTextContent("201");
    expect(metrics).toHaveTextContent("-35 ms");

    // Split view renders both removed & added lines
    const splitTable = within(diffView).getByTestId("response-diff-split");
    expect(splitTable).toHaveTextContent('"pending"');
    expect(splitTable).toHaveTextContent('"ready"');

    // Switch to inline mode
    fireEvent.click(within(diffView).getByRole("button", { name: "行内" }));
    const inlineTable = within(diffView).getByTestId("response-diff-inline");
    expect(inlineTable).toHaveTextContent('"pending"');
    expect(inlineTable).toHaveTextContent('"ready"');

    // Verify no response bodies are persisted to history or appPrefs
    expect(JSON.stringify(backend.history)).not.toContain('"ready"');
    expect(JSON.stringify(backend.appPrefs)).not.toContain('"ready"');
  });
});

describe("R7 全链路请求时间线：逐跳重定向、脱敏摘要与中断现场", () => {
  it("展示前置脚本、多跳 302 重定向链路、脱敏请求头/Cookie 名称与响应脚本阶段，并支持复制脱敏诊断摘要", async () => {
    const req = makeRequest({ name: "跳转接口", method: "GET", url: "http://127.0.0.1/start" });
    const col = makeCollection("Demo", [makeRequestItem(req)]);
    const backend = new MemoryBackend({ collections: [col] });
    const clipboard = mockClipboard();

    const timeline: RequestTimeline = {
      pre_script: {
        executed_scripts: 1,
        duration_ms: 3,
        error_count: 0,
        changed_variable_keys: ["nonce"],
        assertions_passed: 0,
        assertions_failed: 0,
      },
      hops: [
        {
          index: 0,
          method: "GET",
          url: "http://127.0.0.1/start",
          tls_verification_skipped: false,
          proxy_mode: "direct",
          request_headers: [["Authorization", "***REDACTED***"]],
          attached_cookie_names: ["sid"],
          status: 302,
          status_text: "Found",
          redirect_location: "http://127.0.0.1/step2",
          response_headers: [["location", "http://127.0.0.1/step2"]],
          set_cookie_names: ["hop1"],
          duration_ms: 8,
          error: null,
        },
        {
          index: 1,
          method: "GET",
          url: "http://127.0.0.1/step2",
          tls_verification_skipped: false,
          proxy_mode: "direct",
          request_headers: [["Authorization", "***REDACTED***"]],
          attached_cookie_names: ["sid", "hop1"],
          status: 302,
          status_text: "Found",
          redirect_location: "http://127.0.0.1/final",
          response_headers: [["location", "http://127.0.0.1/final"]],
          set_cookie_names: [],
          duration_ms: 6,
          error: null,
        },
        {
          index: 2,
          method: "GET",
          url: "http://127.0.0.1/final",
          tls_verification_skipped: false,
          proxy_mode: "direct",
          request_headers: [["Authorization", "***REDACTED***"]],
          attached_cookie_names: ["sid", "hop1"],
          status: 200,
          status_text: "OK",
          redirect_location: null,
          response_headers: [["content-type", "application/json"]],
          set_cookie_names: [],
          duration_ms: 11,
          error: null,
        },
      ],
      post_script: {
        executed_scripts: 1,
        duration_ms: 2,
        error_count: 0,
        changed_variable_keys: [],
        assertions_passed: 2,
        assertions_failed: 0,
      },
      total_duration_ms: 30,
      error_stage: null,
    };

    vi.spyOn(backend, "sendRequest").mockResolvedValueOnce({
      request_seq: 1,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        timeline,
        response: makeResponse({
          status: 200,
          body_text: '{"ok":true}',
          body_json: { ok: true },
          cookies: [
            {
              name: "sid",
              value: "SUPER_SECRET_COOKIE_VALUE",
              http_only: true,
              secure: false,
            },
          ],
          url: "http://127.0.0.1/final",
          duration_ms: 30,
        }),
      }),
    });

    try {
      await renderApp(backend);
      fireEvent.click(screen.getByRole("button", { name: /^GET\s+跳转接口$/ }));
      fireEvent.click(screen.getByRole("button", { name: "发送" }));
      await screen.findByTestId("response-status");

      fireEvent.click(screen.getByRole("tab", { name: /时间线/ }));
      expect(screen.getByTestId("timeline-pre-script")).toHaveTextContent("nonce");
      expect(screen.getAllByTestId("timeline-hop")).toHaveLength(3);
      expect(screen.getByTestId("timeline-post-script")).toHaveTextContent("断言 2 通过");
      expect(screen.getByTestId("sent-request-details")).toHaveTextContent("***REDACTED***");
      expect(screen.getByTestId("sent-request-details")).not.toHaveTextContent(
        "SUPER_SECRET_COOKIE_VALUE",
      );

      fireEvent.click(screen.getByRole("button", { name: "复制诊断摘要" }));
      expect(clipboard.writeText).toHaveBeenCalledTimes(1);
      const copied = clipboard.writeText.mock.calls[0][0] as string;
      expect(copied).toContain("[第 1 跳] GET http://127.0.0.1/start");
      expect(copied).toContain("[第 3 跳] GET http://127.0.0.1/final");
      expect(copied).toContain("***REDACTED***");
      expect(copied).not.toContain("SUPER_SECRET_COOKIE_VALUE");
    } finally {
      clipboard.restore();
    }
  });

  it("在请求中途超时失败时保留已执行跳与中断阶段定位根因", async () => {
    const req = makeRequest({ name: "超时接口", method: "GET", url: "http://127.0.0.1/hop1" });
    const col = makeCollection("Demo", [makeRequestItem(req)]);
    const backend = new MemoryBackend({ collections: [col] });

    const partialTimeline: RequestTimeline = {
      pre_script: null,
      hops: [
        {
          index: 0,
          method: "GET",
          url: "http://127.0.0.1/hop1",
          tls_verification_skipped: false,
          proxy_mode: "system",
          request_headers: [],
          attached_cookie_names: [],
          status: 302,
          status_text: "Found",
          redirect_location: "http://127.0.0.1/slow-hop2",
          response_headers: [["location", "http://127.0.0.1/slow-hop2"]],
          set_cookie_names: [],
          duration_ms: 5,
          error: null,
        },
        {
          index: 1,
          method: "GET",
          url: "http://127.0.0.1/slow-hop2",
          tls_verification_skipped: false,
          proxy_mode: "system",
          request_headers: [],
          attached_cookie_names: [],
          status: null,
          status_text: null,
          redirect_location: null,
          response_headers: [],
          set_cookie_names: [],
          duration_ms: 1500,
          error: "请求超时 (1500ms)",
        },
      ],
      post_script: null,
      total_duration_ms: 1505,
      error_stage: "http",
    };

    vi.spyOn(backend, "sendRequest").mockResolvedValueOnce({
      request_seq: 1,
      request_id: req.id,
      accepted: true,
      result: makeResult({
        request_id: req.id,
        status: "failed",
        request_sent: true,
        http_status: null,
        duration_ms: 1505,
        error: { kind: "timeout", message: "请求超时 (1500ms)", stage: "http" },
        timeline: partialTimeline,
        response: null,
      }),
    });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+超时接口$/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));

    await screen.findByTestId("error-banner");
    const responsePanel = screen.getByTestId("response-panel");
    fireEvent.click(within(responsePanel).getByRole("tab", { name: /时间线/ }));

    expect(screen.getByTestId("timeline-error-stage")).toBeInTheDocument();
    const hops = screen.getAllByTestId("timeline-hop");
    expect(hops).toHaveLength(2);
    expect(hops[0]).toHaveTextContent("302 Found");
    expect(hops[1]).toHaveTextContent("请求超时 (1500ms)");
  });
});

describe("R8 Insomnia/HAR 导入、脱敏 Markdown 导出与窗口拖拽文件直导", () => {
  it("ImportExportDialog 支持 Insomnia v4、HAR 1.2（含过滤选项）与脱敏 Markdown 文档导出（含安全预览与保存）", async () => {
    const req = makeRequest({ name: "获取用户", method: "GET", url: "{{baseUrl}}/users/:id" });
    const folder = makeFolder("用户模块", [makeRequestItem(req)]);
    const col = makeCollection("核心服务", [folder], { description: "服务说明" });
    const backend = new MemoryBackend({ collections: [col] });
    backend.saveFilePath = "/tmp/api-docs.md";

    const mdSpy = vi.spyOn(backend, "exportMarkdown").mockResolvedValueOnce({
      file_name: "核心服务.md",
      content: "# 核心服务\n\n## 获取用户\n\n<script>alert(1)</script>\n\nAuthorization: `***REDACTED***`",
      include_secrets: false,
    });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "导入/导出" }));
    const dialog = screen.getByRole("dialog", { name: "导入导出" });

    // Zero native <select> inside ImportExportDialog
    expect(dialog.querySelectorAll("select")).toHaveLength(0);

    // 1. Insomnia v4 import
    fireEvent.click(within(dialog).getByRole("tab", { name: "Insomnia v4" }));
    fireEvent.change(within(dialog).getByLabelText("Insomnia 文档文本"), {
      target: { value: '{"_type":"export","resources":[]}' },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "导入 Insomnia 文本" }));
    expect(await within(dialog).findByTestId("import-success")).toHaveTextContent("Insomnia");
    expect(backend.callsFor("importInsomniaText")).toHaveLength(1);

    // 2. HAR 1.2 import with filter options
    fireEvent.click(within(dialog).getByRole("tab", { name: "HAR 1.2" }));
    fireEvent.change(within(dialog).getByLabelText("HAR 集合名称"), {
      target: { value: "抓包集合" },
    });
    expect(within(dialog).getByLabelText("过滤静态资源")).toBeChecked();
    expect(within(dialog).getByLabelText("剔除浏览器噪声头")).toBeChecked();
    fireEvent.click(within(dialog).getByLabelText("按方法与 URL 去重"));
    fireEvent.change(within(dialog).getByLabelText("HAR JSON 文本"), {
      target: { value: '{"log":{"version":"1.2","entries":[]}}' },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "导入 HAR 文本" }));
    expect(await within(dialog).findByTestId("import-success")).toHaveTextContent("抓包集合");
    expect(backend.callsFor("importHarText")[0]?.args[1]).toMatchObject({
      collection_name: "抓包集合",
      filter_static_assets: true,
      strip_browser_headers: true,
      deduplicate: true,
    });

    // 3. Markdown API docs export (default redacted + safe preview without XSS + save .md)
    fireEvent.click(within(dialog).getByRole("button", { name: "导出 Markdown 文档" }));
    await waitFor(() => {
      expect(mdSpy).toHaveBeenCalledWith(
        col.id,
        expect.objectContaining({
          include_toc: true,
          include_curl: true,
          include_secrets: false,
        }),
        null,
      );
    });
    expect(await within(dialog).findByTestId("export-preview")).toHaveTextContent("核心服务.md");
    fireEvent.click(within(dialog).getByRole("button", { name: "预览" }));
    const preview = await within(dialog).findByTestId("markdown-export-preview");
    expect(preview.querySelector("script")).toBeNull();
    expect(preview).toHaveTextContent("***REDACTED***");

    fireEvent.click(within(dialog).getByRole("button", { name: "保存导出文件" }));
    await waitFor(() => {
      expect(backend.exportedFiles.some((f) => f.path === "/tmp/api-docs.md")).toBe(true);
    });
  });

  it("窗口拖拽文件响应 Tauri file_drop 与 HTML5 拖放并自动嗅探格式进入确认导入", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);

    // 1. Tauri native file_drag_enter -> file_drop (.yaml OpenAPI)
    await act(async () => {
      backend.emit("file_drag_enter", { paths: ["/tmp/petstore.yaml"] });
    });
    expect(screen.getByTestId("drop-import-overlay")).toBeInTheDocument();

    await act(async () => {
      backend.emit("file_drop", { paths: ["/tmp/petstore.yaml"] });
    });

    const confirmDialog = await screen.findByRole("dialog", { name: "拖拽文件导入确认" });
    expect(within(confirmDialog).getByTestId("drop-detected-format")).toHaveTextContent("OpenAPI");
    fireEvent.click(within(confirmDialog).getByRole("button", { name: "确认导入" }));

    expect(await within(confirmDialog).findByTestId("drop-import-success")).toBeInTheDocument();
    expect(backend.callsFor("inspectImportFile")[0]?.args[0]).toBe("/tmp/petstore.yaml");
    expect(backend.callsFor("importOpenApiFile")[0]?.args[0]).toBe("/tmp/petstore.yaml");
    fireEvent.click(within(confirmDialog).getByRole("button", { name: "完成" }));

    // 2. HTML5 drag-and-drop with HAR file
    const harFile = new File(['{"log":{"version":"1.2","entries":[]}}'], "capture.har", {
      type: "application/json",
    });
    await act(async () => {
      fireEvent.drop(window, {
        dataTransfer: {
          types: ["Files"],
          files: [harFile],
        },
      });
    });

    const harDialog = await screen.findByRole("dialog", { name: "拖拽文件导入确认" });
    expect(within(harDialog).getByTestId("drop-detected-format")).toHaveTextContent("HAR 1.2");
    fireEvent.click(within(harDialog).getByRole("button", { name: "确认导入" }));
    expect(await within(harDialog).findByTestId("drop-import-success")).toBeInTheDocument();
    expect(backend.callsFor("importHarText")).toHaveLength(1);
  });
});

describe("R9 WebDAV 工作区同步、E2EE 与可视化冲突裁决界面", () => {
  it("默认关闭时零后台同步；点击活动栏/状态栏直达设置同步页，支持配置、测试连接、同步与冲突三选裁决", async () => {
    const col = makeCollection("订单服务", [makeRequestItem(makeRequest({ name: "下单", url: "/order" }))]);
    const backend = new MemoryBackend({ collections: [col] });
    const conflict: SyncConflict = {
      key: `collection:${col.id}`,
      entity_kind: "collection",
      id: col.id,
      name: "订单服务",
      conflict_kind: "modify_modify",
      local_updated_at_ms: 1700000001000,
      remote_updated_at_ms: 1700000002000,
      local_summary: "本地修改了 1 个请求",
      remote_summary: "远端修改了 2 个请求",
    };
    backend.webdavSyncOutcome = {
      status: "conflict",
      mode: "bidirectional",
      synced_at_ms: 1700000003000,
      uploaded_collections: 0,
      uploaded_environments: 0,
      downloaded_collections: 0,
      downloaded_environments: 0,
      deleted_local: 0,
      deleted_remote: 0,
      conflicts: [conflict],
    };

    await renderApp(backend);

    // Default disabled -> zero automatic sync calls
    expect(backend.callsFor("syncWebDav")).toHaveLength(0);
    expect(screen.getByTestId("statusbar-sync")).toHaveTextContent("本地离线");

    // Click ActivityBar WebDAV button -> opens Settings directly on "同步" tab
    fireEvent.click(screen.getByRole("button", { name: "WebDAV 同步" }));
    const dialog = await screen.findByRole("dialog", { name: "工作区设置与外观偏好" });
    expect(within(dialog).getByRole("tab", { name: "同步" })).toHaveAttribute("aria-selected", "true");
    expect(dialog.querySelectorAll("select")).toHaveLength(0);

    const syncPanel = await within(dialog).findByTestId("webdav-sync-panel");

    // Enable WebDAV + fill server, credentials, E2EE passphrase, session-only
    fireEvent.click(within(syncPanel).getByLabelText("启用当前工作区 WebDAV 同步"));
    fireEvent.change(within(syncPanel).getByLabelText("WebDAV 服务器地址"), {
      target: { value: "http://127.0.0.1:9999/dav" },
    });
    fireEvent.change(within(syncPanel).getByLabelText("WebDAV 用户名"), {
      target: { value: "dev" },
    });
    fireEvent.change(within(syncPanel).getByLabelText("WebDAV 密码"), {
      target: { value: "dav-secret-pass" },
    });
    // Check non-E2EE plaintext warning before enabling E2EE
    const e2eeToggle = within(syncPanel).getByLabelText("启用端到端加密（E2EE）") as HTMLInputElement;
    if (!e2eeToggle.checked) {
      fireEvent.click(within(syncPanel).getByLabelText("允许非加密模式上传敏感明文"));
      expect(within(syncPanel).getByTestId("webdav-plaintext-warning")).toBeInTheDocument();
      fireEvent.click(e2eeToggle);
    }

    fireEvent.change(within(syncPanel).getByLabelText("E2EE 同步口令"), {
      target: { value: "e2ee-passphrase-123" },
    });
    fireEvent.click(within(syncPanel).getByLabelText("仅本次会话记住凭据"));

    // Test connection
    fireEvent.click(within(syncPanel).getByRole("button", { name: "测试连接" }));
    expect(await within(syncPanel).findByTestId("webdav-test-result")).toHaveTextContent("连接成功");

    // Save config
    fireEvent.click(within(syncPanel).getByRole("button", { name: "保存同步配置" }));
    expect(await within(syncPanel).findByTestId("webdav-save-feedback")).toHaveTextContent("已保存");
    expect(backend.callsFor("saveWebDavConfig")[0]?.args[0]).toMatchObject({
      config: {
        enabled: true,
        remote_url: "http://127.0.0.1:9999/dav",
        username: "dev",
        e2ee_enabled: true,
      },
      password: "dav-secret-pass",
      e2ee_passphrase: "e2ee-passphrase-123",
      session_only: true,
    });

    // Trigger bidirectional sync -> detects conflict without silent overwrite
    fireEvent.click(within(syncPanel).getByRole("button", { name: "立即同步（双向增量）" }));
    const conflictPanel = await within(syncPanel).findByTestId("webdav-conflict-panel");
    expect(within(conflictPanel).getByTestId("webdav-conflict-item")).toHaveTextContent("订单服务");
    expect(within(conflictPanel).getByTestId("webdav-conflict-item")).toHaveTextContent("本地修改了 1 个请求");
    expect(within(conflictPanel).getByTestId("webdav-conflict-item")).toHaveTextContent("远端修改了 2 个请求");
    expect(screen.getByTestId("statusbar-sync")).toHaveTextContent("同步冲突 (1)");

    // Choose "保留本地（覆盖远端）" and resolve
    fireEvent.click(within(conflictPanel).getByRole("radio", { name: "保留本地（覆盖远端）" }));
    fireEvent.click(within(conflictPanel).getByRole("button", { name: "应用冲突裁决并完成同步" }));

    await waitFor(() => {
      expect(backend.callsFor("resolveWebDavConflicts")).toHaveLength(1);
    });
    expect(backend.callsFor("resolveWebDavConflicts")[0]?.args[0]).toEqual([
      { key: conflict.key, choice: "keep_local" },
    ]);
    expect(await within(syncPanel).findByTestId("webdav-sync-outcome")).toHaveTextContent("同步完成");
    expect(within(syncPanel).queryByTestId("webdav-conflict-panel")).not.toBeInTheDocument();
    expect(screen.getByTestId("statusbar-sync")).toHaveTextContent("已同步");
  });

  it("外观设置支持 5 套精选主题预设卡片与密度即时切换", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: "工作区设置" }));
    const dialog = screen.getByRole("dialog", { name: "工作区设置与外观偏好" });
    fireEvent.click(within(dialog).getByRole("tab", { name: "外观与布局" }));

    const presetGroup = within(dialog).getByRole("radiogroup", { name: "精选配色方案" });
    expect(within(presetGroup).getAllByRole("radio")).toHaveLength(5);
    fireEvent.click(within(presetGroup).getByRole("radio", { name: /Tokyo Night/ }));
    expect(document.documentElement.dataset.themePreset).toBe("tokyo_night");

    const densityGroup = within(dialog).getByRole("radiogroup", { name: "界面密度" });
    fireEvent.click(within(densityGroup).getByRole("radio", { name: "紧凑" }));
    expect(document.documentElement.dataset.density).toBe("compact");
  });
});
