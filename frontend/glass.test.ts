import { it, expect } from "vitest";
import { edgeNormal } from "./glass";
it("玻璃中心保持中性，不扭曲正文", () =>
  expect(edgeNormal(100, 23, 200, 46, 14, 7)).toEqual([128, 128]));
it("仅曲面边缘有定向折射", () => {
  expect(edgeNormal(100, 0.5, 200, 46, 14, 7)[1]).toBeLessThan(128);
  expect(edgeNormal(100, 45.5, 200, 46, 14, 7)[1]).toBeGreaterThan(128);
  expect(edgeNormal(-1, 23, 200, 46, 14, 7)).toEqual([128, 128]);
});
