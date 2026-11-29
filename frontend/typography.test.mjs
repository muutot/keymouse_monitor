import { describe, expect, it } from "vitest";
import styles from "./styles.css?raw";
import floatingStyles from "./floating-panel.css?raw";

describe("readable offline typography", () => {
  it("keeps general text at least 12px, with 10-11px reserved for compact key/mouse cells", () => {
    const compactCellText =
      /\.floating-panel \.(?:keyboard-mouse-key (?:span|b)|floating-keymap-section \.keyboard-main-area \.key small)\s*\{[^}]*\}/g;
    const compactBlocks = floatingStyles.match(compactCellText) ?? [];
    expect(compactBlocks).toHaveLength(3);
    for (const block of compactBlocks) {
      expect(block).toContain("calc(1");
      expect(block).toContain("/ var(--keyboard-scale, 1)");
    }
    const generalStyles = styles + floatingStyles.replace(compactCellText, "");
    const sizes = [
      ...generalStyles.matchAll(/font-size:\s*(?:calc\()?([\d.]+)px/g),
    ];
    expect(sizes.length).toBeGreaterThan(0);
    expect(sizes.filter((match) => Number(match[1]) < 12)).toEqual([]);
    expect(styles).toContain("--font-caption: .75rem");
    expect(styles).toContain("font-size: 100%");
  });

  it("uses installed monospace and Chinese fallback fonts without downloads", () => {
    expect(styles).toContain(
      '--font-mono: "Cascadia Mono", "Consolas", "Noto Sans SC", "Microsoft YaHei UI", monospace',
    );
    expect(styles).not.toMatch(/@font-face|@import/);
    expect(styles).not.toContain("/fonts/jetbrains-mono/");
    expect(styles).toContain("font-variant-ligatures: none");
  });
});
