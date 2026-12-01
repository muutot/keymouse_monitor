import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { DayStackChart, CategoryDonut, ForegroundRanking } from "./components";
import type { ForegroundDay, ForegroundApp } from "./types";

const CAT = (category: string, seconds: number) => ({ category, seconds });

const DAYS: ForegroundDay[] = [
  {
    date: "2026-11-23",
    categories: [CAT("code", 3600), CAT("browse", 1200)],
  },
  {
    date: "2026-11-25",
    categories: [CAT("browse", 600)],
  },
  // 24 与 27 无数据：周视图应渲染空柱
];

describe("前台周/月视图", () => {
  it("DayStackChart 渲染区间内每一天（无数据日为空柱）", () => {
    const html = renderToStaticMarkup(
      <DayStackChart
        days={DAYS}
        start="2026-11-23"
        end="2026-11-29"
        labelMode="weekday"
      />,
    );
    // 周一到周日共 7 列
    expect((html.match(/fg-bar-col/g) ?? []).length).toBe(7);
    // 有数据的两列出现堆叠段（提示卡片 hover 才渲染，SSR 只看段内 <i>）
    expect((html.match(/<i style="height:/g) ?? []).length).toBe(3);
    // 稀疏 X 轴：周一打标（一），其余天不打标
    expect(html).toContain(">一</span>");
    expect(html).not.toContain(">二</span>");
  });

  it("DayStackChart 月视图用日期作标签", () => {
    const html = renderToStaticMarkup(
      <DayStackChart
        days={[]}
        start="2026-02-01"
        end="2026-02-05"
        labelMode="date"
      />,
    );
    expect(html).toContain(">1</span>");
    expect(html).toContain(">5</span>");
    // 2/1-2/5 只有 5 列
    expect((html.match(/fg-bar-col/g) ?? []).length).toBe(5);
  });

  it("CategoryDonut 弧段占比与中心总量", () => {
    const html = renderToStaticMarkup(
      <CategoryDonut
        categories={[CAT("code", 7500), CAT("browse", 2500)]}
        total={10000}
      />,
    );
    // 中心显示总时长
    expect(html).toContain("2.8 小时");
    // 两个非零分类 → 两个填充弧段（走主题 CSS 变量，深浅主题各自取色）
    expect((html.match(/fill="var\(--fg-code\)"/g) ?? []).length).toBe(1);
    expect((html.match(/fill="var\(--fg-browse\)"/g) ?? []).length).toBe(1);
    // 零秒分类不渲染弧段
    expect(html).not.toContain("var(--fg-game)");
  });

  it("CategoryDonut 全空时只渲染底轨", () => {
    const html = renderToStaticMarkup(
      <CategoryDonut categories={[]} total={0} />,
    );
    expect(html).toContain("0 秒");
    expect((html.match(/<path /g) ?? []).length).toBe(0);
  });

  it("ForegroundRanking 单行标题：应用名+分类并排，同名省略分类", () => {
    const apps: ForegroundApp[] = [
      { app: "DeepSeek Harness.exe", seconds: 600, category: "other" },
      { app: "code.exe", seconds: 300, category: "code" },
    ];
    const html = renderToStaticMarkup(
      <ForegroundRanking apps={apps} total={900} />,
    );
    // 标题行并排：b 在前 small 在后，不再各占一行
    expect(html).toMatch(
      /<span class="fg-rank-title"><b>DeepSeek Harness<\/b><small>其它<\/small>/,
    );
    // appName 显示名与分类同名（code → "开发"不同名时保留分类；同名场景锁省略）
    expect(html).not.toContain(" · ");
    // 进度条仍在标题行之后
    expect(html.indexOf("fg-rank-title")).toBeLessThan(
      html.indexOf("fg-rank-track"),
    );
  });

  it("ForegroundRanking 有图标用 img，无图标回退字母头像", () => {
    const apps: ForegroundApp[] = [
      { app: "code.exe", seconds: 600, category: "code" },
      { app: "winword.exe", seconds: 300, category: "office" },
    ];
    const withIcons = renderToStaticMarkup(
      <ForegroundRanking apps={apps} total={900} icons={{ "code.exe": "data:image/png;base64,AAA" }} />,
    );
    expect(withIcons).toContain("<img");
    expect(withIcons).toContain('src="data:image/png;base64,AAA"');
    // 无图标的仍是字母头像
    expect(withIcons).toContain(">W</span>");
    const noIcons = renderToStaticMarkup(
      <ForegroundRanking apps={apps} total={900} />,
    );
    expect(noIcons).not.toContain("<img");
    expect(noIcons).toContain("code");
    expect(noIcons).toContain("fg-rank-icon");
    expect(noIcons).not.toContain("<img");
  });
});
