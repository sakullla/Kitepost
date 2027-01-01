import { EditorView } from "@codemirror/view";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import App from "../App";
import { serializeBulkText } from "../components/KeyValueEditor";
import { makeCollection, makeEnvironment, makeFolder, makeRequest, makeRequestItem } from "../test/fixtures";
import { MemoryBackend } from "../test/memoryBackend";
import { THEME_CACHE_KEY } from "../theme";
import { formatUrlWithQuery, isCurlCommand, mergeLegacyUrlQuery, syncUrlToQuery } from "../urlQuery";
import { REDACTED_VALUE, getSafePreviewValue, resolveScopeMap } from "../variables";

afterEach(() => {
  window.localStorage.removeItem(THEME_CACHE_KEY);
  delete document.documentElement.dataset.theme;
  delete document.documentElement.dataset.themeMode;
});

async function renderApp(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
}

function readCmDoc(label: string): string {
  const el = screen.getByLabelText(label);
  const view = EditorView.findFromDOM(el);
  if (!view) throw new Error(`CodeMirror EditorView not found for ${label}`);
  return view.state.doc.toString();
}

function writeCmDoc(label: string, text: string) {
  const el = screen.getByLabelText(label);
  const view = EditorView.findFromDOM(el);
  if (!view) throw new Error(`CodeMirror EditorView not found for ${label}`);
  act(() => {
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
  });
}

function chooseOption(comboboxLabel: string, optionLabel: string | RegExp) {
  fireEvent.click(screen.getByRole("combobox", { name: comboboxLabel }));
  const listbox = screen.getByRole("listbox", { name: comboboxLabel });
  fireEvent.click(within(listbox).getByRole("option", { name: optionLabel }));
}

describe("R4 CodeMirror 6 代码编辑器接入（请求体与脚本）", () => {
  it("请求体接入 CodeMirror 6，支持 JSON/XML/HTML/文本预设、行号/折叠/查找、无损 JSON 格式化与明暗主题联动", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));
    fireEvent.click(screen.getByRole("tab", { name: "请求体" }));
    chooseOption("请求体类型", /原始文本/);

    const host = screen.getByTestId("raw-body-editor");
    expect(host).toHaveAttribute("data-language", "json");
    expect(host.querySelector(".cm-editor")).toBeTruthy();
    expect(host.querySelector(".cm-lineNumbers")).toBeTruthy();
    expect(host.querySelector(".cm-foldGutter")).toBeTruthy();

    // Lossless JSON formatting preserves big integers.
    writeCmDoc("请求体内容", '{"big":9007199254740993,"nested":{"ok":true}}');
    fireEvent.click(screen.getByRole("button", { name: "格式化 JSON" }));
    const formatted = readCmDoc("请求体内容");
    expect(formatted).toContain('"big": 9007199254740993');
    expect(formatted).toContain('\n  "nested": {\n    "ok": true\n  }');

    // Invalid JSON reports readable error and preserves text.
    writeCmDoc("请求体内容", '{"bad": }');
    fireEvent.click(screen.getByRole("button", { name: "格式化 JSON" }));
    expect(screen.getByRole("alert")).toHaveTextContent("已保留原文");
    expect(readCmDoc("请求体内容")).toBe('{"bad": }');

    // Preset buttons switch Content-Type and CodeMirror syntax language.
    fireEvent.click(screen.getByRole("button", { name: "XML" }));
    expect(screen.getByLabelText("请求体 Content-Type")).toHaveValue("application/xml");
    expect(host).toHaveAttribute("data-language", "xml");

    fireEvent.click(screen.getByRole("button", { name: "HTML" }));
    expect(screen.getByLabelText("请求体 Content-Type")).toHaveValue("text/html");
    expect(host).toHaveAttribute("data-language", "html");

    fireEvent.click(screen.getByRole("button", { name: "纯文本" }));
    expect(screen.getByLabelText("请求体 Content-Type")).toHaveValue("text/plain");
    expect(host).toHaveAttribute("data-language", "text");

    // In-editor search panel can be opened.
    fireEvent.click(screen.getByRole("button", { name: "查找请求体内容" }));
    expect(host.querySelector(".cm-search")).toBeTruthy();

    // Theme switch updates CodeMirror data-theme live.
    expect(host).toHaveAttribute("data-theme", "light");
    fireEvent.click(screen.getByTestId("theme-toggle")); // system -> light
    fireEvent.click(screen.getByTestId("theme-toggle")); // light -> dark
    await waitFor(() => {
      expect(host).toHaveAttribute("data-theme", "dark");
    });
  });

  it("脚本编辑器接入 CodeMirror 6 并支持 pm.* 快捷片段插入与保存发送", async () => {
    const req = makeRequest({ name: "脚本测试", url: "http://127.0.0.1/echo" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    const sendSpy = vi.spyOn(backend, "sendRequest");
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+脚本测试$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "脚本" }));

    // Pre-request script with snippet insertion
    fireEvent.click(screen.getByRole("button", { name: "添加前置脚本" }));
    fireEvent.click(screen.getByRole("button", { name: "设置环境变量" }));
    expect(readCmDoc("前置脚本 1")).toContain('pm.environment.set("key", "value")');

    // Post-response script with status 200 assertion snippet
    fireEvent.click(screen.getByRole("button", { name: "添加响应脚本" }));
    fireEvent.click(screen.getByRole("button", { name: "状态码 200 断言" }));
    expect(readCmDoc("响应脚本 1")).toContain("pm.test(");
    expect(readCmDoc("响应脚本 1")).toContain("pm.response.to.have.status(200)");

    // Script tab badge reflects 2 configured script events
    expect(screen.getByTestId("tab-badge-scripts")).toHaveTextContent("2");

    fireEvent.click(screen.getByRole("button", { name: "保存请求" }));
    await waitFor(() => {
      expect(backend.callsFor("saveRequest")).toHaveLength(1);
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");
    expect(sendSpy.mock.calls[0][0].request.scripts.events).toHaveLength(2);
  });

  it("焦点在请求体或脚本 CodeMirror 编辑器内按 Ctrl/⌘+Enter 触发全局发送且不插入空行", async () => {
    const req = makeRequest({
      name: "快捷键发送测试",
      method: "POST",
      url: "http://127.0.0.1/echo",
      body: { type: "raw", content_type: "application/json", text: '{"ok":true}' },
      scripts: {
        events: [{ stage: "pre_request", code: 'pm.variables.set("a", "1");' }],
      },
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    const sendSpy = vi.spyOn(backend, "sendRequest");
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^POST\s+快捷键发送测试$/ }));

    // 1. Focus raw body CodeMirror and press Ctrl+Enter -> sends without inserting blank line.
    fireEvent.click(screen.getByRole("tab", { name: "请求体" }));
    const bodyCm = screen.getByLabelText("请求体内容");
    fireEvent.keyDown(bodyCm, { key: "Enter", ctrlKey: true });
    await waitFor(() => {
      expect(sendSpy).toHaveBeenCalledTimes(1);
    });
    expect(readCmDoc("请求体内容")).toBe('{"ok":true}');

    // 2. Focus pre-request script CodeMirror and press Ctrl+Enter -> sends without inserting blank line.
    fireEvent.click(screen.getByRole("tab", { name: "脚本" }));
    const scriptCm = screen.getByLabelText("前置脚本 1");
    fireEvent.keyDown(scriptCm, { key: "Enter", ctrlKey: true });
    await waitFor(() => {
      expect(sendSpy).toHaveBeenCalledTimes(2);
    });
    expect(readCmDoc("前置脚本 1")).toBe('pm.variables.set("a", "1");');
  });
});

describe("R5 请求构建效率增强", () => {
  it("urlQuery 纯函数支持双向同步、保留禁用行、保留 {{变量}} 模板与 cURL 识别", () => {
    const first = syncUrlToQuery("https://example.com/items?page=1&tag={{envTag}}#top", []);
    expect(first.url).toBe("https://example.com/items#top");
    expect(first.query).toEqual([
      { key: "page", value: "1", enabled: true, secret: false },
      { key: "tag", value: "{{envTag}}", enabled: true, secret: false },
    ]);

    // Disable `page` row and format display URL.
    const withDisabled = [
      { ...first.query[0], enabled: false },
      first.query[1],
    ];
    expect(formatUrlWithQuery(first.url, withDisabled)).toBe(
      "https://example.com/items?tag={{envTag}}#top",
    );

    // Edit URL to append `&sort=asc`; disabled `page` stays preserved at index 0.
    const second = syncUrlToQuery(
      "https://example.com/items?tag={{envTag}}&sort=asc#top",
      withDisabled,
    );
    expect(second.query).toEqual([
      { key: "page", value: "1", enabled: false, secret: false },
      { key: "tag", value: "{{envTag}}", enabled: true, secret: false },
      { key: "sort", value: "asc", enabled: true, secret: false },
    ]);

    expect(isCurlCommand("curl -X POST https://127.0.0.1/echo")).toBe(true);
    expect(isCurlCommand("$ curl https://example.com")).toBe(true);
    expect(isCurlCommand("https://example.com/curl-docs")).toBe(false);

    // Secret query params are masked in URL display and preserved on URL edits (even with duplicate keys).
    const secretQuery = [
      { key: "api_key", value: "public-tag", enabled: true, secret: false },
      { key: "api_key", value: "TOP_SECRET_Q", enabled: true, secret: true },
      { key: "page", value: "1", enabled: true, secret: false },
    ];
    const maskedUrl = formatUrlWithQuery("https://example.com/api", secretQuery);
    expect(maskedUrl).toBe("https://example.com/api?api_key=public-tag&api_key=••••••••&page=1");
    expect(maskedUrl).not.toContain("TOP_SECRET_Q");

    const syncedSecret = syncUrlToQuery(
      "https://example.com/api?api_key=public-tag&api_key=••••••••&page=2",
      secretQuery,
    );
    expect(syncedSecret.query).toEqual([
      { key: "api_key", value: "public-tag", enabled: true, secret: false },
      { key: "api_key", value: "TOP_SECRET_Q", enabled: true, secret: true },
      { key: "page", value: "2", enabled: true, secret: false },
    ]);

    // Legacy raw query in url merges cleanly into query array.
    expect(mergeLegacyUrlQuery("https://example.com/items?a=1&b=2", [])).toEqual([
      { key: "a", value: "1", enabled: true, secret: false },
      { key: "b", value: "2", enabled: true, secret: false },
    ]);
  });

  it("敏感查询参数在 URL 输入框中自动遮罩，编辑其他查询参数不破坏原敏感值；遗留 URL 自带 query 同步展示且编辑无重复", async () => {
    const secretReq = makeRequest({
      name: "敏感查询",
      url: "https://example.com/search",
      query: [
        { key: "api_key", value: "SECRET_QUERY_VAL", enabled: true, secret: true },
        { key: "page", value: "1", enabled: true, secret: false },
      ],
    });
    const legacyReq = makeRequest({
      name: "遗留查询",
      url: "https://example.com/legacy?foo=bar&num=1",
      query: [],
    });
    const backend = new MemoryBackend({
      collections: [
        makeCollection("Demo", [makeRequestItem(secretReq), makeRequestItem(legacyReq)]),
      ],
    });
    const sendSpy = vi.spyOn(backend, "sendRequest");
    await renderApp(backend);

    // 1. Open request with secret query param: neither URL bar nor Params table leaks plaintext.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+敏感查询$/ }));
    const urlInput = screen.getByLabelText("请求 URL") as HTMLInputElement;
    expect(urlInput).toHaveValue("https://example.com/search?api_key=••••••••&page=1");
    expect(screen.getByLabelText("参数值 1")).toHaveValue("••••••••");
    expect(document.body.textContent).not.toContain("SECRET_QUERY_VAL");
    expect(urlInput.value).not.toContain("SECRET_QUERY_VAL");

    // Edit `page=2` in URL bar and send: original secret value is preserved in request.query!
    fireEvent.change(urlInput, {
      target: { value: "https://example.com/search?api_key=••••••••&page=2" },
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");
    expect(sendSpy.mock.calls[0][0].request.query).toEqual([
      { key: "api_key", value: "SECRET_QUERY_VAL", enabled: true, secret: true },
      { key: "page", value: "2", enabled: true, secret: false },
    ]);

    // 2. Open legacy request whose `url` embeds `?foo=bar&num=1`: displayed in table without marking dirty.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+遗留查询$/ }));
    expect(screen.queryByText("未保存修改")).not.toBeInTheDocument();
    expect(screen.getByLabelText("参数名 1")).toHaveValue("foo");
    expect(screen.getByLabelText("参数值 1")).toHaveValue("bar");
    expect(screen.getByLabelText("参数名 2")).toHaveValue("num");
    expect(screen.getByTestId("tab-badge-params")).toHaveTextContent("2");

    // Unchecking `foo` strips legacy `?query` from `draft.url` and updates URL immediately.
    fireEvent.click(screen.getByLabelText("启用参数 1"));
    expect(screen.getByLabelText("请求 URL")).toHaveValue("https://example.com/legacy?num=1");
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await waitFor(() => expect(sendSpy).toHaveBeenCalledTimes(2));
    expect(sendSpy.mock.calls[1][0].request.url).toBe("https://example.com/legacy");
    expect(sendSpy.mock.calls[1][0].request.query).toEqual([
      { key: "foo", value: "bar", enabled: false, secret: false },
      { key: "num", value: "1", enabled: true, secret: false },
    ]);
  });

  it("KeyValueEditor 含空行时进入批量编辑按原始下标校验敏感显隐，不泄露未显示的敏感行明文", async () => {
    // Unit counterexample: [empty, S1(revealed), S2(masked)]
    const serialized = serializeBulkText(
      [
        { key: "", value: "", enabled: true, secret: false },
        { key: "S1", value: "v1", enabled: true, secret: true },
        { key: "S2", value: "v2", enabled: true, secret: true },
      ],
      ":",
      new Set([1]),
    );
    expect(serialized).toBe("S1: v1\nS2: ••••••••");
    expect(serialized).not.toContain("v2");

    // UI verification with actual empty row + two secret rows + table cell layout check
    const req = makeRequest({
      name: "空行敏感测试",
      url: "http://127.0.0.1/headers",
      headers: [
        { key: "", value: "", enabled: true, secret: false },
        { key: "S1", value: "secret-v1", enabled: true, secret: true },
        { key: "S2", value: "secret-v2", enabled: true, secret: true },
      ],
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+空行敏感测试$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "请求头" }));

    // Table actions live in inner `.kv-actions-inline` wrapper rather than flexing `<td>`.
    expect(document.querySelector("td.kv-actions-cell > .kv-actions-inline")).toBeTruthy();
    expect(document.querySelector("td.kv-check-cell")).toBeTruthy();

    // Reveal ONLY S1 (row 2, 0-based index 1) then enter bulk edit.
    fireEvent.click(screen.getByRole("button", { name: "显示请求头值 2" }));
    expect(screen.getByLabelText("请求头值 2")).toHaveValue("secret-v1");
    expect(screen.getByLabelText("请求头值 3")).toHaveValue("••••••••");

    fireEvent.click(screen.getByRole("button", { name: "批量编辑请求头" }));
    const bulkTextarea = screen.getByLabelText("批量编辑请求头文本") as HTMLTextAreaElement;
    expect(bulkTextarea.value).toContain("S1: secret-v1");
    expect(bulkTextarea.value).toContain("S2: ••••••••");
    expect(bulkTextarea.value).not.toContain("secret-v2");

    // Applying bulk edit keeps S2's real secret value intact.
    fireEvent.click(screen.getByRole("button", { name: "应用并返回表格" }));
    fireEvent.click(screen.getByRole("button", { name: "显示请求头值 2" }));
    expect(screen.getByLabelText("请求头值 2")).toHaveValue("secret-v2");
  });

  it("URL 与 Query 参数表双向同步并保留禁用行与 {{变量}}，发送时不重复拼接参数", async () => {
    const backend = new MemoryBackend({});
    const sendSpy = vi.spyOn(backend, "sendRequest");
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));
    const urlInput = screen.getByLabelText("请求 URL");

    fireEvent.change(urlInput, {
      target: { value: "https://example.com/items?page=1&tag={{envTag}}" },
    });

    // Params tab shows both params and badge = 2
    expect(screen.getByLabelText("参数名 1")).toHaveValue("page");
    expect(screen.getByLabelText("参数值 1")).toHaveValue("1");
    expect(screen.getByLabelText("参数名 2")).toHaveValue("tag");
    expect(screen.getByLabelText("参数值 2")).toHaveValue("{{envTag}}");
    expect(screen.getByTestId("tab-badge-params")).toHaveTextContent("2");

    // Uncheck `page`: URL removes `page=1` while table keeps disabled `page` row.
    fireEvent.click(screen.getByLabelText("启用参数 1"));
    expect(urlInput).toHaveValue("https://example.com/items?tag={{envTag}}");
    expect(screen.getByLabelText("参数名 1")).toHaveValue("page");
    expect(screen.getByLabelText("启用参数 1")).not.toBeChecked();
    expect(screen.getByTestId("tab-badge-params")).toHaveTextContent("1");

    // Send carries clean base URL + query array (no duplicated query string).
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");
    const sentReq = sendSpy.mock.calls[0][0].request;
    expect(sentReq.url).toBe("https://example.com/items");
    expect(sentReq.query).toEqual([
      { key: "page", value: "1", enabled: false, secret: false },
      { key: "tag", value: "{{envTag}}", enabled: true, secret: false },
    ]);
  });

  it("URL 栏粘贴 cURL 命令自动提示并一键解析导入，含不支持选项时仍触发警告并阻止发送", async () => {
    const backend = new MemoryBackend({});
    backend.importCurlResult = {
      request: makeRequest({
        name: "Echo",
        method: "POST",
        url: "https://127.0.0.1:8787/echo",
        headers: [{ key: "X-Demo", value: "1", enabled: true, secret: false }],
        body: { type: "raw", content_type: "application/json", text: '{"ok":true}' },
      }),
      warnings: [{ option: "-L", reason: "无法等价表示重定向选项" }],
      blocked: true,
    };
    const importSpy = vi.spyOn(backend, "importCurl");
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));
    const urlInput = screen.getByLabelText("请求 URL");

    fireEvent.paste(urlInput, {
      clipboardData: {
        getData: () =>
          `curl -L -X POST https://127.0.0.1:8787/echo -H "X-Demo: 1" -d '{"ok":true}'`,
      },
    });

    const banner = await screen.findByTestId("curl-paste-banner");
    expect(banner).toHaveTextContent("检测到 cURL 命令");
    fireEvent.click(within(banner).getByRole("button", { name: "解析并载入" }));

    await waitFor(() => {
      expect(importSpy).toHaveBeenCalledTimes(1);
      expect(screen.getByRole("combobox", { name: "请求方法" })).toHaveAttribute("data-value", "POST");
    });
    expect(screen.getByLabelText("请求 URL")).toHaveValue("https://127.0.0.1:8787/echo");
    expect(screen.getByTestId("curl-warnings")).toHaveTextContent("-L");
    expect(screen.getByRole("button", { name: "发送" })).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "确认警告并解除阻止" }));
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();
  });

  it("请求头支持补全建议、Bulk Edit（保护未显式显示敏感值）与行重排（敏感显隐不错位）", async () => {
    const req = makeRequest({
      name: "头测试",
      url: "http://127.0.0.1/headers",
      headers: [
        { key: "X-First", value: "secret-1", enabled: true, secret: true },
        { key: "X-Second", value: "secret-2", enabled: true, secret: true },
        { key: "Content-Type", value: "application/json", enabled: true, secret: false },
      ],
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+头测试$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "请求头" }));

    // Common header datalist suggestions exist.
    const headerInput = screen.getByLabelText("请求头名 3");
    const nameListId = headerInput.getAttribute("list");
    expect(nameListId).toBeTruthy();
    expect(document.querySelector(`datalist#${CSS.escape(nameListId!)} option[value="Content-Type"]`)).toBeTruthy();

    const valueInput = screen.getByLabelText("请求头值 3");
    const valListId = valueInput.getAttribute("list");
    expect(valListId).toBeTruthy();
    expect(document.querySelector(`datalist#${CSS.escape(valListId!)} option[value="application/json"]`)).toBeTruthy();

    // Reveal row 2 (X-Second) and move it UP to row 1: reveal must follow X-Second, NOT leak X-First!
    fireEvent.click(screen.getByRole("button", { name: "显示请求头值 2" }));
    expect(screen.getByLabelText("请求头值 2")).toHaveValue("secret-2");
    expect(screen.getByLabelText("请求头值 1")).toHaveValue("••••••••");

    fireEvent.click(screen.getByRole("button", { name: "上移请求头 2" }));
    expect(screen.getByLabelText("请求头名 1")).toHaveValue("X-Second");
    expect(screen.getByLabelText("请求头值 1")).toHaveValue("secret-2");
    expect(screen.getByLabelText("请求头名 2")).toHaveValue("X-First");
    expect(screen.getByLabelText("请求头值 2")).toHaveValue("••••••••");

    // Bulk Edit keeps masked secret hidden and round-trips new & disabled lines cleanly.
    fireEvent.click(screen.getByRole("button", { name: "批量编辑请求头" }));
    const bulkTextarea = screen.getByLabelText("批量编辑请求头文本") as HTMLTextAreaElement;
    expect(bulkTextarea.value).toContain("X-First: ••••••••");
    expect(bulkTextarea.value).not.toContain("secret-1");

    fireEvent.change(bulkTextarea, {
      target: {
        value: `${bulkTextarea.value}\nX-Custom: abc\n// X-Disabled: off`,
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "应用并返回表格" }));

    expect(screen.getByLabelText("请求头名 4")).toHaveValue("X-Custom");
    expect(screen.getByLabelText("请求头值 4")).toHaveValue("abc");
    expect(screen.getByLabelText("请求头名 5")).toHaveValue("X-Disabled");
    expect(screen.getByLabelText("启用请求头 5")).not.toBeChecked();

    // Verify original secret-1 was NOT overwritten by mask glyphs!
    fireEvent.click(screen.getByRole("button", { name: "显示请求头值 2" }));
    expect(screen.getByLabelText("请求头值 2")).toHaveValue("secret-1");
  });

  it("支持 Binary 请求体、Auth 显隐切换、Tab 配置标记与单请求网络/Cookie 覆盖持久化", async () => {
    const req = makeRequest({ name: "上传与覆盖", method: "POST", url: "https://127.0.0.1/bin" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
    });
    backend.openFilePath = "/tmp/payload.bin";
    const sendSpy = vi.spyOn(backend, "sendRequest");
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^POST\s+上传与覆盖$/ }));

    // Binary body
    fireEvent.click(screen.getByRole("tab", { name: "请求体" }));
    chooseOption("请求体类型", /二进制文件/);
    fireEvent.click(screen.getByRole("button", { name: "选择二进制文件" }));
    await waitFor(() => {
      expect(screen.getByLabelText("二进制文件路径")).toHaveValue("/tmp/payload.bin");
    });
    fireEvent.change(screen.getByLabelText("二进制 Content-Type"), {
      target: { value: "application/octet-stream" },
    });
    expect(screen.getByTestId("tab-dot-body")).toBeInTheDocument();

    // Auth show/hide toggle for Bearer, Basic, API Key
    fireEvent.click(screen.getByRole("tab", { name: "鉴权" }));
    chooseOption("鉴权类型", /Bearer Token/);
    const tokenInput = screen.getByLabelText("Bearer Token");
    expect(tokenInput).toHaveAttribute("type", "password");
    fireEvent.change(tokenInput, { target: { value: "my-token" } });
    fireEvent.click(screen.getByRole("button", { name: "显示 Bearer Token" }));
    expect(screen.getByLabelText("Bearer Token")).toHaveAttribute("type", "text");
    fireEvent.click(screen.getByRole("button", { name: "隐藏 Bearer Token" }));
    expect(screen.getByLabelText("Bearer Token")).toHaveAttribute("type", "password");
    expect(screen.getByTestId("tab-dot-auth")).toBeInTheDocument();

    // Per-request HTTP transport & Cookie overrides
    fireEvent.click(screen.getByRole("tab", { name: "设置" }));
    chooseOption("单请求跟随重定向", /关闭/);
    chooseOption("单请求 TLS 校验", /跳过校验/);
    chooseOption("单请求自动发送 Cookie", "关闭");
    chooseOption("单请求代理模式", /自定义代理/);
    fireEvent.change(screen.getByLabelText("单请求代理 URL"), {
      target: { value: "socks5://127.0.0.1:1080" },
    });
    expect(screen.getByTestId("tls-skip-warning")).toHaveTextContent("已跳过 TLS 校验");
    expect(screen.getByTestId("tab-dot-settings")).toBeInTheDocument();

    // Save request, close tab, re-open from collection -> http_options must be preserved!
    fireEvent.click(screen.getByRole("button", { name: "保存请求" }));
    await waitFor(() => {
      expect(backend.callsFor("saveRequest")).toHaveLength(1);
    });
    fireEvent.click(screen.getByRole("button", { name: "关闭标签 上传与覆盖" }));
    fireEvent.click(screen.getByRole("button", { name: /^POST\s+上传与覆盖$/ }));
    expect(screen.getByTestId("tls-skip-warning")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await screen.findByTestId("response-status");
    const sent = sendSpy.mock.calls[0][0].request;
    expect(sent.body).toEqual({
      type: "binary",
      path: "/tmp/payload.bin",
      content_type: "application/octet-stream",
    });
    expect(sent.http_options).toMatchObject({
      follow_redirects: false,
      verify_tls: false,
      auto_send_cookies: false,
      proxy: { mode: "custom", url: "socks5://127.0.0.1:1080" },
    });
  });
});

describe("R6 变量智能提示、悬停预览与独立环境管理视图", () => {
  it("resolveScopeMap 遵守作用域优先级并对间接引用敏感变量进行脱敏污染传播", () => {
    const col = makeCollection("Col", [], {
      variables: [
        { key: "baseUrl", value: "http://col.local", enabled: true, secret: false },
        { key: "onlyCol", value: "col-val", enabled: true, secret: false },
      ],
    });
    const folder = makeFolder("Sub", [], {
      variables: [{ key: "baseUrl", value: "http://folder.local", enabled: true, secret: false }],
    });
    const env = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://127.0.0.1:8787", enabled: true, secret: false },
      { key: "apiKey", value: "SECRET_VAL", enabled: true, secret: true },
      { key: "authHeader", value: "Bearer {{apiKey}}", enabled: true, secret: false },
    ]);

    const scope = resolveScopeMap({
      environments: [env],
      activeEnvironmentId: env.id,
      collection: col,
      folders: [folder],
    });

    expect(scope.get("baseUrl")?.sourceKind).toBe("environment");
    expect(getSafePreviewValue(scope.get("baseUrl")!)).toEqual({
      text: "http://127.0.0.1:8787",
      redacted: false,
    });
    expect(scope.get("onlyCol")?.sourceKind).toBe("collection");

    // Direct secret & indirect secret-referencing variable are BOTH redacted!
    expect(getSafePreviewValue(scope.get("apiKey")!)).toEqual({
      text: REDACTED_VALUE,
      redacted: true,
    });
    expect(getSafePreviewValue(scope.get("authHeader")!)).toEqual({
      text: REDACTED_VALUE,
      redacted: true,
    });
    expect(scope.get("authHeader")?.resolvedValue).not.toContain("SECRET_VAL");
  });

  it("变量高亮、{{ 补全、悬停安全预览与缺失变量一键跳转补充", async () => {
    const dev = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://127.0.0.1:8787", enabled: true, secret: false },
      { key: "apiKey", value: "SECRET_VAL", enabled: true, secret: true },
    ]);
    const req = makeRequest({
      name: "安全接口",
      url: "{{baseUrl}}/secure",
      headers: [{ key: "X-Api-Key", value: "{{apiKey}}", enabled: true, secret: false }],
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
      environments: [dev],
      settings: { active_environment_id: dev.id },
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+安全接口$/ }));

    // Zero .var-chips-row below inputs — highlighting is inline inside the mirror backdrop.
    expect(document.querySelector(".var-chips-row")).toBeNull();

    // URL inline token for baseUrl is resolved; hover reveals actual URL and source.
    const baseUrlToken = screen.getByTestId("var-token-baseUrl");
    expect(baseUrlToken).toHaveAttribute("data-var-status", "resolved");
    expect(baseUrlToken).toHaveAttribute("data-var-secret", "false");
    fireEvent.mouseEnter(baseUrlToken);
    const popover = screen.getByTestId("variable-preview-popover");
    expect(popover).toHaveTextContent("http://127.0.0.1:8787");
    expect(popover).toHaveTextContent("环境 · 开发");
    fireEvent.mouseLeave(baseUrlToken);

    // Header inline token for secret apiKey is secret; hover redacts and NEVER exposes SECRET_VAL.
    fireEvent.click(screen.getByRole("tab", { name: "请求头" }));
    const apiKeyToken = screen.getByTestId("var-token-apiKey");
    expect(apiKeyToken).toHaveAttribute("data-var-status", "secret");
    expect(apiKeyToken).toHaveAttribute("data-var-secret", "true");
    fireEvent.mouseEnter(apiKeyToken);
    const secretPopover = screen.getByTestId("variable-preview-popover");
    expect(secretPopover).toHaveTextContent(REDACTED_VALUE);
    expect(secretPopover).toHaveTextContent("敏感");
    expect(document.body.textContent).not.toContain("SECRET_VAL");

    // Autocomplete triggered on `{{` in URL input; Enter selects variable without sending!
    const urlInput = screen.getByLabelText("请求 URL") as HTMLInputElement;
    fireEvent.change(urlInput, { target: { value: "{{ba", selectionStart: 4 } });
    const listbox = await screen.findByRole("listbox", { name: "变量补全" });
    expect(within(listbox).getByText("{{baseUrl}}")).toBeInTheDocument();
    fireEvent.keyDown(urlInput, { key: "Enter" });
    expect(urlInput).toHaveValue("{{baseUrl}}");
    expect(backend.callsFor("sendRequest")).toHaveLength(0);

    // Missing variable shows inline missing highlight & "去环境添加" jumps directly to EnvironmentWorkspace!
    fireEvent.change(urlInput, { target: { value: "{{baseUrl}}/{{missingVar}}" } });
    const missingToken = screen.getByTestId("var-token-missingVar");
    expect(missingToken).toHaveAttribute("data-var-status", "missing");
    fireEvent.mouseEnter(missingToken);
    fireEvent.click(screen.getByRole("button", { name: "去环境添加" }));

    expect(await screen.findByLabelText("环境设置")).toBeInTheDocument();
    expect(screen.getByLabelText("环境名称")).toHaveValue("开发");
    expect(screen.getByLabelText("变量名 3")).toHaveValue("missingVar");
  });

  it("Raw 请求体 CodeMirror 编辑器支持内联变量安全悬停/聚焦预览（敏感脱敏）与缺失变量一键跳转添加", async () => {
    const dev = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://127.0.0.1:8787", enabled: true, secret: false },
      { key: "apiKey", value: "BODY_SECRET_VALUE", enabled: true, secret: true },
    ]);
    const req = makeRequest({
      name: "请求体变量",
      method: "POST",
      url: "http://127.0.0.1:8787/echo",
      body: {
        type: "raw",
        content_type: "application/json",
        text: '{"host":"{{baseUrl}}","token":"{{apiKey}}","extra":"{{missingBodyVar}}"}',
      },
    });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
      environments: [dev],
      settings: { active_environment_id: dev.id },
    });
    await renderApp(backend);

    fireEvent.click(screen.getByRole("button", { name: /^POST\s+请求体变量$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "请求体" }));

    const bodyHost = screen.getByTestId("raw-body-editor");
    expect(bodyHost.querySelector(".var-chips-row")).toBeNull();

    // 1. Defined non-secret variable preview inside raw body editor via inline CodeMirror mark.
    const baseToken = within(bodyHost).getByTestId("var-token-baseUrl");
    expect(baseToken).toHaveAttribute("data-var-status", "resolved");
    expect(baseToken).toHaveAttribute("data-var-secret", "false");
    fireEvent.mouseOver(baseToken);
    const basePopover = within(bodyHost).getByTestId("variable-preview-popover");
    expect(basePopover).toHaveTextContent("http://127.0.0.1:8787");
    expect(basePopover).toHaveTextContent("环境 · 开发");

    // 2. Defined secret variable preview redacts value and NEVER exposes BODY_SECRET_VALUE.
    const secretToken = within(bodyHost).getByTestId("var-token-apiKey");
    expect(secretToken).toHaveAttribute("data-var-status", "secret");
    expect(secretToken).toHaveAttribute("data-var-secret", "true");
    fireEvent.mouseOver(secretToken);
    const secretPopover = within(bodyHost).getByTestId("variable-preview-popover");
    expect(secretPopover).toHaveTextContent(REDACTED_VALUE);
    expect(secretPopover).toHaveTextContent("敏感");
    expect(document.body.textContent).not.toContain("BODY_SECRET_VALUE");

    // 3. Missing variable inline mark allows jumping directly to EnvironmentWorkspace to add it.
    const missingToken = within(bodyHost).getByTestId("var-token-missingBodyVar");
    expect(missingToken).toHaveAttribute("data-var-status", "missing");
    fireEvent.mouseOver(missingToken);
    fireEvent.click(within(bodyHost).getByRole("button", { name: "去环境添加" }));

    expect(await screen.findByLabelText("环境设置")).toBeInTheDocument();
    expect(screen.getByLabelText("环境名称")).toHaveValue("开发");
    expect(screen.getByLabelText("变量名 3")).toHaveValue("missingBodyVar");
  });

  it("主区环境视图支持搜索（不泄露隐藏敏感值）、批量编辑、复制、切走自动重遮罩与顶栏只读变量快查", async () => {
    const dev = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://127.0.0.1:8787", enabled: true, secret: false },
      { key: "apiKey", value: "TOP_SECRET_999", enabled: true, secret: true },
    ]);
    const req = makeRequest({ name: "探针", url: "{{baseUrl}}/ping" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeRequestItem(req)])],
      environments: [dev],
      settings: { active_environment_id: dev.id },
    });
    await renderApp(backend);

    // Topbar quick variable viewer (read-only + redacted)
    fireEvent.click(screen.getByRole("button", { name: "快速查看当前环境变量" }));
    const quickVars = screen.getByTestId("quick-vars-popover");
    expect(quickVars).toHaveTextContent("baseUrl");
    expect(quickVars).toHaveTextContent("http://127.0.0.1:8787");
    expect(quickVars).toHaveTextContent("apiKey");
    expect(quickVars).toHaveTextContent(REDACTED_VALUE);
    expect(quickVars.textContent).not.toContain("TOP_SECRET_999");

    // Jump into main workspace editor from quick viewer
    fireEvent.click(within(quickVars).getByRole("button", { name: "在主区编辑" }));
    expect(await screen.findByLabelText("环境设置")).toBeInTheDocument();

    // Search must NOT match hidden secret values (no oracle leak)
    fireEvent.change(screen.getByLabelText("搜索环境变量"), { target: { value: "TOP_SECRET_999" } });
    expect(screen.getByText("没有匹配的变量")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("搜索环境变量"), { target: { value: "apiKey" } });
    expect(screen.getByLabelText("变量名 2")).toHaveValue("apiKey");
    fireEvent.change(screen.getByLabelText("搜索环境变量"), { target: { value: "" } });

    // Reveal secret, edit & save, switch to request tab and back -> secret automatically re-masked!
    fireEvent.click(screen.getByRole("button", { name: "显示变量值 2" }));
    expect(screen.getByLabelText("变量值 2")).toHaveValue("TOP_SECRET_999");
    fireEvent.click(screen.getByRole("button", { name: "保存环境" }));
    await waitFor(() => expect(backend.callsFor("saveEnvironment")).toHaveLength(1));

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+探针$/ }));
    fireEvent.click(screen.getByRole("tab", { name: /开发/ }));
    expect(screen.getByLabelText("变量值 2")).toHaveValue("••••••••");

    // Duplicate environment from EnvironmentWorkspace
    fireEvent.click(screen.getByRole("button", { name: "复制环境" }));
    await waitFor(() => {
      expect(backend.environments.some((env) => env.name === "开发 副本")).toBe(true);
    });
    expect(screen.getByLabelText("环境名称")).toHaveValue("开发 副本");
  });
});
