import { describe, expect, it } from "vitest";
import css from "./styles.css?raw";

/**
 * 日/周/月图表的柱子、排行进度条、圆环都按分类取色。浅色主题下必须用
 * 加深色，否则马卡龙色在白底上几乎看不见——这里锁住两套变量和对比描边。
 */
describe("前台分类配色对比度", () => {
  const categories = [
    "code",
    "browse",
    "office",
    "talk",
    "design",
    "video",
    "game",
    "other",
  ];

  it("每个分类色都有深色与浅色两套定义", () => {
    for (const c of categories) {
      const name = `--fg-${c}`;
      // :root 默认一套 + 浅色主题覆盖一套
      expect(css.split(`${name}:`).length - 1).toBeGreaterThanOrEqual(2);
    }
  });

  it("浅色主题的柱段有内描边，过浅的自定义色也不会糊掉", () => {
    expect(css).toMatch(
      /:root\[data-theme="light"\]\s*\.fg-bar > i\s*\{[^}]*box-shadow/,
    );
    expect(css).toMatch(
      /:root\[data-theme="light"\]\s*\.fg-rank-track i\s*\{[^}]*box-shadow/,
    );
    expect(css).toMatch(
      /:root\[data-theme="light"\]\s*\.fg-donut path\s*\{[^}]*stroke/,
    );
  });
});

/**
 * 年热力图月份分隔线（--fg-heat-line）：深浅主题都必须是「亮线画深底」。
 * 曾经深色主题取 rgb(var(--glass-rgb)/α)，而 --glass-rgb 在深色下是深炭色
 * （61 68 76，styles.css ~1060），深底画深线完全隐形——这里锁死两套取值，
 * 并禁止再次引用 --glass-rgb 这类随主题翻转变暗的变量。
 */
describe("年热力图月份分隔线可见度", () => {
  it("深浅主题各有一套 --fg-heat-line，且都不是深底深色", () => {
    // :root 默认一套（深色）+ 浅色主题覆盖一套
    expect(css.split("--fg-heat-line:").length - 1).toBeGreaterThanOrEqual(2);
    // 深色：白色系亮线
    expect(css).toMatch(/:root\s*\{[^}]*--fg-heat-line:\s*rgba\(255,255,255/);
    // 浅色：深灰线
    expect(css).toMatch(
      /:root\[data-theme="light"\]\s*\{[^}]*--fg-heat-line:\s*rgba\(30,41,59/,
    );
  });

  it("--fg-heat-line 不允许再引用随主题翻转变暗的 --glass-rgb", () => {
    expect(css).not.toMatch(/--fg-heat-line:[^;]*--glass-rgb/);
  });
});
