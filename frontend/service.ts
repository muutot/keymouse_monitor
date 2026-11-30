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
/// Foreground app usage time. Only the desktop collector records this (it
/// needs a 5s sampler + GetLastInputInfo); demo/browser previews have none.
export async function getForegroundTime(
  start: string,
  end: string,
  demo: boolean,
): Promise<ForegroundReport> {
  if (demo || !desktop)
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
