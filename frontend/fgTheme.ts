// Foreground screen-time category palette and labels.
// Macaron-style hues with light/dark variants via CSS color-mix fallbacks.
export const FG_CATEGORY_COLOR: Record<string, string> = {
  code: "#a78bfa", // purple
  browse: "#60a5fa", // blue
  office: "#fbbf24", // amber
  talk: "#34d399", // green
  design: "#fb7185", // rose
  video: "#c084fc", // violet
  game: "#f472b6", // pink
  other: "#94a3b8", // slate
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
export function fgColor(category: string): string {
  return FG_CATEGORY_COLOR[category] ?? FG_CATEGORY_COLOR.other;
}
export function fgLabel(category: string): string {
  return FG_CATEGORY_LABEL[category] ?? category;
}
