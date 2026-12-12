import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";

const styles = readFileSync(
  new URL("./styles.css", import.meta.url),
  "utf8",
);

describe("亮色模式采集与存储色条", () => {
  it("分类色条使用主题强调色变量而不是固定灰棕色", () => {
    const accentBorders = [
      ...styles.matchAll(/\.storage-info > div:nth-child\(4n(?: \+ \d)?\)/g),
    ];
    expect(accentBorders).toHaveLength(4);
    expect(styles).toMatch(
      /\.storage-info > div:nth-child\(4n \+ 1\)[^}]*var\(--accent-blue\)/,
    );
    expect(styles).toMatch(
      /\.storage-info > div:nth-child\(4n \+ 2\)[^}]*var\(--accent-mint\)/,
    );
    expect(styles).toMatch(
      /\.storage-info > div:nth-child\(4n \+ 3\)[^}]*var\(--accent-peach\)/,
    );
    expect(styles).toMatch(
      /\.storage-info > div:nth-child\(4n\)[^}]*var\(--accent-lavender\)/,
    );
  });
});
