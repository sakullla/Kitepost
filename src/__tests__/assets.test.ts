import { describe, expect, it } from "vitest";

import mainSource from "../main.tsx?raw";

describe("样式表入口", () => {
  it("main.tsx 导入全局样式，保证构建产物包含 CSS", () => {
    expect(mainSource).toMatch(/import\s+["']\.\/styles\.css["']/);
  });
});
