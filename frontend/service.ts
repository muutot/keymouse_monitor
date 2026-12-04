import { invoke, isTauri } from "@tauri-apps/api/core";
import type { ForegroundReport, Report, Status } from "./types";
import { demoReport, dateKey, reportCSV } from "./lib";
export const desktop = isTauri();
export const initialDemo =
  !desktop && new URLSearchParams(location.search).get("demo") === "1";
let paused = false;
export async function getReport(
  start: string,
  end: string,
  demo: boolean,
): Promise<Report> {
  if (demo) return demoReport(start, end);
  if (!desktop)
    throw new Error("请在 Tauri 桌面端连接真实采集数据，或打开演示预览。");
  return invoke("get_report", { start, end });
}
/** Deterministic pseudo-random from a string seed (demo data only). */
function fgSeedRandom(seed: string): () => number {
  let h = 2166136261;
  for (let i = 0; i < seed.length; i++) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return () => {
    h = Math.imul(h ^ (h >>> 15), 2246822507);
    h = Math.imul(h ^ (h >>> 13), 3266489909);
    return ((h ^= h >>> 16) >>> 0) / 4294967296;
  };
}

/// Synthetic foreground data for the demo preview (browser has no sampler):
/// a plausible workday shape — IDE after breakfast, meetings midday, browser
/// throughout, some game at night. Same seed for a date always yields the
/// same shape, so switching ranges stays stable.
function demoForeground(
  start: string,
  end: string,
): ForegroundReport {
  const dayMs = (d: string) => new Date(d + "T12:00:00").getTime();
  const shiftDate = (d: string, days: number) =>
    dateKey(new Date(dayMs(d) + days * 86400000));
  const weekdayOf = (d: string) => new Date(d + "T12:00:00").getDay();
  const rand = fgSeedRandom("fg-" + start + "-" + end);
  const PROFILE = [
    { app: "Code.exe", category: "code", weight: 0.34 },
    { app: "chrome.exe", category: "browse", weight: 0.26 },
    { app: "WINWORD.EXE", category: "office", weight: 0.14 },
    { app: "Telegram.exe", category: "talk", weight: 0.1 },
    { app: "steam.exe", category: "game", weight: 0.1 },
    { app: "explorer.exe", category: "other", weight: 0.06 },
  ];
  const HOUR_MIX: Record<number, string[]> = {
    9: ["Code.exe", "chrome.exe"],
    10: ["Code.exe", "chrome.exe"],
    11: ["Code.exe", "Telegram.exe"],
    14: ["WINWORD.EXE", "chrome.exe"],
    15: ["Code.exe", "chrome.exe"],
    16: ["Code.exe", "Telegram.exe"],
    20: ["steam.exe", "chrome.exe"],
    21: ["steam.exe", "chrome.exe"],
  };
  const byDate: ForegroundReport["by_date"] = [];
  const perApp = new Map<string, number>();
  for (
    let d = start;
    d <= end;
    d = shiftDate(d, 1)
  ) {
    const wd = weekdayOf(d);
    const isWeekend = wd === 0 || wd === 6;
    const dayRand = fgSeedRandom("fg-day-" + d);
    const scale = isWeekend ? 0.35 : 0.8 + dayRand() * 0.4;
    const daySeconds = Math.round(6 * 3600 * scale);
    const cats = new Map<string, number>();
    for (const [hourStr, apps] of Object.entries(HOUR_MIX)) {
      const hour = Number(hourStr);
      const slot = Math.round(
        ((isWeekend ? 0.4 : 1) * (0.6 + dayRand() * 0.8) * 3600) / 2,
      );
      for (const app of apps) {
        const profile = PROFILE.find((pr) => pr.app === app)!;
        const secs = Math.round(slot * profile.weight * 2 * (0.7 + dayRand() * 0.6));
        if (secs <= 0) continue;
        cats.set(
          profile.category,
          (cats.get(profile.category) ?? 0) + secs,
        );
        perApp.set(app, (perApp.get(app) ?? 0) + secs);
      }
    }
    byDate.push({
      date: d,
      categories: [...cats].map(([category, seconds]) => ({
        category,
        seconds,
      })),
    });
  }
  void rand;
  const total = [...perApp.values()].reduce((s, v) => s + v, 0);
  const categories = new Map<string, number>();
  for (const day of byDate) {
    for (const c of day.categories) {
      categories.set(
        c.category,
        (categories.get(c.category) ?? 0) + c.seconds,
      );
    }
  }
  const apps = [...perApp]
    .map(([app, seconds]) => ({
      app,
      seconds,
      category:
        PROFILE.find((pr) => pr.app === app)?.category ?? "other",
    }))
    .sort((a, b) => b.seconds - a.seconds);
  const byHour = Array.from({ length: 24 }, (_, hour) => {
    const names = HOUR_MIX[hour];
    if (!names) return { hour, categories: [] };
    const cats = new Map<string, number>();
    for (const app of names) {
      const profile = PROFILE.find((pr) => pr.app === app)!;
      const dayRand = fgSeedRandom(`fg-hour-${start}-${hour}-${app}`);
      const secs = Math.round(900 + dayRand() * 2100);
      cats.set(profile.category, (cats.get(profile.category) ?? 0) + secs);
    }
    return {
      hour,
      categories: [...cats].map(([category, seconds]) => ({
        category,
        seconds,
      })),
    };
  });
  return {
    start,
    end,
    total_seconds: total,
    apps,
    categories: [...categories]
      .map(([category, seconds]) => ({ category, seconds }))
      .sort((a, b) => b.seconds - a.seconds),
    by_date: byDate,
    by_hour: byHour,
    categories_meta: DEMO_CATEGORIES,
    assignments: [
      { app: "Code.exe", category: "code" },
      { app: "chrome.exe", category: "browse" },
      { app: "steam.exe", category: "game" },
    ],
  };
}

/// Foreground app usage time. Only the desktop collector records this (it
/// needs a 5s sampler + GetLastInputInfo); demo/browser previews get synthetic
/// data shaped like a plausible workday so the charts are not empty.
export async function getForegroundTime(
  start: string,
  end: string,
  demo: boolean,
): Promise<ForegroundReport> {
  if (demo) return demoForeground(start, end);
  if (!desktop)
    return {
      start,
      end,
      total_seconds: 0,
      apps: [],
      categories: [],
      by_date: [],
      by_hour: [],
    };
  return invoke("get_foreground_time", { start, end });
}

// ---- User-defined foreground app categories --------------------------------
export type CategoryDef = {
  id: string;
  name: string;
  color: string;
  sort_order?: number;
  builtin?: boolean;
};
export type AppAssignment = { app: string; category: string };

const DEMO_CATEGORIES: CategoryDef[] = [
  { id: "code", name: "开发", color: "#a78bfa", builtin: true },
  { id: "browse", name: "浏览", color: "#60a5fa", builtin: true },
  { id: "office", name: "办公", color: "#fbbf24", builtin: true },
  { id: "talk", name: "沟通", color: "#34d399", builtin: true },
  { id: "design", name: "设计", color: "#fb7185", builtin: true },
  { id: "video", name: "影音", color: "#c084fc", builtin: true },
  { id: "game", name: "游戏", color: "#f472b6", builtin: true },
  { id: "other", name: "其它", color: "#94a3b8", builtin: true },
];
export async function listCategories(): Promise<CategoryDef[]> {
  if (!desktop) return DEMO_CATEGORIES;
  return invoke("list_categories");
}
export async function createCategory(input: {
  id: string;
  name: string;
  color: string;
}): Promise<CategoryDef> {
  if (!desktop) return { ...input, sort_order: 0 };
  return invoke("create_category", { input });
}
export async function updateCategory(
  id: string,
  patch: { name?: string; color?: string },
): Promise<void> {
  if (desktop) await invoke("update_category", { id, patch });
}
export async function deleteCategory(id: string): Promise<void> {
  if (desktop) await invoke("delete_category", { id });
}
export async function assignAppCategory(
  app: string,
  category: string,
): Promise<void> {
  if (desktop) await invoke("assign_app_category", { app, category });
}
export async function unassignApp(app: string): Promise<void> {
  if (desktop) await invoke("unassign_app", { app });
}
export async function listUnclassifiedApps(): Promise<string[]> {
  if (!desktop) return [];
  return invoke("list_unclassified_apps");
}

export async function getStatus(demo: boolean): Promise<Status> {
  if (demo) {
    const today = dateKey(new Date());
    return {
      paused,
      today,
      counts: demoReport(today, today).current.counts,
      kps: 0,
      cps: 0,
      app: "code.exe",
      backend: "演示数据",
      listener: "未连接采集器",
      data_dir: "演示模式 · 不访问本地统计数据库",
      last_saved: null,
      save_error: null,
      save_interval_secs: 60,
    };
  }
  if (!desktop) throw new Error("桌面采集器未连接");
  return invoke("get_status");
}
/// Display icons for foreground apps (exe name -> PNG data URL). Running apps
/// resolve fresh from their process; apps that are merely closed come back
/// from the persistent icons/ disk cache; never-seen apps come back absent.
export async function getAppIcons(apps: string[]): Promise<Record<string, string>> {
  if (!desktop || apps.length === 0) return {};
  return invoke<Record<string, string>>("get_app_icons", { apps });
}

/**
 * Merge freshly resolved icons into an icon cache state. A `""` value marks a
 * request that came back empty (the app was never seen, not even on disk); it
 * is retried on the next report refresh instead of being treated as
 * permanent — an app launched later (e.g. Qoder) then picks up its icon
 * without a restart. Shared by the report and foreground effects — both feed
 * the same one cache.
 */
// Dedupe StrictMode's double-invocation of effects and share one cache across
// every caller (report + foreground effects feed the same icon state).
const iconRequestsInFlight = new Set<string>();
// Mirror of the React icon state so `missing` can be computed OUTSIDE a state
// updater: side effects inside updaters are unsafe under Concurrent React
// (a discarded updater would still fire its IPC request).
const iconCache: Record<string, string> = {};

export function ingestAppIcons(
  setIcons: (updater: (prev: Record<string, string>) => Record<string, string>) => void,
  names: string[],
  isCancelled: () => boolean,
) {
  // Falsy (`""` placeholder or absent) = still needs resolving; a real data
  // URL is truthy and is never re-requested.
  const missing = names.filter(
    (app) => !iconCache[app] && !iconRequestsInFlight.has(app),
  );
  if (missing.length === 0) return;
  for (const app of missing) {
    iconRequestsInFlight.add(app);
    iconCache[app] = "";
  }
  // Pure updater: marks placeholders only, no side effects.
  setIcons((prev) => {
    const next = { ...prev };
    for (const app of missing) if (!next[app]) next[app] = "";
    return next;
  });
  // One batched IPC for all newly unresolved apps.
  getAppIcons(missing)
    .then((icons) => {
      Object.assign(iconCache, icons);
      if (!isCancelled() && Object.keys(icons).length > 0)
        setIcons((cur) => ({ ...cur, ...icons }));
    })
    .finally(() => {
      for (const app of missing) iconRequestsInFlight.delete(app);
    });
}
export async function pause(value: boolean, demo: boolean) {
  if (demo) {
    paused = value;
    return getStatus(true);
  }
  return invoke<Status>("set_paused", { paused: value });
}
function download(text: string, name: string, type: string) {
  const url = URL.createObjectURL(new Blob([text], { type }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  URL.revokeObjectURL(url);
}
export async function exportFile(
  report: Report,
  demo: boolean,
  format: "json" | "csv",
) {
  const name = "keymouse-" + report.start + "_" + report.end + "." + format;
  const text =
    format === "csv"
      ? reportCSV(report)
      : demo
        ? JSON.stringify({ schema: "keymouse-preview/v1", report }, null, 2)
        : await invoke<string>("export_data");
  if (!desktop) {
    download(
      text,
      name,
      format === "csv" ? "text/csv;charset=utf-8" : "application/json",
    );
    return true;
  }
  const { save } = await import("@tauri-apps/plugin-dialog");
  const { writeTextFile } = await import("@tauri-apps/plugin-fs");
  const file = await save({
    defaultPath: name,
    filters: [
      {
        name: format === "csv" ? "CSV 统计报表" : "JSON 完整备份",
        extensions: [format],
      },
    ],
  });
  if (!file) return false;
  await writeTextFile(file, text);
  return true;
}
export async function selectImport(): Promise<string | null> {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const file = await open({
    multiple: false,
    filters: [{ name: "Keymouse JSON 备份", extensions: ["json"] }],
  });
  if (!file) return null;
  const { readTextFile } = await import("@tauri-apps/plugin-fs");
  return readTextFile(file);
}
export async function getAutostart(): Promise<boolean> {
  if (!desktop) return false;
  return invoke<boolean>("get_autostart");
}
export async function setAutostart(enabled: boolean): Promise<boolean> {
  if (!desktop) return false;
  return invoke<boolean>("set_autostart", { enabled });
}
export type PanelPlacement = { remember: boolean; hasSaved: boolean };
export async function getPanelPlacement(): Promise<PanelPlacement> {
  if (!desktop) return { remember: false, hasSaved: false };
  return invoke<PanelPlacement>("get_panel_placement");
}
export async function setPanelRemember(enabled: boolean): Promise<void> {
  if (!desktop) return;
  return invoke("set_panel_remember", { enabled });
}
export async function resetPanelPlacement(): Promise<void> {
  if (!desktop) return;
  return invoke("reset_panel_placement");
}
