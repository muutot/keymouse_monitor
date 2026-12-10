import { describe, expect, it } from "vitest";
import { validDateTime } from "./DateTimeFields";

describe("日期时间手动输入强校验", () => {
  it("接受真实存在的日期和完整时间", () => {
    expect(validDateTime("2026-12-10", "06:05:00")).toBe(true);
    expect(validDateTime("2024-02-29", "23:59:59")).toBe(true);
    expect(validDateTime("2026-12-10", "")).toBe(true);
    expect(validDateTime("", "")).toBe(true);
  });

  it("拒绝不存在的日历日与闰年误判", () => {
    expect(validDateTime("2026-02-30", "")).toBe(false);
    expect(validDateTime("2026-04-31", "")).toBe(false);
    expect(validDateTime("2025-02-29", "")).toBe(false);
  });

  it("拒绝越界时间与非补零格式", () => {
    expect(validDateTime("2026-12-10", "24:00:00")).toBe(false);
    expect(validDateTime("2026-12-10", "12:60:00")).toBe(false);
    expect(validDateTime("2026-12-10", "12:30:60")).toBe(false);
    expect(validDateTime("2026-12-10", "6:05:00")).toBe(false);
  });

  it("拒绝格式不完整的日期", () => {
    expect(validDateTime("26-12-10", "")).toBe(false);
    expect(validDateTime("2026-1-10", "")).toBe(false);
  });
});
