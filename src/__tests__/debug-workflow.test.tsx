import { EditorView } from "@codemirror/view";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import { ResponsePanel } from "../components/ResponsePanel";
import {
  makeCollection, makeEnvironment, makeFolder, makeHistoryEntry, makeRequest, makeRequestItem,
  makeResponse, makeResult,
} from "../test/fixtures";
import { MemoryBackend } from "../test/memoryBackend";

async function open(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
}

function click(name: string) {
  fireEvent.click(screen.getByRole("button", { name }));
}

function enter(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
}

function chooseOption(comboboxLabel: string, optionLabel: string | RegExp) {
  fireEvent.click(screen.getByRole("combobox", { name: comboboxLabel }));
  const listbox = screen.getByRole("listbox", { name: comboboxLabel });
  fireEvent.click(within(listbox).getByRole("option", { name: optionLabel }));
}

function enterCode(label: string, value: string) {
  const el = screen.getByLabelText(label);
  const view = EditorView.findFromDOM(el);
  if (!view) throw new Error(`CodeMirror EditorView not found for ${label}`);
  act(() => {
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: value } });
  });
}

function readCode(label: string): string {
  const el = screen.getByLabelText(label);
  const view = EditorView.findFromDOM(el);
  if (!view) throw new Error(`CodeMirror EditorView not found for ${label}`);
  return view.state.doc.toString();
}

describe("日常调试", () => {
  it("空工作区可直接试发；弹窗和输入法组合期间不会误发", async () => {
    const backend = new MemoryBackend({});
    await open(backend);
    fireEvent.keyDown(window, { key: "n", ctrlKey: true });
    const url = screen.getByLabelText("请求 URL");
    expect(url).toHaveFocus();
    fireEvent.keyDown(url, { key: "Enter" });
    expect(backend.callsFor("sendRequest")).toHaveLength(0);
    enter("请求 URL", "http://127.0.0.1/ping");
    fireEvent.keyDown(url, { key: "Enter", isComposing: true });
    fireEvent.keyDown(window, { key: "Enter", ctrlKey: true, repeat: true });
    click("导入 cURL");
    fireEvent.keyDown(window, { key: "Enter", ctrlKey: true });
    expect(backend.callsFor("sendRequest")).toHaveLength(0);
    click("关闭");
    fireEvent.keyDown(url, { key: "Enter" });
    expect(await screen.findByTestId("response-status")).toHaveTextContent("200");
    expect(backend.callsFor("sendRequest")[0].args[0]).toMatchObject({ collection_id: null });
    expect(backend.collections).toEqual([]);
  });

  it("临时请求保存完整副本，取消关闭保留草稿，重复保存不创建副本", async () => {
    const backend = new MemoryBackend({ collections: [makeCollection("本地", [])] });
    await open(backend);
    fireEvent.click(screen.getByRole("button", { name: /新建临时请求/ }));
    enter("请求名称", "健康检查");
    enter("请求 URL", "http://127.0.0.1/ping");
    enter("参数名 1", "version");
    fireEvent.keyDown(window, { key: "w", metaKey: true });
    expect(screen.getByRole("dialog")).toHaveTextContent("健康检查");
    click("取消");
    expect(screen.getByLabelText("参数名 1")).toHaveValue("version");
    fireEvent.keyDown(window, { key: "s", metaKey: true });
    const saveDialog = await screen.findByRole("dialog", { name: "保存请求到集合" });
    // Pressing Cmd+S again while save modal is open does not duplicate creation.
    fireEvent.keyDown(window, { key: "s", metaKey: true });
    fireEvent.click(within(saveDialog).getByRole("button", { name: "确认保存" }));
    await screen.findByRole("button", { name: "保存请求" });
    expect(backend.callsFor("createRequest")).toHaveLength(1);
    expect(backend.callsFor("saveRequest")).toHaveLength(0);
    expect(backend.collections[0].items[0]).toMatchObject({ query: [{ key: "version" }] });
  });

  it("搜索展开路径并恢复折叠状态，删除父文件夹关闭子请求，历史可按状态筛选", async () => {
    const request = makeRequest({ name: "用户详情", url: "/user/123" });
    const backend = new MemoryBackend({
      collections: [makeCollection("Demo", [makeFolder("账号", [makeRequestItem(request)])])],
      history: [makeHistoryEntry({ status_code: 503 }), makeHistoryEntry({ status_code: 204 })],
    });
    await open(backend);
    click("折叠 账号");
    enter("搜索集合", "USER/123");
    click("GET 用户详情");
    enter("搜索集合", "");
    expect(screen.queryByRole("button", { name: "GET 用户详情" })).toBeNull();
    click("更多操作 账号");
    fireEvent.click(screen.getByRole("menuitem", { name: "删除 账号" }));
    click("取消");
    expect(backend.callsFor("deleteFolder")).toHaveLength(0);
    click("更多操作 账号");
    fireEvent.click(screen.getByRole("menuitem", { name: "删除 账号" }));
    click("确认删除");
    await waitFor(() => expect(screen.queryByLabelText("请求 URL")).toBeNull());
    fireEvent.click(screen.getByRole("tab", { name: "历史" }));
    enter("搜索历史", "503");
    expect(screen.getByText(/状态 503/)).toBeInTheDocument();
    expect(screen.queryByText(/状态 204/)).toBeNull();
  });

  it("首页只列最近五条，搜索覆盖未展开的历史页，打开草稿不会发送", async () => {
    const history = Array.from({ length: 102 }, (_, i) => makeHistoryEntry({
      sent_at_ms: 1000 + i,
      request_path: `请求记录 ${i}`,
      request: makeRequest({ url: `/items/${i}` }),
    }));
    const backend = new MemoryBackend({ history });
    await open(backend);
    const recent = within(screen.getByRole("region", { name: "最近请求" })).getAllByRole("button");
    expect(recent).toHaveLength(5);
    expect(recent[0]).toHaveTextContent("请求记录 101");
    fireEvent.click(recent[0]);
    expect(screen.getByLabelText("请求 URL")).toHaveValue("/items/101");
    expect(backend.callsFor("sendRequest")).toHaveLength(0);
    fireEvent.click(screen.getByRole("tab", { name: "历史" }));
    expect(screen.queryByText("请求记录 0")).toBeNull();
    enter("搜索历史", "/items/0");
    expect(screen.getByText("请求记录 0")).toBeInTheDocument();
    enter("搜索历史", "");
    click("显示更多（剩余 2 条）");
    expect(screen.getByText("请求记录 0")).toBeInTheDocument();
  });

  it("保存完成时不覆盖期间输入的新内容", async () => {
    const request = makeRequest({ name: "接口" });
    const backend = new MemoryBackend({ collections: [makeCollection("Demo", [makeRequestItem(request)])] });
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    vi.spyOn(backend, "saveRequest").mockImplementationOnce(async (_, snapshot) => {
      await pending;
      return snapshot;
    });
    await open(backend);
    click("GET 接口");
    enter("请求 URL", "/saved");
    click("保存请求");
    enter("请求 URL", "/new");
    await act(async () => { finish(); await pending; });
    expect(await screen.findByTestId("app-notice")).toHaveTextContent("已保存请求");
    expect(screen.getByLabelText("请求 URL")).toHaveValue("/new");
    expect(screen.getByText("未保存修改")).toBeInTheDocument();
  });

  it("格式化仅调整空白，保留大整数、重复键、字符串转义及无法直接解析的模板", async () => {
    const backend = new MemoryBackend({});
    await open(backend);
    fireEvent.keyDown(window, { key: "n", ctrlKey: true });
    fireEvent.click(screen.getByRole("tab", { name: "请求体" }));
    chooseOption("请求体类型", /原始文本/);
    const raw = String.raw`{"id":9007199254740993,"id":1.00,"text":"a, \"b\" {{key}}","children":[{},[]]}`;
    enterCode("请求体内容", raw);
    click("格式化 JSON");
    const formatted = readCode("请求体内容");
    expect(formatted).toContain('\n  "id": 9007199254740993,\n  "id": 1.00,');
    expect(formatted).toContain(String.raw`"text": "a, \"b\" {{key}}"`);
    expect(JSON.parse(formatted)).toEqual(JSON.parse(raw));
    enterCode("请求体内容", '{"id":{{id}}}');
    click("格式化 JSON");
    expect(screen.getByRole("alert")).toHaveTextContent("已保留原文");
    expect(readCode("请求体内容")).toBe('{"id":{{id}}}');
  });

  it("选择上传文件并设置超时，发送携带完整草稿", async () => {
    const backend = new MemoryBackend({});
    backend.openFilePath = "C:/tmp/sample file.txt";
    await open(backend);
    fireEvent.keyDown(window, { key: "n", ctrlKey: true });
    enter("请求 URL", "http://127.0.0.1/upload");
    chooseOption("请求方法", "POST");
    fireEvent.click(screen.getByRole("tab", { name: "请求体" }));
    chooseOption("请求体类型", /multipart/);
    click("添加文件");
    enter("表单部分名称 1", "file");
    click("选择文件 1");
    await screen.findByDisplayValue(backend.openFilePath);
    fireEvent.click(screen.getByRole("tab", { name: "设置" }));
    enter("请求超时（毫秒）", "750");
    fireEvent.keyDown(window, { key: "Enter", ctrlKey: true });
    await screen.findByTestId("response-status");
    expect(backend.callsFor("sendRequest")[0].args[0]).toMatchObject({
      request: {
        timeout_ms: 750,
        body: { type: "multipart", parts: [{ key: "file", path: backend.openFilePath }] },
      },
    });
  });

  it("跨环境、跨标签保留编辑并重新遮罩，快捷保存失败后可重试", async () => {
    const dev = makeEnvironment("开发", [
      { key: "token", value: "private-value", enabled: true, secret: true },
    ]);
    const backend = new MemoryBackend({
      environments: [dev, makeEnvironment("生产", [])],
      collections: [makeCollection("Demo", [makeRequestItem(makeRequest())])],
    });
    const save = vi.spyOn(backend, "saveEnvironment").mockRejectedValueOnce(new Error("写入失败"));
    await open(backend);
    click("GET 示例请求");
    const tab = (name: string) => fireEvent.click(screen.getByRole("tab", { name }));
    tab("环境");
    click("选择环境 开发");
    click("显示变量值 1");
    enter("变量值 1", "new-value");
    enter("环境名称", "开发二");
    click("选择环境 生产");
    enter("环境名称", "生产二");
    tab("集合");
    tab("环境");
    expect(screen.getByLabelText("环境名称")).toHaveValue("生产二");
    click("选择环境 开发");
    expect(screen.getByLabelText("变量值 1")).toHaveValue("••••••••");
    const name = screen.getByLabelText("环境名称");
    fireEvent.keyDown(name, { key: "s", ctrlKey: true });
    expect(await screen.findByRole("alert")).toHaveTextContent("写入失败");
    expect(name).toHaveValue("开发二");
    expect(backend.callsFor("saveRequest")).toHaveLength(0);
    click("保存环境");
    await waitFor(() => expect(backend.environments[0].name).toBe("开发二"));
    expect(save).toHaveBeenCalledTimes(2);
    expect(backend.environments[0].variables[0].value).toBe("new-value");
  });

  it("响应按字面查找，循环定位和复制不会改动正文", async () => {
    const raw = "A.* [a.*] " + ".".repeat(10000);
    const response = makeResponse({ body_text: raw, body_json: undefined });
    const result = makeResult({ response });
    const writeText = vi.fn().mockResolvedValue(undefined);
    const original = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      render(<ResponsePanel state={{ loading: false, result, error: null, locallyCancelled: false }}
        onCancel={() => undefined} />);
      fireEvent.keyDown(window, { key: "f", ctrlKey: true });
      expect(screen.getByLabelText("查找响应正文")).toHaveFocus();
      enter("查找响应正文", "a.*");
      const body = screen.getByTestId("response-body");
      expect(body.querySelector("mark")?.textContent).toBe("A.*");
      click("上一个匹配");
      expect(body.querySelector("mark")?.textContent).toBe("a.*");
      expect(screen.getByText("2 / 2")).toBeInTheDocument();
      enter("查找响应正文", ".");
      expect(body.querySelectorAll("mark")).toHaveLength(1);
      expect(screen.getByText("1 / 10002")).toBeInTheDocument();
      expect(body.textContent).toBe(raw);
      click("复制正文");
      expect(await screen.findByText("已复制")).toBeInTheDocument();
      expect(writeText).toHaveBeenCalledWith(raw);
    } finally {
      if (original) Object.defineProperty(navigator, "clipboard", original);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  });
});
