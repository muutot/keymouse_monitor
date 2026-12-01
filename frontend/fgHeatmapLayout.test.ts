import { describe, expect, it } from "vitest";
import css from "./styles.css?raw";

/**
 * 年热力图采用 Hindsight 式骨架：months 行与 grid 共用同一份列模板，
 * 格子 aspect-ratio 正方形、minmax(0,22px) 自适应，分隔线画在格子右缝
 * 伪元素上不占宽度。这里锁住这些约束，防止回退到 JS 量宽/占位列方案。
 */
describe("年热力图布局约束（Hindsight 式）", () => {
  it("网格是列优先单一 grid，没有列容器规则", () => {
    expect(css).not.toMatch(/\.fg-heat-week(?![a-z])/);
    expect(css).toMatch(
      /\.fg-heat-grid\s*\{[^}]*grid-template-columns:\s*var\(--fg-heat-template\)/,
    );
    expect(css).toMatch(
      /\.fg-heat-grid\s*\{[^}]*grid-template-rows:\s*repeat\(7/,
    );
  });

  it("months 行与 grid 共用同一份列模板（对齐的唯一来源）", () => {
    const monthsCols = css.match(
      /\.fg-heat-months\s*\{[^}]*grid-template-columns:\s*([^;]+);/,
    )?.[1];
    const gridCols = css.match(
      /\.fg-heat-grid\s*\{[^}]*grid-template-columns:\s*([^;]+);/,
    )?.[1];
    expect(monthsCols).toBeTruthy();
    expect(monthsCols).toBe(gridCols);
    // 模板本体：minmax(0, 32px)——上限 32px（Hindsight 同款），窄容器自动缩
    const template = css.match(/--fg-heat-template:\s*([^;]+);/)?.[1] ?? "";
    expect(template).toContain("minmax(0, 32px)"); // Hindsight 同款上限
    expect(template).not.toContain("var(--fg-heat-cell"); // 不再有 JS 量宽变量
  });

  it("格子 aspect-ratio 正方形，不写死宽高", () => {
    const cellRule = css.match(/\.fg-heat-cell\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(cellRule).toContain("aspect-ratio: 1");
    expect(cellRule).toContain("width: 100%");
    expect(cellRule).not.toMatch(/(width|height):\s*\d+px/);
  });

  it("统一虚线网格：所有格子虚线框，有数据的框内填热力色，非本年格加点装饰", () => {
    const cellRule = css.match(/\.fg-heat-cell\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(cellRule).toContain("dashed"); // 全部格子统一虚线框（Muu 定稿）
    expect(cellRule).toContain("background: transparent"); // 底色交给内联热力色
    const blankRule =
      css.match(/\.fg-heat-cell\.blank\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(blankRule).toContain("background: transparent");
    // 非本年占位格：居中圆点装饰（::before）
    expect(css).toMatch(/\.fg-heat-cell\.blank::before\s*\{[^}]*border-radius:\s*50%/);
  });

  it("月份分隔线画在格子右缝伪元素上，零宽度占用", () => {
    expect(css).not.toContain(".fg-heat-sep"); // 不再有绝对定位分隔元素
    const edgeRule = css
      .slice(css.indexOf('--heat-month-edge"]::after'))
      .slice(0, 260);
    expect(edgeRule).toContain("::after");
    expect(edgeRule).toContain("border-right");
  });
});
