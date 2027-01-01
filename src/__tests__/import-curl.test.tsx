import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import { MemoryBackend } from "../test/memoryBackend";
import {
  makeCollection,
  makeEnvironment,
  makeRequest,
  makeRequestItem,
} from "../test/fixtures";

async function renderApp(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
}

function setupBackend() {
  const request = makeRequest({
    name: "登录",
    method: "POST",
    url: "{{baseUrl}}/login",
    headers: [{ key: "X-Client", value: "{{client}}", enabled: true, secret: false }],
  });
  const collection = makeCollection("Demo", [makeRequestItem(request)], {
    variables: [
      { key: "client", value: "demo-client", enabled: true, secret: false },
      { key: "apiSecret", value: "super-secret-value", enabled: true, secret: true },
    ],
  });
  const environment = makeEnvironment("开发", [
    { key: "baseUrl", value: "http://127.0.0.1:3000", enabled: true, secret: false },
  ]);
  return { backend: new MemoryBackend({ collections: [collection], environments: [environment] }), collection };
}

describe("导入导出与 cURL", () => {
  it("导入展示成功项与带路径/原因的警告，损坏与同名冲突有明确提示", async () => {
    const { backend } = setupBackend();
    const imported = makeCollection("导入集合", []);
    const importSpy = vi.spyOn(backend, "importPostmanText");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "导入/导出" }));

    importSpy.mockImplementationOnce(async () => {
      backend.collections.push(imported);
      return {
        kind: "collection",
        collection: imported,
        warnings: [
          { path: "item[0].request.body.options", reason: "不支持的 body 选项" },
          { path: "item[1].event[0]", reason: "无法转换的脚本事件" },
        ],
        saved: true,
      };
    });

    fireEvent.change(screen.getByLabelText("Postman JSON 文本"), {
      target: { value: '{"info":{"name":"导入集合"},"item":[]}' },
    });
    fireEvent.click(screen.getByRole("button", { name: "导入 Postman 文本" }));

    expect(await screen.findByTestId("import-success")).toHaveTextContent("集合「导入集合」");
    const warnings = screen.getByTestId("import-warnings");
    expect(warnings).toHaveTextContent("item[0].request.body.options");
    expect(warnings).toHaveTextContent("不支持的 body 选项");
    expect(warnings).toHaveTextContent("item[1].event[0]");
    expect(warnings).toHaveTextContent("无法转换的脚本事件");

    importSpy.mockRejectedValueOnce({
      kind: "conflict",
      message: "已存在同名集合: Demo",
    });
    fireEvent.click(screen.getByRole("button", { name: "导入 Postman 文本" }));
    expect(await screen.findByTestId("import-error")).toHaveTextContent("同名冲突");
    expect(screen.getByTestId("import-error")).toHaveTextContent("已存在同名集合: Demo");

    importSpy.mockRejectedValueOnce({
      kind: "corrupt_data",
      message: "JSON 解析失败: unexpected token",
    });
    fireEvent.click(screen.getByRole("button", { name: "导入 Postman 文本" }));
    expect(await screen.findByTestId("import-error")).toHaveTextContent(
      "文件损坏或格式非法",
    );
    expect(screen.getByTestId("import-error")).toHaveTextContent("JSON 解析失败");

    // File import path
    backend.openFilePath = "C:/tmp/env.json";
    fireEvent.click(screen.getByRole("button", { name: "从文件导入环境" }));
    await waitFor(() => {
      expect(backend.callsFor("pickOpenFile")).toHaveLength(1);
      expect(backend.callsFor("importEnvironmentFile")[0]?.args[0]).toBe("C:/tmp/env.json");
    });
  });

  it("导出默认不含敏感明文，保留变量引用，并可通过保存对话框写入文件", async () => {
    const { backend, collection } = setupBackend();
    const exportSpy = vi.spyOn(backend, "exportCollection");
    const writeSpy = vi.spyOn(backend, "writeTextFile");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "导入/导出" }));

    expect(screen.getByLabelText("导出包含敏感明文")).not.toBeChecked();
    fireEvent.click(screen.getByRole("button", { name: "导出集合" }));

    expect(await screen.findByTestId("export-preview")).toBeInTheDocument();
    expect(exportSpy).toHaveBeenCalledTimes(1);
    expect(exportSpy.mock.calls[0][0]).toBe(collection.id);
    expect(exportSpy.mock.calls[0][1]).toBe(false);
    const exportContent = (screen.getByLabelText("导出内容") as HTMLTextAreaElement).value;
    expect(exportContent).toContain('"includeSecrets":false');
    expect(exportContent).not.toContain("super-secret-value");

    fireEvent.click(screen.getByRole("button", { name: "保存导出文件" }));
    await waitFor(() => {
      expect(writeSpy).toHaveBeenCalledTimes(1);
    });
    const exportCall = backend.callsFor("pickSaveFile")[0];
    expect(exportCall).toBeTruthy();
    expect(backend.exportedFiles).toHaveLength(1);
    expect(await screen.findByText(/已导出到/)).toBeInTheDocument();

    // Explicit opt-in includes secrets.
    fireEvent.click(screen.getByLabelText("导出包含敏感明文"));
    fireEvent.click(screen.getByRole("button", { name: "导出集合" }));
    await waitFor(() => {
      expect(exportSpy).toHaveBeenCalledTimes(2);
    });
    expect(exportSpy.mock.calls[1][1]).toBe(true);
    await screen.findByTestId("export-preview");
    fireEvent.click(screen.getByLabelText("导出包含敏感明文"));
    expect(screen.queryByTestId("export-preview")).toBeNull();
    fireEvent.click(screen.getByLabelText("导出包含敏感明文"));
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    fireEvent.click(screen.getByRole("button", { name: "导入/导出" }));
    expect(screen.getByLabelText("导出包含敏感明文")).not.toBeChecked();
    expect(screen.queryByTestId("export-preview")).toBeNull();
  });

  it("cURL 导入警告持续展示并在确认前阻止发送", async () => {
    const { backend } = setupBackend();
    const curlRequest = makeRequest({
      name: "cURL 请求",
      method: "POST",
      url: "http://example.test/api",
      body: { type: "raw", content_type: "application/json", text: '{"a":1}' },
    });
    backend.importCurlResult = {
      request: curlRequest,
      warnings: [
        { option: "--location", reason: "无法等价表示重定向行为" },
        { option: "@file", reason: "不会读取本地文件内容" },
      ],
      blocked: true,
    };
    const sendSpy = vi.spyOn(backend, "sendRequest");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "导入 cURL" }));
    fireEvent.change(screen.getByLabelText("cURL 命令"), {
      target: { value: "curl -L --data @file.json http://example.test/api" },
    });
    fireEvent.click(screen.getByRole("button", { name: "解析并载入" }));

    expect(await screen.findByLabelText("请求名称")).toHaveValue("cURL 请求");
    const warnings = screen.getByTestId("curl-warnings");
    expect(warnings).toHaveTextContent("--location");
    expect(warnings).toHaveTextContent("无法等价表示重定向行为");
    expect(warnings).toHaveTextContent("@file");
    expect(warnings).toHaveTextContent("不会读取本地文件内容");
    expect(screen.getByTestId("curl-blocked-pill")).toBeInTheDocument();

    const sendButton = screen.getByRole("button", { name: "发送" });
    expect(sendButton).toBeDisabled();
    fireEvent.click(sendButton);
    expect(sendSpy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "确认警告并解除阻止" }));
    // Warnings remain visible after acknowledgement.
    expect(screen.getByTestId("curl-warnings")).toHaveTextContent("--location");
    expect(screen.queryByTestId("curl-blocked-pill")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("response-status")).toBeInTheDocument();
    expect(sendSpy).toHaveBeenCalledTimes(1);
    expect(sendSpy.mock.calls[0][0].request.url).toBe("http://example.test/api");
  });

  it("cURL 导入语法错误时给出明确错误提示", async () => {
    const { backend } = setupBackend();
    vi.spyOn(backend, "importCurl").mockRejectedValueOnce({
      kind: "input",
      message: "无法解析 cURL 命令：缺少引号闭合",
    });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "导入 cURL" }));
    fireEvent.change(screen.getByLabelText("cURL 命令"), {
      target: { value: "curl 'unterminated" },
    });
    fireEvent.click(screen.getByRole("button", { name: "解析并载入" }));
    expect(await screen.findByTestId("curl-import-error")).toHaveTextContent("输入无效");
    expect(screen.getByTestId("curl-import-error")).toHaveTextContent("缺少引号闭合");
  });

  it("cURL 导出默认保留变量引用且不包含敏感明文，可切换包含敏感明文", async () => {
    const { backend } = setupBackend();
    const exportSpy = vi.spyOn(backend, "exportCurl");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^POST\s+登录$/ }));
    fireEvent.click(screen.getByRole("button", { name: "导出 cURL" }));

    const output = await screen.findByLabelText("cURL 命令输出");
    await waitFor(() => {
      expect(output.textContent).toContain("redact=true");
    });
    expect(exportSpy).toHaveBeenCalledTimes(1);
    expect(exportSpy.mock.calls[0][1]).toBe(true);
    expect(exportSpy.mock.calls[0][0].url).toBe("{{baseUrl}}/login");
    expect(screen.getByLabelText("cURL 包含敏感明文")).not.toBeChecked();

    fireEvent.click(screen.getByLabelText("cURL 包含敏感明文"));
    await waitFor(() => {
      expect(exportSpy).toHaveBeenCalledTimes(2);
      expect(output.textContent).toContain("redact=false");
    });
    expect(exportSpy.mock.calls[1][1]).toBe(false);
    const prevText = output.textContent;
    fireEvent.click(screen.getAllByRole("button", { name: "关闭" })[0]);
    fireEvent.click(screen.getByRole("button", { name: "导出 cURL" }));
    expect(screen.getByLabelText("cURL 包含敏感明文")).not.toBeChecked();
    await waitFor(() => {
      expect(exportSpy.mock.calls.at(-1)?.[1]).toBe(true);
      expect(screen.getByLabelText("cURL 命令输出").textContent).not.toBe(prevText);
    });
  });
});
