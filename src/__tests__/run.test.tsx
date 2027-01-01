import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import { MemoryBackend } from "../test/memoryBackend";
import {
  makeCollection,
  makeEnvironment,
  makeFolder,
  makeRequest,
  makeRequestItem,
  makeResult,
} from "../test/fixtures";
import type { RunProgress, RunResultDto } from "../types";

async function renderApp(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
  fireEvent.click(screen.getByRole("button", { name: "批量运行" }));
  await screen.findByRole("heading", { name: "批量运行" });
  await waitFor(() => {
    expect(backend.listeners.get("run_finished")?.size ?? 0).toBeGreaterThan(0);
  });
}

function progress(overrides: Partial<RunProgress> = {}): RunProgress {
  return {
    run_id: "run-1",
    total: 4,
    processed: 1,
    passed: 1,
    failed: 0,
    cancelled: 0,
    not_executed: 0,
    assertions_total: 1,
    assertions_passed: 1,
    assertions_failed: 0,
    script_failures: 0,
    current_index: 1,
    current_path: "Demo / 查询用户",
    finished: false,
    ...overrides,
  };
}

describe("批量运行面板", () => {
  it("漏收完成事件时查询最终结果，迟到通知不会重复加载报告", async () => {
    const collection = makeCollection("Demo", [makeRequestItem(makeRequest())]);
    const backend = new MemoryBackend({ collections: [collection] });
    const finished = progress({ total: 1, processed: 1, finished: true, current_path: null });
    const poll = vi.spyOn(backend, "getRunProgress").mockResolvedValue(finished);
    const report = vi.spyOn(backend, "getRunResult").mockResolvedValue({
      run_id: "run-1", collection_id: collection.id, collection_name: collection.name,
      started_at_ms: 1, duration_ms: 10, stopped: false,
      summary: { ...finished, requests_sent: 1 }, requests: [makeResult()],
      exit_code: 0, exit_reason: "全部通过", finished: true,
    });
    await renderApp(backend);
    vi.useFakeTimers();
    try {
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "开始运行" }));
      });
      await act(async () => { await vi.advanceTimersByTimeAsync(2100); });
      expect(screen.getByTestId("run-summary")).toHaveTextContent("通过 1");
      await act(async () => {
        backend.emit("run_finished", { type: "run_finished", run_id: "run-1", progress: finished });
        await vi.advanceTimersByTimeAsync(5000);
      });
      expect(poll).toHaveBeenCalledTimes(1);
      expect(report).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("显示进度并支持停止；汇总可定位逐请求、断言差异、脚本错误与未执行请求", async () => {
    const login = makeRequest({ name: "登录", method: "POST", url: "{{baseUrl}}/login" });
    const me = makeRequest({ name: "查询用户", method: "GET", url: "{{baseUrl}}/me" });
    const collection = makeCollection("Demo", [
      makeFolder("认证", [makeRequestItem(login)]),
      makeRequestItem(me),
    ]);
    const environment = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://127.0.0.1:3000", enabled: true, secret: false },
    ]);
    const backend = new MemoryBackend({
      collections: [collection],
      environments: [environment],
      settings: { active_environment_id: environment.id },
    });

    const startSpy = vi.spyOn(backend, "startRun").mockResolvedValue({
      run_id: "run-1",
      total: 4,
    });
    const stopSpy = vi.spyOn(backend, "stopRun").mockResolvedValue(true);

    const finalResult: RunResultDto = {
      run_id: "run-1",
      collection_id: collection.id,
      collection_name: "Demo",
      environment_id: environment.id,
      environment_name: "开发",
      folder: "认证",
      started_at_ms: 1000,
      duration_ms: 120,
      stopped: true,
      summary: {
        total: 4,
        passed: 1,
        failed: 1,
        cancelled: 1,
        not_executed: 1,
        requests_sent: 3,
        assertions_total: 3,
        assertions_passed: 2,
        assertions_failed: 1,
        script_failures: 1,
      },
      requests: [
        makeResult({
          request_id: "req-login",
          name: "登录",
          path: "Demo / 认证 / 登录",
          method: "POST",
          status: "passed",
          http_status: 200,
          duration_ms: 20,
          assertions: [{ name: "登录成功", passed: true }],
          response: undefined,
        }),
        makeResult({
          request_id: "req-me",
          name: "查询用户",
          path: "Demo / 查询用户",
          method: "GET",
          status: "failed",
          http_status: 200,
          duration_ms: 30,
          assertions: [
            { name: "状态码 200", passed: true },
            {
              name: "用户 ID 为 7",
              passed: false,
              message: "期望 7，实际 8",
              expected: 7,
              actual: 8,
              diff: "$.id: 7 !== 8",
            },
          ],
          script_errors: [
            {
              kind: "exception",
              message: "响应脚本异常: boom",
              path: "Demo / 查询用户",
              stage: "post_response",
              call: null,
              script_index: 1,
            },
          ],
          response: undefined,
        }),
        makeResult({
          request_id: "req-profile",
          name: "资料",
          path: "Demo / 资料",
          method: "GET",
          status: "cancelled",
          request_sent: true,
          http_status: null,
          duration_ms: 40,
          error: { kind: "cancelled", message: "请求已取消" },
          response: undefined,
        }),
        makeResult({
          request_id: "req-logout",
          name: "退出",
          path: "Demo / 退出",
          method: "POST",
          status: "not_executed",
          request_sent: false,
          http_status: null,
          duration_ms: 0,
          response: undefined,
        }),
      ],
      exit_code: 2,
      exit_reason: "存在断言失败或脚本错误",
      finished: true,
    };
    backend.runs.set("run-1", finalResult);

    await renderApp(backend);

    // Choose folder and start.
    fireEvent.click(screen.getByRole("combobox", { name: "运行文件夹" }));
    const folderListbox = screen.getByRole("listbox", { name: "运行文件夹" });
    fireEvent.click(within(folderListbox).getByRole("option", { name: "认证" }));
    fireEvent.click(screen.getByRole("button", { name: "开始运行" }));

    await waitFor(() => {
      expect(startSpy).toHaveBeenCalledTimes(1);
    });
    const args = startSpy.mock.calls[0][0];
    expect(args.collection_id).toBe(collection.id);
    expect(args.folder).toBe("认证");
    expect(args.environment_id).toBe(environment.id);

    expect(screen.getByRole("button", { name: "停止运行" })).toBeInTheDocument();

    await act(async () => {
      backend.emit("run_started", { type: "run_started", run_id: "run-1", total: 4 });
      backend.emit("request_started", {
        type: "request_started",
        run_id: "run-1",
        index: 0,
        request_id: "req-login",
        path: "Demo / 认证 / 登录",
      });
      backend.emit("request_finished", {
        type: "request_finished",
        run_id: "run-1",
        request_id: "req-login",
        path: "Demo / 认证 / 登录",
        status: "passed",
        http_status: 200,
        duration_ms: 20,
      });
      backend.emit("run_progress", {
        type: "run_progress",
        run_id: "run-1",
        progress: progress(),
      });
    });

    expect(await screen.findByTestId("run-progress")).toHaveTextContent("进度 1 / 4");
    expect(screen.getByTestId("run-progress")).toHaveTextContent("Demo / 查询用户");

    // Stop the in-flight run.
    fireEvent.click(screen.getByRole("button", { name: "停止运行" }));
    await waitFor(() => {
      expect(stopSpy).toHaveBeenCalledWith("run-1");
    });

    await act(async () => {
      backend.emit("run_finished", {
        type: "run_finished",
        run_id: "run-1",
        progress: progress({ processed: 4, finished: true, current_path: null }),
      });
    });

    const summary = await screen.findByTestId("run-summary");
    expect(summary).toHaveTextContent("总数 4");
    expect(summary).toHaveTextContent("通过 1");
    expect(summary).toHaveTextContent("失败 1");
    expect(summary).toHaveTextContent("已取消 1");
    expect(summary).toHaveTextContent("未执行 1");
    expect(summary).toHaveTextContent("断言 2/3");
    expect(summary).toHaveTextContent("断言失败 1");
    expect(summary).toHaveTextContent("脚本错误 1");
    expect(summary).toHaveTextContent("退出码 2");
    expect(summary).toHaveTextContent("已手动停止");

    const requestButtons = await screen.findAllByTestId("run-request-item");
    expect(requestButtons).toHaveLength(4);
    expect(requestButtons[0]).toHaveTextContent("通过");
    expect(requestButtons[1]).toHaveTextContent("失败");
    expect(requestButtons[2]).toHaveTextContent("已取消");
    expect(requestButtons[3]).toHaveTextContent("未执行");

    // Failed request localization: assertion diff and script error.
    fireEvent.click(screen.getByRole("button", { name: "查看请求 Demo / 查询用户" }));
    const detail = await screen.findByTestId("run-request-detail");
    expect(detail).toHaveTextContent("用户 ID 为 7");
    expect(detail).toHaveTextContent("$.id: 7 !== 8");
    expect(detail).toHaveTextContent("期望 7，实际 8");
    expect(detail).toHaveTextContent("响应脚本异常: boom");
    expect(detail).toHaveTextContent("响应脚本");

    // Not-executed request is separately labelled and marked as not sent.
    fireEvent.click(screen.getByRole("button", { name: "查看请求 Demo / 退出" }));
    const notExecutedDetail = await screen.findByTestId("run-request-detail");
    expect(notExecutedDetail).toHaveTextContent("未执行（未发送）");
    expect(notExecutedDetail).toHaveTextContent("运行已停止，该请求未发送");

    // Cancelled in-flight request.
    fireEvent.click(screen.getByRole("button", { name: "查看请求 Demo / 资料" }));
    expect(await screen.findByTestId("run-request-detail")).toHaveTextContent("已取消");
  });

  it("忽略其他运行的迟到事件，不覆盖当前运行结果", async () => {
    const collection = makeCollection("Demo", [
      makeRequestItem(makeRequest({ name: "请求", method: "GET", url: "{{baseUrl}}/x" })),
    ]);
    const backend = new MemoryBackend({ collections: [collection] });
    const startSpy = vi
      .spyOn(backend, "startRun")
      .mockResolvedValue({ run_id: "run-2", total: 1 });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "开始运行" }));
    await waitFor(() => {
      expect(startSpy).toHaveBeenCalledTimes(1);
    });
    expect(await screen.findByRole("button", { name: "停止运行" })).toBeInTheDocument();
    await act(async () => {
      backend.emit("run_progress", {
        type: "run_progress",
        run_id: "other-run",
        progress: progress({ run_id: "other-run", total: 99, processed: 50 }),
      });
    });
    // Progress shown is still for the started run (total 1), not the foreign event.
    expect(await screen.findByTestId("run-progress")).toHaveTextContent("进度 0 / 1");
  });
});
