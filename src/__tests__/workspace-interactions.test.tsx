import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "../App";
import { MemoryBackend } from "../test/memoryBackend";
import {
  makeCollection,
  makeEnvironment,
  makeHistoryEntry,
  makeRequest,
  makeRequestItem,
} from "../test/fixtures";

async function renderApp(backend: MemoryBackend) {
  render(<App backend={backend} />);
  await screen.findByRole("tablist", { name: "工作台标签页" });
}

describe("集合、历史、环境与鉴权交互", () => {
  it("历史按时间展示并可打开为独立草稿，不自动改写原集合；清空历史后已保存请求仍可用", async () => {
    const savedRequest = makeRequest({
      name: "当前用户",
      method: "GET",
      url: "{{baseUrl}}/current",
    });
    const collection = makeCollection("Demo", [makeRequestItem(savedRequest)]);
    const older = makeHistoryEntry({
      sent_at_ms: 1000,
      request_path: "Demo / 旧请求",
      status_code: 200,
      request: makeRequest({ name: "旧请求", url: "{{baseUrl}}/history-old" }),
    });
    const newer = makeHistoryEntry({
      sent_at_ms: 2000,
      request_path: "Demo / 旧请求",
      status_code: 201,
      request: makeRequest({ name: "旧请求", url: "{{baseUrl}}/history-new" }),
    });
    const backend = new MemoryBackend({
      collections: [collection],
      history: [older, newer],
    });
    const saveSpy = vi.spyOn(backend, "saveRequest");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("tab", { name: "历史" }));

    const historyButtons = screen.getAllByRole("button", { name: /旧请求/ });
    // Newest first.
    expect(historyButtons[0]).toHaveTextContent("状态 201");
    expect(historyButtons[1]).toHaveTextContent("状态 200");

    fireEvent.click(historyButtons[0]);
    const urlInput = screen.getByLabelText("请求 URL") as HTMLInputElement;
    expect(urlInput.value).toBe("{{baseUrl}}/history-new");
    expect(screen.getByText(/历史草稿/)).toBeInTheDocument();

    fireEvent.change(urlInput, { target: { value: "{{baseUrl}}/edited-draft" } });
    // Draft editing does not save back into the collection.
    expect(saveSpy).not.toHaveBeenCalled();
    expect((backend.collections[0].items[0] as { url: string }).url).toBe(
      "{{baseUrl}}/current",
    );

    fireEvent.click(screen.getByRole("tab", { name: "集合" }));
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+当前用户$/ }));
    expect((screen.getByLabelText("请求 URL") as HTMLInputElement).value).toBe(
      "{{baseUrl}}/current",
    );
    // Closing the dirty history tab asks for confirmation.
    fireEvent.click(screen.getByRole("button", { name: "关闭标签 旧请求" }));
    fireEvent.click(screen.getByRole("button", { name: "放弃并关闭" }));

    fireEvent.click(screen.getByRole("tab", { name: "历史" }));
    fireEvent.click(screen.getByRole("button", { name: "清空历史" }));
    fireEvent.click(screen.getByRole("button", { name: "确认清空" }));
    expect(await screen.findByText("暂无历史记录")).toBeInTheDocument();
    expect(backend.callsFor("clearHistory")).toHaveLength(1);

    fireEvent.click(screen.getByRole("tab", { name: "集合" }));
    expect(screen.getByRole("button", { name: /^GET\s+当前用户$/ })).toBeInTheDocument();
  });

  it("环境 secret 默认遮罩并可显式显示，切换环境后发送使用所选环境且模板保持不变", async () => {
    const request = makeRequest({
      name: "查询用户",
      url: "{{baseUrl}}/me",
      headers: [{ key: "X-Api-Key", value: "{{apiKey}}", enabled: true, secret: true }],
    });
    const collection = makeCollection("Demo", [makeRequestItem(request)]);
    const dev = makeEnvironment("开发", [
      { key: "baseUrl", value: "http://dev.local", enabled: true, secret: false },
      { key: "apiKey", value: "dev-secret-value", enabled: true, secret: true },
    ]);
    const prod = makeEnvironment("生产", [
      { key: "baseUrl", value: "http://prod.local", enabled: true, secret: false },
      { key: "apiKey", value: "prod-secret-value", enabled: true, secret: true },
    ]);
    const backend = new MemoryBackend({
      collections: [collection],
      environments: [dev, prod],
      settings: { active_environment_id: dev.id },
    });
    const sendSpy = vi.spyOn(backend, "sendRequest");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+查询用户$/ }));
    expect((screen.getByLabelText("请求 URL") as HTMLInputElement).value).toBe(
      "{{baseUrl}}/me",
    );

    fireEvent.click(screen.getByRole("tab", { name: "环境" }));
    fireEvent.click(screen.getByRole("button", { name: "选择环境 开发" }));
    expect(await screen.findByLabelText("环境名称")).toBeInTheDocument();
    // Secret value is masked by default.
    expect(screen.queryByDisplayValue("dev-secret-value")).not.toBeInTheDocument();
    expect(screen.getByLabelText("变量值 2")).toHaveValue("••••••••");

    fireEvent.click(screen.getByRole("button", { name: "显示变量值 2" }));
    expect(screen.getByDisplayValue("dev-secret-value")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "隐藏变量值 2" }));
    expect(screen.queryByDisplayValue("dev-secret-value")).not.toBeInTheDocument();

    const envSelect = screen.getByRole("combobox", { name: "环境切换器" });
    expect(envSelect).toHaveAttribute("data-value", dev.id);
    fireEvent.click(envSelect);
    fireEvent.click(screen.getByRole("option", { name: "生产" }));
    await waitFor(() => {
      expect(backend.callsFor("setActiveEnvironment")[0]?.args[0]).toBe(prod.id);
    });
    expect(screen.getByRole("combobox", { name: "环境切换器" })).toHaveAttribute("data-value", prod.id);

    fireEvent.click(screen.getByRole("tab", { name: /查询用户/ }));
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("response-status")).toBeInTheDocument();

    expect(sendSpy).toHaveBeenCalledTimes(1);
    const args = sendSpy.mock.calls[0][0];
    expect(args.environment_id).toBe(prod.id);
    // Saved request templates are sent unchanged; the selected environment is
    // resolved inside the shared core pipeline.
    expect(args.request.url).toBe("{{baseUrl}}/me");
    expect(args.request.headers[0].value).toBe("{{apiKey}}");
    expect((backend.collections[0].items[0] as { url: string }).url).toBe(
      "{{baseUrl}}/me",
    );
  });

  it("鉴权继承显示上级配置，请求显式无鉴权覆盖并随保存与发送生效", async () => {
    const request = makeRequest({ name: "受保护请求", url: "{{baseUrl}}/protected" });
    const collection = makeCollection("Demo", [makeRequestItem(request)], {
      auth: { type: "bearer", token: "{{token}}" },
    });
    const backend = new MemoryBackend({ collections: [collection] });
    const sendSpy = vi.spyOn(backend, "sendRequest");

    await renderApp(backend);
    fireEvent.click(screen.getByRole("button", { name: /^GET\s+受保护请求$/ }));
    fireEvent.click(screen.getByRole("tab", { name: "鉴权" }));

    expect(screen.getByTestId("effective-auth")).toHaveTextContent("继承上级配置");
    expect(screen.getByTestId("effective-auth")).toHaveTextContent("Bearer Token");

    const pickSelect = (label: string, option: string | RegExp) => {
      fireEvent.click(screen.getByRole("combobox", { name: label }));
      const listbox = screen.getByRole("listbox", { name: label });
      fireEvent.click(within(listbox).getByRole("option", { name: option }));
    };

    pickSelect("鉴权类型", /Basic 认证/);
    expect(screen.getByLabelText("Basic 用户名")).toBeInTheDocument();
    expect(screen.getByLabelText("Basic 密码")).toBeInTheDocument();
    pickSelect("鉴权类型", /API Key/);
    expect(screen.getByRole("combobox", { name: "API Key 位置" })).toBeInTheDocument();
    expect(screen.getByLabelText("API Key 名称")).toBeInTheDocument();

    pickSelect("鉴权类型", /无鉴权/);
    expect(screen.getByTestId("effective-auth")).toHaveTextContent("显式无鉴权");
    expect(screen.getByTestId("effective-auth")).toHaveTextContent(
      "不发送任何继承的凭据",
    );

    fireEvent.click(screen.getByRole("button", { name: "保存请求" }));
    await waitFor(() => {
      expect(screen.getByTestId("app-notice")).toHaveTextContent("已保存请求");
    });
    expect(backend.callsFor("saveRequest")).toHaveLength(1);
    const saved = backend.collections[0].items[0] as { auth: { type: string } };
    expect(saved.auth.type).toBe("none");
    // Collection-level auth remains untouched.
    expect(backend.collections[0].auth).toEqual({ type: "bearer", token: "{{token}}" });

    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByTestId("response-status")).toBeInTheDocument();
    expect(sendSpy).toHaveBeenCalledTimes(1);
    expect(sendSpy.mock.calls[0][0].request.auth).toEqual({ type: "none" });
  });

  it("集合/文件夹/请求支持保存、重命名、复制、移动与删除", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);

    // New collection
    fireEvent.click(screen.getByRole("button", { name: "新建集合" }));
    fireEvent.change(screen.getByLabelText("名称输入"), { target: { value: "我的集合" } });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    expect(await screen.findByRole("button", { name: "集合 我的集合" })).toBeInTheDocument();

    // Save collection via container editor
    fireEvent.click(screen.getByRole("button", { name: "集合 我的集合" }));
    expect(screen.getByLabelText("集合设置")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("容器名称"), { target: { value: "集合改名" } });
    fireEvent.click(screen.getByRole("button", { name: "保存集合" }));
    expect(
      await screen.findByRole("button", { name: "集合 集合改名" }),
    ).toBeInTheDocument();
    expect(backend.collections[0].name).toBe("集合改名");

    // New folder
    fireEvent.click(screen.getByRole("button", { name: "更多操作 集合改名" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "在 集合改名 新建文件夹" }));
    fireEvent.change(screen.getByLabelText("名称输入"), { target: { value: "文件夹A" } });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    expect(await screen.findByRole("button", { name: "文件夹 文件夹A" })).toBeInTheDocument();

    // New request + save
    fireEvent.click(screen.getByRole("button", { name: "更多操作 集合改名" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "在 集合改名 新建请求" }));
    fireEvent.change(screen.getByLabelText("名称输入"), { target: { value: "请求1" } });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    expect(await screen.findByLabelText("请求名称")).toHaveValue("请求1");
    fireEvent.change(screen.getByLabelText("请求名称"), { target: { value: "请求已改名" } });
    fireEvent.click(screen.getByRole("button", { name: "保存请求" }));
    await waitFor(() => {
      expect(screen.getByTestId("app-notice")).toHaveTextContent("已保存请求");
    });
    expect(await screen.findByRole("button", { name: /^GET\s+请求已改名$/ })).toBeInTheDocument();

    // Duplicate
    fireEvent.click(screen.getByRole("button", { name: "更多操作 请求已改名" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "复制 请求已改名" }));
    expect(
      await screen.findByRole("button", { name: /^GET\s+请求已改名 副本$/ }),
    ).toBeInTheDocument();
    expect(backend.callsFor("duplicateItem")).toHaveLength(1);

    // Move request into folder
    fireEvent.click(screen.getByRole("button", { name: "更多操作 请求已改名" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "移动 请求已改名" }));
    fireEvent.click(screen.getByRole("combobox", { name: "目标文件夹" }));
    fireEvent.click(screen.getByRole("option", { name: /文件夹A/ }));
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    await waitFor(() => {
      expect(backend.callsFor("moveItem")).toHaveLength(1);
    });
    const folder = backend.collections[0].items.find(
      (item) => item.type === "folder",
    ) as { items: Array<{ name: string }> };
    expect(folder.items.some((item) => item.name === "请求已改名")).toBe(true);

    // Rename folder from tree
    fireEvent.click(screen.getByRole("button", { name: "更多操作 文件夹A" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "重命名 文件夹A" }));
    fireEvent.change(screen.getByLabelText("名称输入"), { target: { value: "文件夹B" } });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    expect(await screen.findByRole("button", { name: "文件夹 文件夹B" })).toBeInTheDocument();

    // Delete duplicated request
    fireEvent.click(screen.getByRole("button", { name: "更多操作 请求已改名 副本" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "删除 请求已改名 副本" }));
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await waitFor(() => {
      expect(
        screen.queryByRole("button", { name: /^GET\s+请求已改名 副本$/ }),
      ).not.toBeInTheDocument();
    });

    // Delete folder
    fireEvent.click(screen.getByRole("button", { name: "更多操作 文件夹B" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "删除 文件夹B" }));
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await waitFor(() => {
      expect(backend.collections[0].items.some((item) => item.type === "folder")).toBe(false);
    });

    // Delete collection
    fireEvent.click(screen.getByRole("button", { name: "更多操作 集合改名" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "删除集合 集合改名" }));
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await waitFor(() => {
      expect(backend.collections).toHaveLength(0);
    });
  });

  it("环境可新建、保存变量与删除", async () => {
    const backend = new MemoryBackend({});
    await renderApp(backend);
    fireEvent.click(screen.getByRole("tab", { name: "环境" }));

    fireEvent.change(screen.getByLabelText("新环境名称"), { target: { value: "测试环境" } });
    fireEvent.click(screen.getByRole("button", { name: "新建环境" }));
    expect(await screen.findByRole("button", { name: "选择环境 测试环境" })).toBeInTheDocument();
    expect(await screen.findByLabelText("环境名称")).toBeInTheDocument();

    // Ghost row is immediately ready to type without clicking an add button.
    fireEvent.change(screen.getByLabelText("变量名 1"), { target: { value: "baseUrl" } });
    fireEvent.change(screen.getByLabelText("变量值 1"), {
      target: { value: "http://test.local" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存环境" }));
    await waitFor(() => {
      expect(backend.environments[0].variables[0].value).toBe("http://test.local");
    });

    fireEvent.click(screen.getByRole("button", { name: "删除环境" }));
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await waitFor(() => {
      expect(backend.environments).toHaveLength(0);
    });
  });
});
