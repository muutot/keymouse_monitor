import { describe, expect, it } from "vitest";
import type { TodoItem } from "./types";
import { buildTodoTree, splitTodos, todayKeyOf } from "./todos";

const day = (offset: number) => {
  const d = new Date();
  d.setDate(d.getDate() + offset);
  return todayKeyOf(d);
};
const item = (id: string, extra: Partial<TodoItem> = {}): TodoItem => ({
  id, title: id, notes: "", done: false,
  created_at: "2026-12-10T09:00:00+08:00", done_at: null,
  due_date: null, due_time: null, repeat_rule: null,
  duration_minutes: null, reminder_lead_seconds: null,
  priority: 0, tags: [], parent_id: null, progress: [], ...extra,
});

describe("竞品深挖增量 fixture 视图逻辑", () => {
  const fixtures = [
    item("修复登录超时", { due_date: day(-1), priority: 3, tags: ["线上"] }),
    item("季度规划", { due_date: day(5), priority: 2, tags: ["规划"] }),
    item("回复邮件", { due_date: day(0), priority: 1 }),
    item("读技术文章", { priority: 0 }),
    item("升级依赖", { due_date: day(2), priority: 2, duration_minutes: 90, reminder_lead_seconds: 30, repeat_rule: "weekly" }),
  ];

  it("四象限按紧急=今天及以前、重要=优先级>=2 落四个桶", () => {
    const today = day(0);
    const buckets: Record<string, string[]> = { do: [], plan: [], delegate: [], eliminate: [] };
    for (const i of fixtures) {
      if (i.done) continue;
      const urgent = Boolean(i.due_date && i.due_date <= today);
      const important = i.priority >= 2;
      const key = urgent && important ? "do" : important ? "plan" : urgent ? "delegate" : "eliminate";
      buckets[key].push(i.title);
    }
    expect(buckets.do).toContain("修复登录超时");
    expect(buckets.plan).toContain("季度规划");
    expect(buckets.plan).toContain("升级依赖");
    expect(buckets.delegate).toContain("回复邮件");
    expect(buckets.eliminate).toContain("读技术文章");
  });

  it("智能视图：重要与计划筛出预期集合", () => {
    expect(fixtures.filter((i) => i.priority >= 3).map((i) => i.title)).toEqual(["修复登录超时"]);
    expect(fixtures.filter((i) => Boolean(i.due_date)).length).toBe(4);
  });

  it("排序：日期/优先级/标题都产生不同首项", () => {
    const byDate = [...fixtures].sort((a, b) => (a.due_date ?? "9999").localeCompare(b.due_date ?? "9999"));
    const byPriority = [...fixtures].sort((a, b) => b.priority - a.priority);
    const byTitle = [...fixtures].sort((a, b) => a.title.localeCompare(b.title, "zh-CN"));
    expect(byDate[0].title).toBe("修复登录超时");
    expect(byPriority[0].title).toBe("修复登录超时");
    expect(byTitle.map((i) => i.title)).toContain("读技术文章");
    expect(new Set([byDate, byPriority, byTitle].map((a) => a.map((i) => i.title).join("|"))).size).toBe(3);
  });

  it("父子树与统计在 fixture 上稳定", () => {
    const tree = buildTodoTree(fixtures);
    expect(tree.length).toBe(5);
    const groups = splitTodos(fixtures);
    expect(groups.active.length).toBe(5);
    expect(groups.done.length).toBe(0);
  });
});
