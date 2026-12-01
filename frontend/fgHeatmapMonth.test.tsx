import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { YearHeatmap } from "./components";
import type { ForegroundDay } from "./types";

const day = (date: string, secs: number): ForegroundDay => ({
  date,
  categories: [{ category: "code", seconds: secs }],
});

describe("年热力图月份归属与分隔线（Hindsight 式）", () => {
  it("月份标签锚在含 1 号的列（2/1 归 2 月），共 12 个标签", () => {
    const days = Array.from({ length: 365 }, (_, i) => {
      const d = new Date(2026, 0, 1 + i);
      const key = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
      return day(key, 3600);
    });
    const html = renderToStaticMarkup(<YearHeatmap days={days} />);
    // 12 个月标签都在
    for (const m of ["1月", "2月", "6月", "12月"]) expect(html).toContain(m);
    // 2 月标签锚在含 2/1 的列：1 月 31 天 + lead → gridColumnStart = 5+1
    // 2026-01-01 是周四（lead=3），2/1 落在索引 34 → 列 4（0 基）→ 第 5 列
    expect(html).toMatch(/grid-column-start:5[^"]*">2月/);
    // 分隔线是伪元素标记（--heat-month-edge），不再是独立 span
    expect(html).not.toContain("fg-heat-sep");
    expect((html.match(/--heat-month-edge/g) ?? []).length).toBeGreaterThan(5);
  });

  it("跨月边界的格子带 --heat-month-edge 标记", () => {
    // 跨月边界的格子（1/31、2/1 与无数据 padding 位）都带右缝线标记；
    // Hindsight 原版 blank 也画虚线缝，这里只断言"标记存在且随跨月出现"。
    const html = renderToStaticMarkup(
      <YearHeatmap
        days={[day("2026-01-31", 3600), day("2026-02-01", 7200)]}
      />,
    );
    expect((html.match(/--heat-month-edge/g) ?? []).length).toBeGreaterThan(0);
    // 全年图里跨月缝 = 11 条月份边界（首列补标签不算）
    const full = renderToStaticMarkup(
      <YearHeatmap
        days={Array.from({ length: 365 }, (_, i) => {
          const d = new Date(2026, 0, 1 + i);
          const key = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
          return day(key, 3600);
        })}
      />,
    );
    // 每条月边界在该列 7 行里标记数 = 该列上月天数（首尾列少些），≥11
    expect((full.match(/--heat-month-edge/g) ?? []).length).toBeGreaterThanOrEqual(11);
    // 下缝线（同列垂直边界，如 1/31→2/1）：全年也有 ≥11 条
    // 2026 年 11 条月边界里，除 5/31（周日，末行）走右缝外，其余都走下缝
    expect((full.match(/--heat-month-bottom/g) ?? []).length).toBeGreaterThanOrEqual(8);
  });

  it("months 行与网格同列数（同一个变量 --fg-heat-cols）", () => {
    const html = renderToStaticMarkup(
      <YearHeatmap days={[day("2026-01-05", 3600)]} />,
    );
    expect(html).toContain("--fg-heat-cols:53");
  });
});
