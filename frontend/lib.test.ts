import { describe, it, expect } from "vitest";
import {
  shiftDate,
  delta,
  classify,
  demoReport,
  reportCSV,
  appInsights,
  topShare,
  appName,
  sessionBuckets,
  sessionHours,
  heatRgb,
  startOfWeek,
  startOfMonth,
  presetRange,
  presetLabel,
  RANGE_PRESETS,
} from "./lib";
describe("统计口径", () => {
  it("appName 只去掉真正的 .exe 后缀", () => {
    expect(appName("foo.exe")).toBe("foo");
    expect(appName("foo.EXE")).toBe("foo");
    expect(appName("fooXexe")).toBe("fooXexe");
    expect(appName("code.exe")).toBe("Visual Studio Code");
  });
  it("滚动不会混进鼠标点击", () =>
    expect(classify({ a: 10, m_left: 2, m_scroll_up: 8 })).toEqual({
      keys: 10,
      clicks: 2,
      scrolls: 8,
      total: 20,
    }));
  it("零基期不编造增长百分比", () => expect(delta(100, 0)).toBeNull());
  it("日期跨月跨年正确", () => {
    expect(shiftDate("2026-01-01", -1)).toBe("2025-12-31");
    expect(shiftDate("2024-03-01", -1)).toBe("2024-02-29");
  });
  it("比较等长且日总量一致", () => {
    const r = demoReport("2026-11-22", "2026-11-28");
    expect(r.previous_start).toBe("2026-11-15");
    expect(r.current.daily.length).toBe(7);
    expect(r.current.daily.reduce((s, d) => s + d.total, 0)).toBe(
      r.current.totals.total,
    );
  });
  it("导出保留 CSV BOM 与键位", () => {
    const csv = reportCSV(demoReport("2026-11-28", "2026-11-28"));
    expect(csv.charCodeAt(0)).toBe(0xfeff);
    expect(csv).toContain('"space"');
  });
  it("应用洞察保留输入占比、活跃占比与强度", () => {
    const period = demoReport("2026-11-22", "2026-11-28").current;
    const insights = appInsights(period);
    expect(insights[0].app).toBe("code.exe");
    expect(insights.reduce((sum, app) => sum + app.share, 0)).toBeCloseTo(100);
    expect(insights.every((app) => app.inputs_per_minute >= 0)).toBe(true);
    expect(topShare(insights.map((app) => app.total), 3)).toBeCloseTo(88, 1);
  });
  it("输入强度只使用分钟日志自身的计数与秒数", () => {
    const period = demoReport("2026-11-22", "2026-11-28").current;
    const insights = appInsights(period);
    for (const app of insights) {
      expect(app.journal_inputs).toBe(
        (period.activity.apps.find((a) => a.app === app.app)?.keys ?? 0) +
          (period.activity.apps.find((a) => a.app === app.app)?.clicks ?? 0) +
          (period.activity.apps.find((a) => a.app === app.app)?.scrolls ?? 0),
      );
      if (app.active_seconds > 0) {
        // 上限 6480 次/分 = 108 次/秒，远超人类速度且物理上仅当计时口径错误时可达。
        expect(app.inputs_per_minute).toBeLessThanOrEqual(6480);
      }
    }
  });
  it("会话按活跃时长分桶并按开始小时聚合", () => {
    const sessions = [
      { start: "2026-11-28T09:00:00", end: "2026-11-28T09:03:00", keys: 10, clicks: 2, active_seconds: 180 },
      { start: "2026-11-28T16:00:00", end: "2026-11-28T16:10:00", keys: 20, clicks: 4, active_seconds: 600 },
      { start: "2026-11-28T16:30:00", end: "2026-11-28T17:00:00", keys: 30, clicks: 6, active_seconds: 1500 },
    ];
    expect(sessionBuckets(sessions).map((bucket) => bucket.count)).toEqual([1, 0, 1, 1]);
    const hours = sessionHours(sessions);
    expect(hours[9].count).toBe(1);
    expect(hours[16]).toMatchObject({ count: 2, inputs: 60 });
  });
  it("键位热力使用多段彩色映射", () => {
    expect(heatRgb(0, 100)).toBe("88 152 200");
    expect(heatRgb(100, 100)).toBe("148 104 201");
    expect(heatRgb(50, 100)).not.toBe(heatRgb(100, 100));
  });
  it("周起始按周一算，跨月跨年正确", () => {
    expect(startOfWeek("2026-12-06")).toBe("2026-11-30"); // 周日
    expect(startOfWeek("2026-12-07")).toBe("2026-12-07"); // 周一
    expect(startOfWeek("2026-01-01")).toBe("2025-12-29");
  });
  it("月起始固定在 1 号", () => {
    expect(startOfMonth("2026-11-30")).toBe("2026-11-01");
    expect(startOfMonth("2026-01-01")).toBe("2026-01-01");
  });
  it("快捷筛选器含当日/本周/本月且区间闭合", () => {
    const today = "2026-11-30"; // 周一
    expect(RANGE_PRESETS).toEqual(["day", "week", "month", "7d", "30d"]);
    expect(presetRange("day", today)).toEqual({ start: today, end: today });
    expect(presetRange("week", today)).toEqual({
      start: "2026-11-30",
      end: today,
    });
    expect(presetRange("month", today)).toEqual({
      start: "2026-11-01",
      end: today,
    });
    expect(presetRange("7d", today)?.start).toBe("2026-11-24");
    expect(presetRange("30d", today)?.start).toBe("2026-11-01");
    expect(presetRange("custom", today)).toBeNull();
    expect(presetLabel("week")).toBe("本周");
    expect(presetLabel("month")).toBe("本月");
  });
});
