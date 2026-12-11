import { describe, expect, it } from "vitest";
import {
  blurOptics,
  frostedOptics,
  readBlurStrength,
  readFrostedStrength,
} from "./appearance";

function storage(values: Record<string, string> = {}) {
  return { getItem: (key: string) => values[key] ?? null };
}

function grainOpacity(image: string) {
  const svg = decodeURIComponent(image);
  return Number(svg.match(/opacity='([^']+)'/)?.[1]);
}

describe("外观偏好迁移与保存", () => {
  it("读取过渡与旧存储键，保留旧偏好", () => {
    expect(readBlurStrength(storage({ "flowdesk-blur-strength": "25" }))).toBe(25);
    expect(readBlurStrength(storage({ "flowdesk-blur-strength": "25", "keymouse-blur-strength": "80" }))).toBe(25);
    expect(readFrostedStrength(storage({ "keymouse-frosted": "false" }))).toBe(0);
    expect(readBlurStrength(storage({ "keymouse-blur-strength": "35" }))).toBe(35);
    expect(readFrostedStrength(storage({ "keymouse-frosted-strength": "40" }))).toBe(40);
    expect(
      readBlurStrength(
        storage({
          "flowdesk-blur-strength": "20",
          "keymouse-blur-strength": "80",
        }),
      ),
    ).toBe(20);
  });
  it("默认启用，并保留旧开关的关闭状态", () => {
    for (const read of [readFrostedStrength, readBlurStrength]) {
      expect(read(storage())).toBe(100);
      expect(read(storage({ "flowdesk-frosted": "true" }))).toBe(100);
      expect(read(storage({ "flowdesk-frosted": "false" }))).toBe(0);
    }
  });
  it.each([0, 1, 35, 50, 100])("首次迁移保留原来的强度 %i%%", (value) => {
    const saved = storage({ "flowdesk-frosted-strength": String(value) });
    expect(readFrostedStrength(saved)).toBe(value);
    expect(readBlurStrength(saved)).toBe(value);
  });
  it.each([
    [0, 100],
    [100, 0],
    [35, 70],
  ])("独立恢复模糊 %i%% 与颗粒 %i%%", (blur, grain) => {
    const saved = storage({
      "flowdesk-blur-strength": String(blur),
      "flowdesk-frosted-strength": String(grain),
      "flowdesk-frosted": "false",
    });
    expect(readBlurStrength(saved)).toBe(blur);
    expect(readFrostedStrength(saved)).toBe(grain);
  });
  it("新的颗粒设置优先于旧开关", () => {
    expect(
      readFrostedStrength(
        storage({
          "flowdesk-frosted-strength": "40",
          "flowdesk-frosted": "false",
        }),
      ),
    ).toBe(40);
  });
  it("约束范围，损坏的颗粒设置回退到旧开关", () => {
    expect(
      readFrostedStrength(storage({ "flowdesk-frosted-strength": "-5" })),
    ).toBe(0);
    expect(
      readFrostedStrength(storage({ "flowdesk-frosted-strength": "150" })),
    ).toBe(100);
    for (const invalid of ["", " ", "broken", "Infinity", "NaN"]) {
      expect(
        readFrostedStrength(
          storage({
            "flowdesk-frosted-strength": invalid,
            "flowdesk-frosted": "false",
          }),
        ),
      ).toBe(0);
    }
  });
  it("约束模糊范围，损坏的模糊设置按旧设置迁移", () => {
    expect(readBlurStrength(storage({ "flowdesk-blur-strength": "-5" }))).toBe(
      0,
    );
    expect(readBlurStrength(storage({ "flowdesk-blur-strength": "150" }))).toBe(
      100,
    );
    for (const invalid of ["", " ", "broken", "Infinity", "NaN"]) {
      expect(
        readBlurStrength(
          storage({
            "flowdesk-blur-strength": invalid,
            "flowdesk-frosted-strength": "35",
          }),
        ),
      ).toBe(35);
    }
  });
});

describe("独立背景模糊", () => {
  it("0% 移除所有背景模糊，参数中不包含颗粒", () => {
    expect(blurOptics(0)).toEqual({
      blur: "0.00px",
      blurSoft: "0.00px",
      blurHeavy: "0.00px",
    });
    expect(blurOptics(100)).not.toHaveProperty("noise");
    expect(blurOptics(100)).not.toHaveProperty("grainImage");
  });
  it("各层背景模糊随强度连续增加", () => {
    const low = blurOptics(25),
      medium = blurOptics(50),
      high = blurOptics(100);
    for (const key of ["blur", "blurSoft", "blurHeavy"] as const) {
      expect(parseFloat(low[key])).toBeCloseTo(parseFloat(high[key]) / 4, 4);
      expect(parseFloat(medium[key])).toBeCloseTo(parseFloat(high[key]) / 2, 4);
    }
  });
});

describe("独立磨砂颗粒", () => {
  it("0% 完全移除颗粒图像，参数中不包含背景模糊", () => {
    expect(frostedOptics(0)).toEqual({ noise: "0.0000", grainImage: "none" });
    expect(frostedOptics(100)).not.toHaveProperty("blur");
  });
  it("全局颗粒和卡片颗粒均随强度连续增加", () => {
    const low = frostedOptics(25),
      medium = frostedOptics(50),
      high = frostedOptics(100);
    expect(parseFloat(low.noise)).toBeCloseTo(parseFloat(high.noise) / 4, 4);
    expect(parseFloat(medium.noise)).toBeCloseTo(parseFloat(high.noise) / 2, 4);
    expect(grainOpacity(low.grainImage)).toBeCloseTo(0.0325);
    expect(grainOpacity(medium.grainImage)).toBeCloseTo(0.065);
    expect(grainOpacity(high.grainImage)).toBeCloseTo(0.13);
  });
});

describe("解耦渲染参数", () => {
  it.each([
    [0, 100],
    [100, 0],
    [0, 0],
    [100, 100],
    [35, 70],
  ])("可组合模糊 %i%% 与颗粒 %i%%", (blur, grain) => {
    const optics = { ...blurOptics(blur), ...frostedOptics(grain) };
    expect(optics.blur).toBe(blurOptics(blur).blur);
    expect(optics.noise).toBe(frostedOptics(grain).noise);
    expect(optics.grainImage).toBe(frostedOptics(grain).grainImage);
  });
  it("渲染参数防御越界强度", () => {
    for (const optics of [blurOptics, frostedOptics]) {
      expect(optics(-1)).toEqual(optics(0));
      expect(optics(101)).toEqual(optics(100));
      expect(optics(NaN)).toEqual(optics(100));
    }
  });
});
