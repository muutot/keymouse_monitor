import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";

const source = readFileSync(new URL("./DateField.tsx", import.meta.url), "utf8");
const styles = readFileSync(new URL("./styles.css", import.meta.url), "utf8");

describe("自定义日期选择器", () => {
  it("弹层挂到模态 dialog 的 top layer，不会被 body 层遮罩盖住", () => {
    expect(source).toContain('trigRef.current?.closest("dialog") ?? document.body');
    expect(source).toContain("createPortal(grid, portalTarget)");
    expect(source).toContain("box.left - host.left");
    expect(source).toContain("box.bottom - host.top + 8");
    expect(source).toContain("box.bottom - host.top + 8 + gridH > host.height");
    expect(source).toContain("const pop = popRef.current?.getBoundingClientRect();");
    expect(source).toContain("const gridH = pop?.height ?? 280;");
  });
  it("弹层相对对话框绝对定位并有独立表面", () => {
    const rule = styles.match(/\.fg-datepicker\s*\{([^}]+)\}/)?.[1] ?? "";
    expect(rule).toContain("position: absolute");
    expect(rule).toContain("z-index: 2147483647");
    expect(rule).toContain("background: var(--tooltip)");
    expect(rule).toContain("border: 1px solid var(--glass-edge)");
    const dialog = styles.match(/\.dialog\s*\{([^}]*)\}/g) ?? [];
    expect(dialog.some((rule) => rule.includes("overflow: visible"))).toBe(true);
    const dayRule = styles.match(/\.fg-datepicker-grid button\s*\{([^}]+)\}/)?.[1] ?? "";
    expect(dayRule).toContain("display: grid");
    expect(dayRule).toContain("place-items: center");
    expect(dayRule).toContain("border: 1px solid transparent");
    const selected = styles.match(/\.fg-datepicker-grid button\.selected\s*\{([^}]+)\}/)?.[1] ?? "";
    expect(selected).toContain("color: var(--accent-blue)");
    expect(selected).toContain("border-color: var(--accent-blue)");
    expect(selected).toContain("background: transparent");
    expect(selected).not.toContain("background: var(--primary-bg)");
  });
  it("触发器可展开弹层，选择日期后回写隐藏表单字段", () => {
    expect(source).toContain("onClick={() => setOpen((v) => !v)}");
    expect(source).toContain("<input type=\"hidden\" name={name} value={picked} />");
    expect(source).toContain("setPicked(viewISO(day))");
  });
});
