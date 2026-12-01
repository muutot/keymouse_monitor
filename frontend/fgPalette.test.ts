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
