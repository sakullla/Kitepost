import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import { MemoryBackend } from "../test/memoryBackend";
import {
  makeCollection,
  makeEnvironment,
  makeRequest,
  makeRequestItem,
  makeResponse,
  makeResult,
} from "../test/fixtures";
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
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
}

function openRequest(name: string, method = "GET") {
  fireEvent.click(
    screen.getByRole("button", { name: new RegExp(`^${method}\\s*${name}$`) }),
  );
}

function setupBackend() {
  const request = makeRequest({ name: "登录", url: "{{baseUrl}}/login", method: "POST" });
  const collection = makeCollection("Demo", [makeRequestItem(request)]);
  const environment = makeEnvironment("开发", [
    { key: "baseUrl", value: "http://127.0.0.1:3000", enabled: true, secret: false },
  ]);
  return {
    backend: new MemoryBackend({
      collections: [collection],
      environments: [environment],
      settings: { active_environment_id: environment.id },
    }),
    request,
    collection,
    environment,
  };
}

describe("请求发送、响应展示与竞态", () => {
  it("发送时立即清空旧成功响应并进入加载态，响应到达后展示新结果", async () => {
    const { backend, request } = setupBackend();
    const first = deferred<SendResponse>();
    const second = deferred<SendResponse>();
    const sendSpy = vi
      .spyOn(backend, "sendRequest")
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise);

    await renderApp(backend);
    openRequest("登录", "POST");
    fireEvent.click(screen.getByRole("button", { name: "发送" }));

    expect(screen.getByTestId("response-loading")).toHaveTextContent("正在发送请求");
    expect(screen.queryByTestId("response-status")).not.toBeInTheDocument();

    await act(async () => {
      first.resolve({
        request_seq: 1,
        request_id: request.id,
        accepted: true,
        result: makeResult({
          request_id: request.id,
          path: "Demo / 登录",
          response: makeResponse({ body_json: { step: "first" }, body_text: '{"step":"first"}' }),
        }),
      });
      await first.promise;
    });
    expect(await screen.findByTestId("response-body")).toHaveTextContent(/"step": "first"/);

    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    // Old success response disappears immediately and loading state is shown.
    expect(screen.queryByTestId("response-body")).not.toBeInTheDocument();
    expect(screen.getByTestId("response-loading")).toBeInTheDocument();

    await act(async () => {
      second.resolve({
        request_seq: 2,
        request_id: request.id,
        accepted: true,
        result: makeResult({
          request_id: request.id,
          path: "Demo / 登录",
          response: makeResponse({ body_json: { step: "second" }, body_text: '{"step":"second"}' }),
        }),
      });
      await second.promise;
    });
    expect(await screen.findByTestId("response-body")).toHaveTextContent(/"step": "second"/);
    expect(sendSpy).toHaveBeenCalledTimes(2);
  });

  it("取消后立即显示取消状态，旧请求迟到结果被丢弃且不覆盖新响应", async () => {
    const { backend, request } = setupBackend();
    const oldSend = deferred<SendResponse>();
    const newSend = deferred<SendResponse>();
    const sendSpy = vi
      .spyOn(backend, "sendRequest")
      .mockImplementationOnce(() => oldSend.promise)
      .mockImplementationOnce(() => newSend.promise);
    const cancelSpy = vi.spyOn(backend, "cancelRequest");

    await renderApp(backend);
    openRequest("登录", "POST");

    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(screen.getByTestId("response-loading")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "取消请求" }));
    // Immediate local cancelled state without waiting for the backend.
    expect(screen.getByTestId("cancelled-state")).toHaveTextContent("请求已取消");
    expect(screen.queryByTestId("response-loading")).not.toBeInTheDocument();
    expect(cancelSpy).toHaveBeenCalledTimes(1);
    expect(cancelSpy.mock.calls[0][0]).toBe(1);
    expect(cancelSpy.mock.calls[0][1]).toBe(request.id);

    // Resend after cancelling.
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(screen.getByTestId("response-loading")).toBeInTheDocument();
    expect(sendSpy).toHaveBeenCalledTimes(2);

    await act(async () => {
      newSend.resolve({
        request_seq: 2,
        request_id: request.id,
        accepted: true,
        result: makeResult({
          request_id: request.id,
          response: makeResponse({ body_json: { step: "new" }, body_text: '{"step":"new"}' }),
        }),
      });
      await newSend.promise;
    });
    expect(await screen.findByTestId("response-body")).toHaveTextContent(/"step": "new"/);

    // Late result from the cancelled request arrives after the new response.
    await act(async () => {
      oldSend.resolve({
        request_seq: 1,
        request_id: request.id,
        accepted: true,
        result: makeResult({
          request_id: request.id,
          response: makeResponse({ body_json: { step: "stale" }, body_text: '{"step":"stale"}' }),
        }),
      });
      await oldSend.promise;
    });

    expect(screen.getByTestId("response-body")).toHaveTextContent(/"step": "new"/);
    expect(screen.getByTestId("response-body")).not.toHaveTextContent(/"step": "stale"/);
  });

  it("丢弃 request_seq/request_id 不匹配或 accepted=false 的返回结果", async () => {
    const { backend, request } = setupBackend();
    const sendSpy = vi.spyOn(backend, "sendRequest");
    sendSpy.mockResolvedValueOnce({
      request_seq: 99,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        response: makeResponse({ body_json: { bad: "wrong-seq" }, body_text: '{"bad":"wrong-seq"}' }),
      }),
    });
    sendSpy.mockResolvedValueOnce({
      request_seq: 2,
      request_id: request.id,
      accepted: false,
      dropped_reason: "superseded",
      result: null,
    });
    sendSpy.mockResolvedValueOnce({
      request_seq: 3,
      request_id: "other-id",
      accepted: true,
      result: makeResult({
        request_id: "other-id",
        response: makeResponse({ body_json: { bad: "wrong-id" }, body_text: '{"bad":"wrong-id"}' }),
      }),
    });

    await renderApp(backend);
    openRequest("登录", "POST");

    for (let i = 0; i < 3; i += 1) {
      fireEvent.click(screen.getByRole("button", { name: "发送" }));
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
    }

    expect(screen.queryByText(/wrong-seq/)).not.toBeInTheDocument();
    expect(screen.queryByText(/wrong-id/)).not.toBeInTheDocument();
    // Loading ends but no response is shown for discarded results.
    expect(screen.queryByTestId("response-loading")).not.toBeInTheDocument();
  });

  it("连接失败、超时、TLS 校验失败与主动取消失显示不同原因，且错误清空旧成功响应", async () => {
    const { backend, request } = setupBackend();
    const sendSpy = vi.spyOn(backend, "sendRequest");

    await renderApp(backend);
    openRequest("登录", "POST");

    sendSpy.mockResolvedValueOnce({
      request_seq: 1,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        response: makeResponse({ body_json: { ok: "old-success" }, body_text: '{"ok":"old-success"}' }),
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("response-body")).toHaveTextContent(/"ok": "old-success"/);

    sendSpy.mockRejectedValueOnce({
      kind: "http",
      message: "连接被拒绝",
      details: { category: "connection" },
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("error-category")).toHaveTextContent("连接失败");
    expect(screen.queryByTestId("response-body")).not.toBeInTheDocument();

    sendSpy.mockRejectedValueOnce({ kind: "timeout", message: "请求超时: 5000 ms" });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("error-category")).toHaveTextContent("请求超时");

    sendSpy.mockRejectedValueOnce({ kind: "tls", message: "证书校验失败" });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("error-category")).toHaveTextContent("TLS 证书校验失败");

    sendSpy.mockResolvedValueOnce({
      request_seq: 5,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        status: "cancelled",
        error: { kind: "cancelled", message: "请求已取消" },
        response: null,
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("error-category")).toHaveTextContent("已取消");
  });

  it("401/500 显示实际状态码与错误正文", async () => {
    const { backend, request } = setupBackend();
    const sendSpy = vi.spyOn(backend, "sendRequest");

    await renderApp(backend);
    openRequest("登录", "POST");

    sendSpy.mockResolvedValueOnce({
      request_seq: 1,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        status: "failed",
        http_status: 401,
        response: makeResponse({
          status: 401,
          status_text: "Unauthorized",
          body_text: '{"error":"unauthorized"}',
          body_json: { error: "unauthorized" },
        }),
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("response-status")).toHaveTextContent("401 Unauthorized");
    expect(await screen.findByTestId("response-body")).toHaveTextContent('"error": "unauthorized"');

    sendSpy.mockResolvedValueOnce({
      request_seq: 2,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        status: "failed",
        http_status: 500,
        response: makeResponse({
          status: 500,
          status_text: "Internal Server Error",
          body_text: '{"error":"boom"}',
          body_json: { error: "boom" },
        }),
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("response-status")).toHaveTextContent(
      "500 Internal Server Error",
    );
    expect(await screen.findByTestId("response-body")).toHaveTextContent('"error": "boom"');
  });

  it("JSON 可切换格式化与原文，非 JSON 文本直接查看", async () => {
    const { backend, request } = setupBackend();
    const sendSpy = vi.spyOn(backend, "sendRequest");

    await renderApp(backend);
    openRequest("登录", "POST");

    sendSpy.mockResolvedValueOnce({
      request_seq: 1,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        response: makeResponse({
          body_text: '{"a":1,"b":{"c":2}}',
          body_json: { a: 1, b: { c: 2 } },
        }),
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    const body = await screen.findByTestId("response-body");
    expect(body.textContent).toContain('"a": 1');
    expect(body.textContent).not.toContain('{"a":1');

    fireEvent.click(screen.getByRole("button", { name: "原文" }));
    expect(screen.getByTestId("response-body").textContent).toBe('{"a":1,"b":{"c":2}}');

    fireEvent.click(screen.getByRole("button", { name: "格式化" }));
    expect(screen.getByTestId("response-body").textContent).toContain('"a": 1');

    sendSpy.mockResolvedValueOnce({
      request_seq: 2,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        response: makeResponse({
          body_text: "plain text response",
          body_json: undefined,
        }),
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("response-body")).toHaveTextContent("plain text response");
    expect(screen.queryByRole("button", { name: "原文" })).not.toBeInTheDocument();
  });

  it("缺失变量时显示变量名与位置并阻止发送", async () => {
    const { backend, request } = setupBackend();
    const sendSpy = vi.spyOn(backend, "sendRequest");
    sendSpy.mockRejectedValueOnce({
      kind: "missing_variable",
      message: "缺少必需变量: baseUrl, token",
      details: {
        missing: [
          { name: "baseUrl", location: "url", field: "url" },
          { name: "token", location: "auth", field: "auth.bearer.token" },
        ],
      },
    });

    await renderApp(backend);
    openRequest("登录", "POST");
    fireEvent.click(screen.getByRole("button", { name: "发送" }));

    expect(await screen.findByTestId("error-category")).toHaveTextContent("缺少必需变量");
    const list = screen.getByTestId("missing-variable-list");
    expect(list).toHaveTextContent("baseUrl");
    expect(list).toHaveTextContent("位置：URL");
    expect(list).toHaveTextContent("url");
    expect(list).toHaveTextContent("token");
    expect(list).toHaveTextContent("位置：鉴权");
    expect(list).toHaveTextContent("auth.bearer.token");
    expect(screen.queryByTestId("response-status")).not.toBeInTheDocument();
    expect(screen.queryByTestId("response-body")).not.toBeInTheDocument();
    expect(sendSpy).toHaveBeenCalledTimes(1);
    expect(request.id).toBeTruthy();
  });

  it("显示前置/响应脚本错误与逐条断言结果（含失败差异），响应脚本失败仍显示响应", async () => {
    const { backend, request } = setupBackend();
    const sendSpy = vi.spyOn(backend, "sendRequest");

    await renderApp(backend);
    openRequest("登录", "POST");

    sendSpy.mockResolvedValueOnce({
      request_seq: 1,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        path: "Demo / 登录",
        status: "failed",
        request_sent: false,
        http_status: null,
        response: null,
        script_errors: [
          {
            kind: "unsupported",
            message: "不支持的 pm 成员: pm.unsupportedExample",
            path: "Demo / 登录",
            stage: "pre_request",
            call: "pm.unsupportedExample",
            script_index: 0,
          },
        ],
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    const preError = await screen.findByTestId("script-error-item");
    expect(preError).toHaveTextContent("Demo / 登录");
    expect(preError).toHaveTextContent("前置脚本");
    expect(preError).toHaveTextContent("pm.unsupportedExample");
    expect(screen.getByTestId("request-not-sent")).toBeInTheDocument();
    expect(screen.queryByTestId("response-body")).not.toBeInTheDocument();

    sendSpy.mockResolvedValueOnce({
      request_seq: 2,
      request_id: request.id,
      accepted: true,
      result: makeResult({
        request_id: request.id,
        path: "Demo / 登录",
        status: "failed",
        response: makeResponse({ body_json: { token: "abc" }, body_text: '{"token":"abc"}' }),
        script_errors: [
          {
            kind: "exception",
            message: "TypeError: boom",
            path: "Demo / 登录",
            stage: "post_response",
            call: null,
            script_index: 1,
          },
        ],
        assertions: [
          { name: "状态码为 200", passed: true },
          {
            name: "用户 ID 为 7",
            passed: false,
            message: "期望 7，实际 8",
            expected: 7,
            actual: 8,
            diff: "$.id: 7 !== 8",
          },
        ],
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    // Response script failure still keeps the response visible in 正文 tab.
    expect(await screen.findByTestId("response-body")).toHaveTextContent('"token": "abc"');
    // Switch to 脚本与错误 tab to inspect post-response script failure.
    fireEvent.click(screen.getByRole("tab", { name: /脚本与错误/ }));
    const postError = await screen.findByTestId("script-error-item");
    expect(postError).toHaveTextContent("响应脚本");
    expect(postError).toHaveTextContent("TypeError: boom");

    // Switch to 断言 tab to inspect assertion items & diff.
    fireEvent.click(screen.getByRole("tab", { name: /断言/ }));
    const assertions = await screen.findAllByTestId("assertion-item");
    expect(assertions).toHaveLength(2);
    expect(assertions[0]).toHaveTextContent("通过");
    expect(assertions[0]).toHaveTextContent("状态码为 200");
    expect(assertions[1]).toHaveTextContent("失败");
    expect(assertions[1]).toHaveTextContent("用户 ID 为 7");
    expect(assertions[1]).toHaveTextContent("期望 7，实际 8");
    expect(assertions[1]).toHaveTextContent("$.id: 7 !== 8");
  });
});
