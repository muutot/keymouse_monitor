import { describe, expect, it } from "vitest";
import styles from "./styles.css?raw";
import app from "./App.tsx?raw";

const cornerToolsRules = [
  ...styles.matchAll(/\.main-corner-tools\s*\{([^}]+)\}/g),
].map((match) => match[1]);

describe("main window controls", () => {
  it("uses existing layout whitespace instead of a dedicated drag handle", () => {
    expect(app).toContain('<WindowDragRegion className="app-shell">');
    for (const area of [
      "sidebar",
      "main-shell",
      "page-heading",
      "main-corner-tools",
    ]) {
      expect(app).toContain('className="' + area + '" data-window-drag-blank');
    }
    expect(app).not.toContain("WindowDragHandle");
    expect(styles).not.toContain(".main-drag-handle");
  });
  it("anchors capture status and window controls to the viewport", () => {
    expect(cornerToolsRules[0]).toMatch(/position:\s*fixed\s*;/);
    expect(cornerToolsRules[0]).toMatch(/top:\s*8px\s*;/);
    expect(cornerToolsRules[0]).toMatch(/right:\s*24px\s*;/);
    expect(cornerToolsRules[0]).toMatch(/z-index:\s*6\s*;/);
  });

  it("keeps viewport positioning at narrow window widths", () => {
    expect(cornerToolsRules.length).toBeGreaterThan(1);
    expect(cornerToolsRules.slice(1).join("\n")).not.toMatch(
      /position:\s*(absolute|relative|static|sticky)\b/,
    );
    expect(cornerToolsRules.slice(1).join("\n")).toMatch(/right:\s*12px\s*;/);
  });
});
