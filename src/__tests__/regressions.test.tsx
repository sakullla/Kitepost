import { EditorView } from "@codemirror/view";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import { MemoryBackend } from "../test/memoryBackend";
import {
  makeCollection,
  makeEnvironment,
  makeFolder,
  makeRequest,
  makeRequestItem,
} from "../test/fixtures";
import type { RunProgress, RunResultDto } from "../types";

async function renderApp(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function runProgress(overrides: Partial<RunProgress> = {}): RunProgress {
  return {
    run_id: "run",
    total: 1,
    processed: 1,
    passed: 1,
    failed: 0,
    cancelled: 0,
    not_executed: 0,
    assertions_total: 1,
    assertions_passed: 1,
    assertions_failed: 0,
    script_failures: 0,
    current_index: null,
    current_path: null,
    finished: true,
    ...overrides,
  };
}

function runResult(
  runId: string,
  summary: RunResultDto["summary"],
): RunResultDto {
  return {
    run_id: runId,
    collection_id: "collection-1",
    collection_name: "Demo",
    started_at_ms: 1,
    duration_ms: 5,
    stopped: false,
    summary,
    requests: [],
    exit_code: 0,
    exit_reason: "全部通过",
    finished: true,
  };
}

describe("T7-A2 回归修复", () => {
  it("集合设置保存合并最新结构，不回滚期间侧栏的新建/复制/删除操作", async () => {
    const original = makeRequest({ name: "原始请求", method: "GET", url: "/original" });
    const child = makeRequest({ name: "子请求", method: "GET", url: "/child" });
    const collection = makeCollection("Demo", [
      makeRequestItem(original),
      makeFolder("原文件夹", [makeRequestItem(child)]),
    ]);
    const backend = new MemoryBackend({ collections: [collection] });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "集合 Demo" }));
    expect(screen.getByLabelText("集合设置")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("容器名称"), { target: { value: "Demo 设置" } });

    // Mutate the collection structure from the sidebar while the settings
    // editor stays open.
    fireEvent.click(screen.getByRole("button", { name: "更多操作 Demo" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "在 Demo 新建文件夹" }));
    fireEvent.change(screen.getByLabelText("名称输入"), { target: { value: "并发文件夹" } });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    expect(await screen.findByRole("button", { name: "文件夹 并发文件夹" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "更多操作 原始请求" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "复制 原始请求" }));
    expect(
      await screen.findByRole("button", { name: /^GET\s+原始请求 副本$/ }),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "更多操作 原始请求" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "删除 原始请求" }));
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await waitFor(() => {
      expect(
        screen.queryByRole("button", { name: /^GET\s+原始请求$/ }),
      ).not.toBeInTheDocument();
    });

    fireEvent.click(screen.getByRole("button", { name: "保存集合" }));
    await waitFor(() => {
      expect(backend.collections[0].name).toBe("Demo 设置");
    });

    const items = backend.collections[0].items;
    const names = items.map((item) => item.name);
    expect(names).toContain("并发文件夹");
    expect(names).toContain("原始请求 副本");
    expect(names).toContain("原文件夹");
    expect(names).not.toContain("原始请求");
    const folder = items.find((item) => item.type === "folder") as {
      items: Array<{ name: string }>;
    };
    expect(folder.items.map((item) => item.name)).toEqual(["子请求"]);
  });

  it("文件夹设置保存与侧栏重命名使用最新快照，保留期间新增的子请求", async () => {
    const child = makeRequest({ name: "子请求", method: "GET", url: "/child" });
    const collection = makeCollection("Demo", [
      makeFolder("原文件夹", [makeRequestItem(child)]),
    ]);
    const backend = new MemoryBackend({ collections: [collection] });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "文件夹 原文件夹" }));
    expect(screen.getByLabelText("文件夹设置")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("容器描述"), {
      target: { value: "文件夹描述已更新" },
    });

    // Duplicate a child while the folder settings editor is open.
    fireEvent.click(screen.getByRole("button", { name: "更多操作 子请求" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "复制 子请求" }));
    expect(
      await screen.findByRole("button", { name: /^GET\s+子请求 副本$/ }),
    ).toBeInTheDocument();

    // Rename the folder from the sidebar after the child was duplicated.
    fireEvent.click(screen.getByRole("button", { name: "更多操作 原文件夹" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "重命名 原文件夹" }));
    fireEvent.change(screen.getByLabelText("名称输入"), { target: { value: "改名文件夹" } });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    expect(await screen.findByRole("button", { name: "文件夹 改名文件夹" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "保存文件夹" }));
    await waitFor(() => {
      expect(backend.collections[0].items[0].type).toBe("folder");
      const folder = backend.collections[0].items[0] as {
        name: string;
        description?: string | null;
        items: Array<{ name: string }>;
      };
      expect(folder.description).toBe("文件夹描述已更新");
      expect(folder.name).toBe("改名文件夹");
      expect(folder.items.map((item) => item.name)).toEqual(["子请求", "子请求 副本"]);
    });
  });

  it("重复批量运行在 start_run 响应前到达的新事件被缓冲并按新 run_id 处理", async () => {
    const request = makeRequest({ name: "请求", method: "GET", url: "/x" });
    const collection = makeCollection("Demo", [makeRequestItem(request)]);
    const backend = new MemoryBackend({ collections: [collection] });
    const secondStart = deferred<{ run_id: string; total: number }>();
    const startSpy = vi
      .spyOn(backend, "startRun")
      .mockResolvedValueOnce({ run_id: "run-old", total: 1 })
      .mockImplementationOnce(() => secondStart.promise);

    backend.runs.set(
      "run-old",
      runResult("run-old", {
        total: 1,
        passed: 1,
        failed: 0,
        cancelled: 0,
        not_executed: 0,
        requests_sent: 1,
        assertions_total: 1,
        assertions_passed: 1,
        assertions_failed: 0,
        script_failures: 0,
      }),
    );
    backend.runs.set(
      "run-new",
      runResult("run-new", {
        total: 2,
        passed: 2,
        failed: 0,
        cancelled: 0,
        not_executed: 0,
        requests_sent: 2,
        assertions_total: 2,
        assertions_passed: 2,
        assertions_failed: 0,
        script_failures: 0,
      }),
    );

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: "批量运行" }));
    await screen.findByRole("heading", { name: "批量运行" });
    await waitFor(() => {
      expect(backend.listeners.get("run_finished")?.size ?? 0).toBeGreaterThan(0);
    });

    // First run completes normally.
    fireEvent.click(screen.getByRole("button", { name: "开始运行" }));
    await waitFor(() => {
      expect(startSpy).toHaveBeenCalledTimes(1);
    });
    await act(async () => {
      backend.emit("run_started", { type: "run_started", run_id: "run-old", total: 1 });
      backend.emit("run_finished", {
        type: "run_finished",
        run_id: "run-old",
        progress: runProgress({ run_id: "run-old" }),
      });
    });
    expect(await screen.findByTestId("run-summary")).toHaveTextContent("总数 1");
    expect(screen.getByRole("button", { name: "开始运行" })).toBeEnabled();

    // Second run: events (including run_finished) arrive before start_run
    // resolves, and a stale event from the previous run also arrives.
    fireEvent.click(screen.getByRole("button", { name: "开始运行" }));
    await waitFor(() => {
      expect(startSpy).toHaveBeenCalledTimes(2);
    });

    await act(async () => {
      backend.emit("run_started", { type: "run_started", run_id: "run-new", total: 2 });
      backend.emit("request_started", {
        type: "request_started",
        run_id: "run-new",
        index: 0,
        request_id: "req-1",
        path: "Demo / 请求",
      });
      backend.emit("run_progress", {
        type: "run_progress",
        run_id: "run-old",
        progress: runProgress({ run_id: "run-old", total: 99, processed: 50 }),
      });
      backend.emit("run_finished", {
        type: "run_finished",
        run_id: "run-new",
        progress: runProgress({ run_id: "run-new", total: 2, processed: 2, passed: 2 }),
      });
    });

    await act(async () => {
      secondStart.resolve({ run_id: "run-new", total: 2 });
      await secondStart.promise;
    });

    await waitFor(() => {
      expect(screen.getByTestId("run-summary")).toHaveTextContent("总数 2");
    });
    expect(screen.getByTestId("run-summary")).toHaveTextContent("通过 2");
    expect(screen.getByTestId("run-summary")).not.toHaveTextContent("总数 99");
    expect(screen.getByRole("button", { name: "开始运行" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "停止运行" })).not.toBeInTheDocument();
  });

  it("secret 显式显示状态在切换请求、切换环境与删除/移位条目后不会泄漏", async () => {
    const requestA = makeRequest({
      name: "请求A",
      headers: [{ key: "X-Secret", value: "secret-A", enabled: true, secret: true }],
    });
    const requestB = makeRequest({
      name: "请求B",
      headers: [{ key: "X-Secret", value: "secret-B", enabled: true, secret: true }],
    });
    const shiftRequest = makeRequest({
      name: "移位请求",
      headers: [
        { key: "H1", value: "secret-1", enabled: true, secret: true },
        { key: "H2", value: "secret-2", enabled: true, secret: true },
        { key: "H3", value: "secret-3", enabled: true, secret: true },
      ],
    });
    const collection = makeCollection("Demo", [
      makeRequestItem(requestA),
      makeRequestItem(requestB),
      makeRequestItem(shiftRequest),
    ]);
    const dev = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://dev.local", enabled: true, secret: false },
      { key: "apiKey", value: "dev-secret", enabled: true, secret: true },
    ]);
    const prod = makeEnvironment("生产", [
      { key: "baseUrl", value: "http://prod.local", enabled: true, secret: false },
      { key: "apiKey", value: "prod-secret", enabled: true, secret: true },
    ]);
    const backend = new MemoryBackend({
      collections: [collection],
      environments: [dev, prod],
      settings: { active_environment_id: dev.id },
    });

    await renderApp(backend);

    // Request A reveal should not carry over to request B.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+请求A$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "请求头" }));
    expect(screen.queryByDisplayValue("secret-A")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "显示请求头值 1" }));
    expect(screen.getByDisplayValue("secret-A")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /^GET\s+请求B$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "请求头" }));
    expect(screen.queryByDisplayValue("secret-B")).not.toBeInTheDocument();
    expect(screen.getByLabelText("请求头值 1")).toHaveValue("••••••••");
    fireEvent.click(screen.getByRole("button", { name: "显示请求头值 1" }));
    expect(screen.getByDisplayValue("secret-B")).toBeInTheDocument();

    // Deleting a row above a revealed secret keeps reveal attached to the
    // same row instead of exposing the next variable.
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+移位请求$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "请求头" }));
    fireEvent.click(screen.getByRole("button", { name: "显示请求头值 2" }));
    expect(screen.getByDisplayValue("secret-2")).toBeInTheDocument();
    expect(screen.queryByDisplayValue("secret-3")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "删除请求头 1" }));
    // secret-2 moved to row 1 and stays explicitly revealed; secret-3 is masked.
    expect(screen.getByDisplayValue("secret-2")).toBeInTheDocument();
    expect(screen.queryByDisplayValue("secret-3")).not.toBeInTheDocument();
    expect(screen.getByLabelText("请求头值 2")).toHaveValue("••••••••");

    fireEvent.click(screen.getByRole("button", { name: "删除请求头 1" }));
    // secret-3 moved into row 1 but must stay masked.
    expect(screen.queryByDisplayValue("secret-3")).not.toBeInTheDocument();
    expect(screen.getByLabelText("请求头值 1")).toHaveValue("••••••••");

    // Environment secret reveal resets when switching environments.
    fireEvent.click(screen.getByRole("tab", { name: "环境" }));
    fireEvent.click(screen.getByRole("button", { name: "选择环境 开发" }));
    expect(await screen.findByLabelText("环境名称")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "显示变量值 2" }));
    expect(screen.getByDisplayValue("dev-secret")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "选择环境 生产" }));
    expect(screen.queryByDisplayValue("prod-secret")).not.toBeInTheDocument();
    expect(screen.getByLabelText("变量值 2")).toHaveValue("••••••••");
  });

  it("环境未保存草稿在无关工作区刷新后保留", async () => {
    const dev = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://old.local", enabled: true, secret: false },
    ]);
    const backend = new MemoryBackend({ environments: [dev] });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("tab", { name: "环境" }));
    fireEvent.click(screen.getByRole("button", { name: "选择环境 开发" }));
    expect(await screen.findByLabelText("环境名称")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("环境名称"), { target: { value: "开发未保存" } });
    fireEvent.change(screen.getByLabelText("变量值 1"), {
      target: { value: "http://unsaved.local" },
    });

    // Creating another environment triggers reloadWorkspace() and opens the new env tab.
    fireEvent.change(screen.getByLabelText("新环境名称"), { target: { value: "新环境" } });
    fireEvent.click(screen.getByRole("button", { name: "新建环境" }));
    expect(await screen.findByRole("button", { name: "选择环境 新环境" })).toBeInTheDocument();

    // Switching back to 开发 tab preserves its unsaved edits.
    fireEvent.click(screen.getByRole("button", { name: "选择环境 开发" }));
    expect(screen.getByLabelText("环境名称")).toHaveValue("开发未保存");
    expect(screen.getByLabelText("变量值 1")).toHaveValue("http://unsaved.local");
    expect(backend.environments.find((env) => env.id === dev.id)?.name).toBe("开发");
  });

  it("删除当前活动环境后清除 active_environment_id，后续不再引用失效环境", async () => {
    const dev = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://dev.local", enabled: true, secret: false },
    ]);
    const collection = makeCollection("Demo", [
      makeRequestItem(makeRequest({ name: "请求", url: "{{baseUrl}}/x" })),
    ]);
    const backend = new MemoryBackend({
      collections: [collection],
      environments: [dev],
      settings: { active_environment_id: dev.id },
    });

    await renderApp(backend);
    expect(screen.getByRole("combobox", { name: "环境切换器" })).toHaveAttribute("data-value", dev.id);

    fireEvent.click(screen.getByRole("tab", { name: "环境" }));
    fireEvent.click(screen.getByRole("button", { name: "选择环境 开发" }));
    expect(await screen.findByLabelText("环境名称")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "删除环境" }));
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));

    await waitFor(() => {
      expect(backend.environments).toHaveLength(0);
      expect(backend.settings.active_environment_id).toBeNull();
    });
    expect(backend.callsFor("setActiveEnvironment").at(-1)?.args[0]).toBeNull();
    expect(screen.getByRole("combobox", { name: "环境切换器" })).toHaveAttribute("data-value", "");
  });

  it("同一阶段的多个脚本事件保持独立编辑与边界，不被合并", async () => {
    const request = makeRequest({
      name: "脚本请求",
      scripts: {
        events: [
          { stage: "pre_request", code: "const a = 1;" },
          { stage: "pre_request", code: "const a = 2;" },
          { stage: "post_response", code: "pm.test('ok', () => {});" },
        ],
      },
    });
    const collection = makeCollection("Demo", [makeRequestItem(request)]);
    const backend = new MemoryBackend({ collections: [collection] });

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+脚本请求$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "脚本" }));

    const readCode = (label: string) =>
      EditorView.findFromDOM(screen.getByLabelText(label))!.state.doc.toString();
    const writeCode = (label: string, code: string) => {
      const view = EditorView.findFromDOM(screen.getByLabelText(label))!;
      act(() => {
        view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: code } });
      });
    };

    expect(readCode("前置脚本 1")).toBe("const a = 1;");
    expect(readCode("前置脚本 2")).toBe("const a = 2;");
    expect(readCode("响应脚本 1")).toBe("pm.test('ok', () => {});");

    writeCode("前置脚本 1", "const a = 10;");
    fireEvent.click(screen.getByRole("button", { name: "保存请求" }));
    await waitFor(() => {
      const item = backend.collections[0].items[0] as {
        scripts: { events: Array<{ stage: string; code: string }> };
      };
      expect(item.scripts.events).toHaveLength(3);
      expect(item.scripts.events.map((event) => event.stage)).toEqual([
        "pre_request",
        "pre_request",
        "post_response",
      ]);
      expect(item.scripts.events.map((event) => event.code)).toEqual([
        "const a = 10;",
        "const a = 2;",
        "pm.test('ok', () => {});",
      ]);
    });

    // Adding and deleting individual events preserves remaining boundaries.
    fireEvent.click(screen.getByRole("button", { name: "添加响应脚本" }));
    expect(readCode("响应脚本 2")).toBe("");
    writeCode("响应脚本 2", "const b = 3;");
    fireEvent.click(screen.getByRole("button", { name: "删除响应脚本 1" }));
    fireEvent.click(screen.getByRole("button", { name: "保存请求" }));
    await waitFor(() => {
      const item = backend.collections[0].items[0] as {
        scripts: { events: Array<{ stage: string; code: string }> };
      };
      expect(item.scripts.events.map((event) => event.code)).toEqual([
        "const a = 10;",
        "const a = 2;",
        "const b = 3;",
      ]);
    });
  });
});
