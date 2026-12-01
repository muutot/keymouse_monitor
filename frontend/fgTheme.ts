// Foreground screen-time category palette and labels.
// Macaron-style hues with light/dark variants via CSS color-mix fallbacks.
// Colours resolve through CSS variables so each theme can pick a contrast-safe
// value: the macaron palette reads fine on the dark glass surface but washes
// out on the light one, where a deeper variant is used instead.
export const FG_CATEGORY_COLOR: Record<string, string> = {
  code: "var(--fg-code)", // purple
  browse: "var(--fg-browse)", // blue
  office: "var(--fg-office)", // amber
  talk: "var(--fg-talk)", // green
  design: "var(--fg-design)", // rose
  video: "var(--fg-video)", // violet
  game: "var(--fg-game)", // pink
  other: "var(--fg-other)", // slate
};
export const FG_CATEGORY_LABEL: Record<string, string> = {
  code: "开发",
  browse: "浏览",
  office: "办公",
  talk: "沟通",
  design: "设计",
  video: "影音",
  game: "游戏",
  other: "其它",
};
// User-defined categories (id -> name/color) from the foreground report.
// Set once per report build so every chart/list picks up custom categories
// without threading a prop through every component (O(1) lookup).
let dynamicCategories: Record<string, { name: string; color: string }> = {};
export function setDynamicCategories(
  list: { id: string; name: string; color: string }[] | undefined,
): void {
  dynamicCategories = {};
  if (list) for (const c of list) dynamicCategories[c.id] = { name: c.name, color: c.color };
}
export function fgColor(category: string): string {
  return dynamicCategories[category]?.color ?? FG_CATEGORY_COLOR[category] ?? FG_CATEGORY_COLOR.other;
}
export function fgLabel(category: string): string {
  return dynamicCategories[category]?.name ?? FG_CATEGORY_LABEL[category] ?? category;
}
