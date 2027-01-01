import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import {
  makeCollection,
  makeEnvironment,
  makeFolder,
  makeRequest,
  makeRequestItem,
} from "../test/fixtures";
import { MemoryBackend } from "../test/memoryBackend";
import { extractPathParamNames, syncPathParamsWithUrl } from "../urlQuery";
import { isSafeMarkdownUrl, renderSafeMarkdownHtml } from "../utils/markdown";
import {
  BUILTIN_DYNAMIC_VARIABLES,
  REDACTED_VALUE,
  classifyVariableToken,
  resolveScopeMap,
} from "../variables";
import { computeFixedPopoverStyle } from "../components/VariableInput";

async function renderApp(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
}

function chooseSelectOption(comboboxLabel: string, optionLabel: string | RegExp) {
  fireEvent.click(screen.getByRole("combobox", { name: comboboxLabel }));
  const listbox = screen.getByRole("listbox", { name: comboboxLabel });
  fireEvent.click(within(listbox).getByRole("option", { name: optionLabel }));
}

describe("T5 现代请求工坊（面包屑、还原修改、SaveRequestModal、胶囊请求栏）", () => {
  it("展示集合/文件夹单行面包屑，支持点击内联重命名（Enter 确认 / Esc 取消）与二次确认还原修改", async () => {
    const req = makeRequest({
      name: "获取用户",
      method: "GET",
      url: "https://api.example.com/users",
    });
    const folder = makeFolder("用户模块", [makeRequestItem(req)]);
    const col = makeCollection("核心服务", [folder]);
    const backend = new MemoryBackend({ collections: [col] });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+获取用户$/ }));

    // Single-line breadcrumb displays Collection / Folder / editable title
    const breadcrumb = screen.getByRole("navigation", { name: "请求路径" });
    expect(breadcrumb).toHaveTextContent("核心服务");
    expect(breadcrumb).toHaveTextContent("用户模块");
    const titleInput = screen.getByLabelText("请求名称") as HTMLInputElement;
    expect(titleInput).toHaveValue("获取用户");

    // Clean request does not show revert button
    expect(screen.queryByRole("button", { name: "还原修改" })).not.toBeInTheDocument();

    // Focus inline rename, edit, then press Escape -> restores pre-focus title WITHOUT marking dirty
    fireEvent.focus(titleInput);
    fireEvent.change(titleInput, { target: { value: "误改标题" } });
    expect(titleInput).toHaveValue("误改标题");
    fireEvent.keyDown(titleInput, { key: "Escape" });
    expect(titleInput).toHaveValue("获取用户");
    expect(screen.queryByText("未保存修改")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "还原修改" })).not.toBeInTheDocument();

    // Closing the tab after Escape-cancelled rename does NOT trigger unsaved-changes dialog
    fireEvent.keyDown(window, { key: "w", ctrlKey: true });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    // Re-open the request for the remaining rename/revert assertions
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+获取用户$/ }));
    const reopenedTitleInput = screen.getByLabelText("请求名称") as HTMLInputElement;

    // Real edits to title, method, and URL mark dirty and reveal "还原修改"
    fireEvent.focus(reopenedTitleInput);
    fireEvent.change(reopenedTitleInput, { target: { value: "用户详情 v2" } });
    fireEvent.keyDown(reopenedTitleInput, { key: "Enter" });
    chooseSelectOption("请求方法", "PATCH");
    fireEvent.change(screen.getByLabelText("请求 URL"), {
      target: { value: "https://api.example.com/v2/users" },
    });

    expect(screen.getByText("未保存修改")).toBeInTheDocument();
    const revertBtn = screen.getByRole("button", { name: "还原修改" });
    expect(revertBtn).toBeInTheDocument();

    // Click Revert -> Cancel keeps unsaved edits
    fireEvent.click(revertBtn);
    const cancelDialog = screen.getByRole("dialog");
    expect(cancelDialog).toHaveTextContent("还原");
    fireEvent.click(within(cancelDialog).getByRole("button", { name: "取消" }));
    expect(screen.getByLabelText("请求名称")).toHaveValue("用户详情 v2");
    expect(screen.getByLabelText("请求 URL")).toHaveValue("https://api.example.com/v2/users");

    // Click Revert -> Confirm restores saved snapshot and clears dirty state
    fireEvent.click(screen.getByRole("button", { name: "还原修改" }));
    fireEvent.click(screen.getByRole("button", { name: "确认还原" }));
    expect(screen.getByLabelText("请求名称")).toHaveValue("获取用户");
    expect(screen.getByLabelText("请求 URL")).toHaveValue("https://api.example.com/users");
    expect(screen.getByRole("combobox", { name: "请求方法" })).toHaveAttribute("data-value", "GET");
    expect(screen.queryByText("未保存修改")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "还原修改" })).not.toBeInTheDocument();

    // Focus inline rename, type new name, and press Ctrl+S while focused -> commits and saves new name
    const finalTitleInput = screen.getByLabelText("请求名称") as HTMLInputElement;
    fireEvent.focus(finalTitleInput);
    fireEvent.change(finalTitleInput, { target: { value: "快速快捷键重命名" } });
    fireEvent.keyDown(window, { key: "s", ctrlKey: true });
    await waitFor(() => expect(backend.callsFor("saveRequest")).toHaveLength(1));
    expect(backend.callsFor("saveRequest")[0].args[1]).toMatchObject({
      name: "快速快捷键重命名",
    });
    expect(screen.getByLabelText("请求名称")).toHaveValue("快速快捷键重命名");
  });

  it("临时请求点击保存弹出 SaveRequestModal 选择目标集合与嵌套文件夹，且请求编辑器零原生 <select>", async () => {
    const subFolder = makeFolder("订单子目录", []);
    const col = makeCollection("电商 API", [subFolder]);
    const backend = new MemoryBackend({ collections: [col] });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));

    // Capsule bar & zero native <select> in RequestEditor
    const editor = screen.getByLabelText("请求编辑");
    expect(within(editor).getByTestId("request-capsule-bar")).toBeInTheDocument();
    expect(editor.querySelectorAll("select")).toHaveLength(0);

    // Switch Method via semantic custom SelectMenu
    chooseSelectOption("请求方法", "POST");
    const methodTrigger = screen.getByRole("combobox", { name: "请求方法" });
    expect(methodTrigger).toHaveAttribute("data-value", "POST");
    expect(methodTrigger.className).toContain("method-text-post");

    fireEvent.change(screen.getByLabelText("请求名称"), { target: { value: "创建订单" } });
    fireEvent.change(screen.getByLabelText("请求 URL"), {
      target: { value: "https://api.example.com/orders" },
    });

    // Clicking Save on temporary request opens SaveRequestModal
    fireEvent.click(screen.getByRole("button", { name: "保存到集合" }));
    const dialog = await screen.findByRole("dialog", { name: "保存请求到集合" });

    // Pick nested folder "订单子目录"
    fireEvent.click(within(dialog).getByRole("combobox", { name: "目标保存文件夹" }));
    const folderList = screen.getByRole("listbox", { name: "目标保存文件夹" });
    fireEvent.click(within(folderList).getByRole("option", { name: /订单子目录/ }));

    fireEvent.click(within(dialog).getByRole("button", { name: "确认保存" }));

    await waitFor(() => {
      expect(backend.callsFor("createRequest")).toHaveLength(1);
    });
    expect(backend.callsFor("createRequest")[0].args[0]).toMatchObject({
      collection_id: col.id,
      parent_folder_id: subFolder.id,
      name: "创建订单",
    });

    // Breadcrumb updates to show saved collection & folder path
    await waitFor(() => {
      const breadcrumb = screen.getByRole("navigation", { name: "请求路径" });
      expect(breadcrumb).toHaveTextContent("电商 API");
      expect(breadcrumb).toHaveTextContent("订单子目录");
    });
  });
});

describe("T5 内联 {{变量}} 高亮、9 项内置动态变量与分组补全", () => {
  it("支持 4 种内联状态（已解析/敏感/缺失/动态）、彻底移除 .var-chips-row、悬停与光标安全预览及密码框零泄露", async () => {
    const dev = makeEnvironment("开发", [
      { key: "baseUrl", value: "https://dev.local", enabled: true, secret: false },
      { key: "apiKey", value: "ULTRA_SECRET_TOKEN", enabled: true, secret: true },
    ]);
    const req = makeRequest({
      name: "变量展示",
      url: "{{baseUrl}}/items/{{$uuid}}/{{apiKey}}/{{missingVar}}/{{$unknownDyn}}",
      auth: { type: "bearer", token: "RAW_BEARER_SECRET" },
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
      environments: [dev],
      settings: { active_environment_id: dev.id },
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+变量展示$/ }));

    // Zero .var-chips-row anywhere in DOM
    expect(document.querySelector(".var-chips-row")).toBeNull();
    expect(screen.getByTestId("var-inline-backdrop")).toBeInTheDocument();

    // All 4 inline token states rendered inside the single-line backdrop
    expect(screen.getByTestId("var-token-baseUrl")).toHaveAttribute("data-var-status", "resolved");
    expect(screen.getByTestId("var-token-$uuid")).toHaveAttribute("data-var-status", "dynamic");
    expect(screen.getByTestId("var-token-apiKey")).toHaveAttribute("data-var-status", "secret");
    expect(screen.getByTestId("var-token-apiKey")).toHaveAttribute("data-var-secret", "true");
    expect(screen.getByTestId("var-token-missingVar")).toHaveAttribute("data-var-status", "missing");
    expect(screen.getByTestId("var-token-$unknownDyn")).toHaveAttribute("data-var-status", "missing");

    // Cursor entry into {{$uuid}} opens dynamic preview popover
    const urlInput = screen.getByLabelText("请求 URL") as HTMLInputElement;
    const uuidOffset = urlInput.value.indexOf("{{$uuid}}") + 3;
    urlInput.setSelectionRange(uuidOffset, uuidOffset);
    fireEvent.click(urlInput);
    let popover = screen.getByTestId("variable-preview-popover");
    expect(popover).toHaveTextContent("内置动态变量");
    expect(popover).toHaveTextContent("发送时动态生成");

    // Hovering unknown $ variable warns that it will block sending
    fireEvent.mouseEnter(screen.getByTestId("var-token-$unknownDyn"));
    popover = screen.getByTestId("variable-preview-popover");
    expect(popover).toHaveTextContent("未知内置动态变量");

    // Hovering secret variable redacts value and never leaks ULTRA_SECRET_TOKEN
    fireEvent.mouseEnter(screen.getByTestId("var-token-apiKey"));
    popover = screen.getByTestId("variable-preview-popover");
    expect(popover).toHaveTextContent(REDACTED_VALUE);
    expect(document.body.textContent).not.toContain("ULTRA_SECRET_TOKEN");

    // Password-type VariableInput (Bearer Token) MUST NOT render plaintext into backdrop!
    fireEvent.click(screen.getByRole("tab", { name: "鉴权" }));
    expect(screen.getByLabelText("Bearer Token")).toHaveAttribute("type", "password");
    expect(document.body.textContent).not.toContain("RAW_BEARER_SECRET");
  });

  it("用户自定义同名 $ 变量优先级高于内置动态变量", () => {
    const env = makeEnvironment("开发", [
      { key: "$uuid", value: "custom-fixed-id", enabled: true, secret: false },
    ]);
    const scope = resolveScopeMap({ environments: [env], activeEnvironmentId: env.id });
    expect(classifyVariableToken("$uuid", scope)).toMatchObject({
      status: "resolved",
      secret: false,
    });
    expect(classifyVariableToken("$timestamp", scope)).toMatchObject({
      status: "dynamic",
    });
    expect(classifyVariableToken("$unknown", scope)).toMatchObject({
      status: "missing",
    });
    expect(BUILTIN_DYNAMIC_VARIABLES).toHaveLength(9);
  });

  it("{{ 自动补全分「当前作用域变量」与「内置动态变量（9 项）」两组，且空作用域也能补全动态变量", async () => {
    const dev = makeEnvironment("开发", [
      { key: "host", value: "http://127.0.0.1:8787", enabled: true, secret: false },
    ]);
    const backend = new MemoryBackend({
      environments: [dev],
      settings: { active_environment_id: dev.id },
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));
    const urlInput = screen.getByLabelText("请求 URL") as HTMLInputElement;

    // Type "{{" -> both groups appear with all 9 built-in dynamic variables
    fireEvent.change(urlInput, { target: { value: "{{", selectionStart: 2 } });
    const listbox = await screen.findByRole("listbox", { name: "变量补全" });
    const scopeGroup = within(listbox).getByTestId("var-ac-group-scope");
    const dynamicGroup = within(listbox).getByTestId("var-ac-group-dynamic");
    expect(within(scopeGroup).getByText("{{host}}")).toBeInTheDocument();
    expect(within(dynamicGroup).getAllByRole("option")).toHaveLength(9);
    expect(within(dynamicGroup).getByText("{{$uuid}}")).toBeInTheDocument();
    expect(within(dynamicGroup).getByText("{{$isoTimestamp}}")).toBeInTheDocument();
    expect(within(dynamicGroup).getByText("{{$randomBoolean}}")).toBeInTheDocument();

    // Filter to "$timestamp" and select via keyboard ArrowDown + Enter (no send!)
    fireEvent.change(urlInput, { target: { value: "https://ex.test?ts={{$timestamp", selectionStart: 31 } });
    const filtered = screen.getByRole("listbox", { name: "变量补全" });
    expect(within(filtered).getByText("{{$timestamp}}")).toBeInTheDocument();
    expect(within(filtered).getByText("{{$timestampMs}}")).toBeInTheDocument();
    fireEvent.keyDown(urlInput, { key: "ArrowDown" });
    fireEvent.keyDown(urlInput, { key: "Enter" });
    expect(urlInput).toHaveValue("https://ex.test?ts={{$timestampMs}}");
    expect(backend.callsFor("sendRequest")).toHaveLength(0);
  });

  it("无任何环境/集合变量时输入 {{ 仍可触发 9 项内置动态变量补全", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));
    const urlInput = screen.getByLabelText("请求 URL") as HTMLInputElement;
    fireEvent.change(urlInput, { target: { value: "{{", selectionStart: 2 } });

    const listbox = await screen.findByRole("listbox", { name: "变量补全" });
    expect(within(listbox).queryByTestId("var-ac-group-scope")).toBeNull();
    expect(within(within(listbox).getByTestId("var-ac-group-dynamic")).getAllByRole("option")).toHaveLength(9);
  });
});

describe("T5 幽灵空行键值对表与 URL :param 路径参数双向联动", () => {
  it("extractPathParamNames 与 syncPathParamsWithUrl 严格排除协议、端口、查询串、片段、冒号后缀与模板内冒号", () => {
    expect(
      extractPathParamNames(
        "http://127.0.0.1:8787/users/:userId/items/:itemId?limit=5&ref=:notPath#sec:nope",
      ),
    ).toEqual(["userId", "itemId"]);

    expect(
      extractPathParamNames(
        "https://user:pass@api.example.com:8443/v1/items:batchGet/{{base:var}}/:org_id/:org_id",
      ),
    ).toEqual(["org_id"]);

    expect(extractPathParamNames("/orders/:orderId/lines/:lineId")).toEqual([
      "orderId",
      "lineId",
    ]);

    const synced = syncPathParamsWithUrl("https://api.example.com/users/:userId/posts/:postId", [
      { key: "userId", value: "alice/1", enabled: false, secret: true },
      { key: "stale", value: "old", enabled: true, secret: false },
    ]);
    expect(synced).toEqual([
      { key: "userId", value: "alice/1", enabled: true, secret: true },
      { key: "postId", value: "", enabled: true, secret: false },
    ]);
  });

  it("导入含 enabled: false 的路径参数时自动启用、不呈禁用态，且可直接发送或编辑后发送成功", async () => {
    const req = makeRequest({
      name: "Postman 禁用路径变量",
      method: "GET",
      url: "https://api.example.com/users/:userId/posts/:postId",
      path_params: [
        { key: "userId", value: "alice", enabled: false, secret: false },
        { key: "postId", value: "7", enabled: false, secret: false },
      ],
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("导入集合", [makeRequestItem(req)])],
    });
    const sendSpy = vi.spyOn(backend, "sendRequest");
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+Postman 禁用路径变量$/ }));

    const pathSection = screen.getByTestId("path-params-section");
    expect(pathSection.querySelector(".kv-row-disabled")).toBeNull();
    expect(within(pathSection).getByLabelText("路径参数值 1")).toHaveValue("alice");
    expect(within(pathSection).getByLabelText("路径参数值 2")).toHaveValue("7");

    // Sending immediately without editing still normalizes path_params to enabled: true
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");
    expect(sendSpy.mock.calls[0][0].request.path_params).toEqual([
      { key: "userId", value: "alice", enabled: true, secret: false },
      { key: "postId", value: "7", enabled: true, secret: false },
    ]);

    // Editing a value keeps all active path_params enabled: true
    fireEvent.change(within(pathSection).getByLabelText("路径参数值 1"), {
      target: { value: "bob" },
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await waitFor(() => expect(sendSpy).toHaveBeenCalledTimes(2));
    expect(sendSpy.mock.calls[1][0].request.path_params).toEqual([
      { key: "userId", value: "bob", enabled: true, secret: false },
      { key: "postId", value: "7", enabled: true, secret: false },
    ]);
  });

  it("幽灵空行直接键入自动追加新空行并保持 DOM 输入焦点连续，同时实时同步 URL 查询参数", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));
    fireEvent.change(screen.getByLabelText("请求 URL"), {
      target: { value: "https://api.example.com/search" },
    });

    // Ghost row is immediately present; no "添加参数" button required
    expect(screen.getByTestId("kv-ghost-row")).toBeInTheDocument();
    const firstKeyInput = screen.getByLabelText("参数名 1") as HTMLInputElement;
    firstKeyInput.focus();
    expect(document.activeElement).toBe(firstKeyInput);

    // Typing first char promotes ghost row with same React key -> same DOM node keeps focus!
    fireEvent.change(firstKeyInput, { target: { value: "p" } });
    expect(screen.getByLabelText("参数名 1")).toBe(firstKeyInput);
    expect(document.activeElement).toBe(firstKeyInput);

    // Complete typing key & value -> new ghost row 2 appears automatically and URL syncs
    fireEvent.change(firstKeyInput, { target: { value: "page" } });
    fireEvent.change(screen.getByLabelText("参数值 1"), { target: { value: "1" } });

    expect(screen.getByLabelText("参数名 2")).toHaveValue("");
    expect(screen.getByLabelText("请求 URL")).toHaveValue(
      "https://api.example.com/search?page=1",
    );
  });

  it("参数 Tab 分区展示路径参数与查询参数，支持敏感遮罩、URL 改名联动与发送透传 path_params", async () => {
    const backend = new MemoryBackend({});
    const sendSpy = vi.spyOn(backend, "sendRequest");
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));
    const urlInput = screen.getByLabelText("请求 URL");

    fireEvent.change(urlInput, {
      target: { value: "http://127.0.0.1:8787/users/:userId/items/:itemId?limit=5" },
    });

    const pathSection = screen.getByTestId("path-params-section");
    expect(within(pathSection).getByLabelText("路径参数名 1")).toHaveValue("userId");
    expect(within(pathSection).getByLabelText("路径参数名 2")).toHaveValue("itemId");
    // Port :8787 is NOT treated as a path param
    expect(within(pathSection).queryByDisplayValue("8787")).toBeNull();

    // Query section shows limit=5 separately; tab badge counts 2 path + 1 query = 3
    const querySection = screen.getByTestId("query-params-section");
    expect(within(querySection).getByLabelText("参数名 1")).toHaveValue("limit");
    expect(within(querySection).getByLabelText("参数值 1")).toHaveValue("5");
    expect(screen.getByTestId("tab-badge-params")).toHaveTextContent("3");

    // Fill path params (including secret flag on itemId)
    fireEvent.change(within(pathSection).getByLabelText("路径参数值 1"), {
      target: { value: "alice/1" },
    });
    fireEvent.change(within(pathSection).getByLabelText("路径参数值 2"), {
      target: { value: "SECRET_ITEM_99" },
    });
    fireEvent.click(within(pathSection).getByLabelText("敏感路径参数 2"));
    expect(within(pathSection).getByLabelText("路径参数值 2")).toHaveValue("••••••••");
    expect(document.body.textContent).not.toContain("SECRET_ITEM_99");

    // Rename :itemId -> :postId in URL: userId value preserved, itemId replaced by postId
    fireEvent.change(urlInput, {
      target: { value: "http://127.0.0.1:8787/users/:userId/posts/:postId?limit=5" },
    });
    expect(within(pathSection).getByLabelText("路径参数名 1")).toHaveValue("userId");
    expect(within(pathSection).getByLabelText("路径参数值 1")).toHaveValue("alice/1");
    expect(within(pathSection).getByLabelText("路径参数名 2")).toHaveValue("postId");
    expect(within(pathSection).getByLabelText("路径参数值 2")).toHaveValue("");

    fireEvent.change(within(pathSection).getByLabelText("路径参数值 2"), {
      target: { value: "42" },
    });

    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");
    expect(sendSpy.mock.calls[0][0].request.path_params).toEqual([
      { key: "userId", value: "alice/1", enabled: true, secret: false },
      { key: "postId", value: "42", enabled: true, secret: false },
    ]);
  });
});

describe("T5 全高自适应 CodeEditor 与零 XSS Markdown 说明文档", () => {
  it("markdown 工具严格阻断 XSS 注入与危险协议链接，仅放行安全链接", () => {
    expect(isSafeMarkdownUrl("https://example.com/docs")).toBe(true);
    expect(isSafeMarkdownUrl("http://127.0.0.1:8787/health")).toBe(true);
    expect(isSafeMarkdownUrl("mailto:dev@example.com")).toBe(true);
    expect(isSafeMarkdownUrl("javascript:alert(1)")).toBe(false);
    expect(isSafeMarkdownUrl("java\tscript:alert(1)")).toBe(false);
    expect(isSafeMarkdownUrl("DATA:text/html,<script>alert(1)</script>")).toBe(false);
    expect(isSafeMarkdownUrl("vbscript:msgbox(1)")).toBe(false);

    const html = renderSafeMarkdownHtml(
      [
        "# 接口说明",
        '<script>alert("xss")</script>',
        '<img src=x onerror="alert(1)">',
        "[恶意链接](javascript:alert(1))",
        "[安全文档](https://example.com/api)",
      ].join("\n\n"),
    );
    expect(html).not.toContain("<script>");
    expect(html).not.toContain("<img");
    expect(html).not.toContain("javascript:");
    expect(html).toContain("&lt;script&gt;");
    expect(html).toContain('href="https://example.com/api"');
  });

  it("Raw 请求体启用 fillHeight 全高 Flex 适配并支持内置动态变量高亮与悬停提示", async () => {
    const req = makeRequest({
      name: "全高编辑测试",
      method: "POST",
      url: "https://api.example.com/events",
      body: {
        type: "raw",
        content_type: "application/json",
        text: '{"eventId":"{{$uuid}}","at":{{$timestamp}}}',
      },
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^POST\s+全高编辑测试$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "请求体" }));

    const bodyEditor = screen.getByTestId("raw-body-editor");
    expect(bodyEditor).toHaveAttribute("data-fill-height", "true");
    expect(bodyEditor.className).toContain("fill-height");
    expect(bodyEditor.closest(".tab-content")?.className).toContain("tab-content-fill");

    // Inline dynamic variable token in CodeMirror uses fixed viewport coordinates (not clipped by overflow:hidden)
    const uuidMark = within(bodyEditor).getByTestId("var-token-$uuid");
    expect(uuidMark).toHaveAttribute("data-var-status", "dynamic");

    // Simulate token near the middle of viewport -> opens fixed below token
    vi.spyOn(uuidMark, "getBoundingClientRect").mockReturnValue({
      top: 240,
      bottom: 258,
      left: 320,
      right: 400,
      width: 80,
      height: 18,
      x: 320,
      y: 240,
      toJSON: () => ({}),
    });
    fireEvent.mouseOver(uuidMark);
    const popover = within(bodyEditor).getByTestId("variable-preview-popover");
    expect(popover).toHaveTextContent("内置动态变量");
    expect(popover).toHaveTextContent("UUID v4");
    expect(popover.style.position).toBe("fixed");
    expect(popover.style.top).toBe("264px");
    expect(popover.style.left).toBe("320px");

    // Hovering over the popover itself must NOT re-anchor or move it
    fireEvent.mouseOver(popover);
    expect(popover.style.top).toBe("264px");
    expect(popover.style.left).toBe("320px");

    // Simulate token near bottom edge of viewport -> flips upward using `bottom`
    const bottomStyle = computeFixedPopoverStyle({
      top: window.innerHeight - 30,
      bottom: window.innerHeight - 12,
      left: window.innerWidth - 40,
      right: window.innerWidth - 10,
    });
    expect(bottomStyle.position).toBe("fixed");
    expect(bottomStyle.top).toBe("auto");
    expect(bottomStyle.bottom).toBe("36px");
    expect(Number.parseInt(String(bottomStyle.left), 10)).toBeLessThanOrEqual(
      Math.max(8, window.innerWidth - 328),
    );
  });

  it("激活 Request、Collection 与 Folder 的 description Markdown 编辑与零 XSS 静态预览并持久化", async () => {
    const req = makeRequest({
      name: "带说明请求",
      url: "https://api.example.com/docs",
      description: "## 概览\n初始说明",
    });
    const folder = makeFolder("文档目录", [makeRequestItem(req)], {
      description: "目录说明",
    });
    const col = makeCollection("文档集合", [folder], {
      description: "集合说明",
    });
    const backend = new MemoryBackend({ collections: [col] });
    await renderApp(backend);

    // 1. Request Markdown description toggle, XSS-safe preview, and save
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+带说明请求$/ }));
    expect(screen.getByTestId("description-dot")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "请求说明" }));
    const reqMdPanel = screen.getByTestId("request-markdown-panel");
    const reqMdTextarea = within(reqMdPanel).getByLabelText("请求说明");
    expect(reqMdTextarea).toHaveValue("## 概览\n初始说明");

    const xssMarkdown = [
      "## 接口用途",
      "- 支持 `Bearer` 鉴权",
      "",
      "| 字段 | 说明 |",
      "| --- | --- |",
      "| id | 用户编号 |",
      "",
      '<script>window.__pwned = true</script>',
      '<img src="x" onerror="window.__pwned = true">',
      "[危险点击](javascript:alert(1))",
      "[参考文档](https://example.com/docs)",
    ].join("\n");
    fireEvent.change(reqMdTextarea, { target: { value: xssMarkdown } });
    fireEvent.click(within(reqMdPanel).getByRole("button", { name: "预览" }));

    const preview = within(reqMdPanel).getByTestId("markdown-preview");
    expect(preview.querySelector("h2")?.textContent).toBe("接口用途");
    expect(preview.querySelector("table")).toBeTruthy();
    expect(preview.querySelector("script")).toBeNull();
    expect(preview.querySelector("img")).toBeNull();
    const links = preview.querySelectorAll("a");
    expect(links).toHaveLength(1);
    expect(links[0]).toHaveAttribute("href", "https://example.com/docs");
    expect(links[0]).toHaveAttribute("rel", "noopener noreferrer");
    expect(preview.textContent).toContain("危险点击");

    fireEvent.click(screen.getByRole("button", { name: "保存请求" }));
    await waitFor(() => expect(backend.callsFor("saveRequest")).toHaveLength(1));
    expect(backend.callsFor("saveRequest")[0].args[1]).toMatchObject({
      description: xssMarkdown,
    });

    // 2. Collection description Markdown edit + preview + save
    fireEvent.click(screen.getByRole("button", { name: "集合 文档集合" }));
    const colMdPanel = screen.getByTestId("container-markdown-panel");
    fireEvent.change(within(colMdPanel).getByLabelText("容器描述"), {
      target: { value: "### 集合概览\n**认证要求**：使用 `X-API-Key`" },
    });
    fireEvent.click(within(colMdPanel).getByRole("button", { name: "预览" }));
    const colPreview = within(colMdPanel).getByTestId("markdown-preview");
    expect(colPreview.querySelector("h3")?.textContent).toBe("集合概览");
    expect(colPreview.querySelector("strong")?.textContent).toBe("认证要求");
    fireEvent.click(screen.getByRole("button", { name: "保存集合" }));
    await waitFor(() => expect(backend.collections[0].description).toContain("### 集合概览"));

    // 3. Folder description Markdown edit + preview + save
    fireEvent.click(screen.getByRole("button", { name: "文件夹 文档目录" }));
    const folderMdPanel = screen.getByTestId("container-markdown-panel");
    fireEvent.change(within(folderMdPanel).getByLabelText("容器描述"), {
      target: { value: "> 目录级 Markdown 说明" },
    });
    fireEvent.click(within(folderMdPanel).getByRole("button", { name: "预览" }));
    expect(within(folderMdPanel).getByTestId("markdown-preview").querySelector("blockquote")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "保存文件夹" }));
    await waitFor(() => {
      expect(backend.callsFor("saveFolder")).toHaveLength(1);
      expect(backend.callsFor("saveFolder")[0].args[1]).toMatchObject({
        description: "> 目录级 Markdown 说明",
      });
    });
  });
});
