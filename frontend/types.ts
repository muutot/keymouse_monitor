export type Totals = {
  keys: number;
  clicks: number;
  scrolls: number;
  total: number;
};
export type Point = {
  label: string;
  keys: number;
  clicks: number;
  scrolls: number;
  active_seconds: number;
};
export type Session = {
  start: string;
  end: string;
  keys: number;
  clicks: number;
  active_seconds: number;
};
export type AppStat = {
  app: string;
  keys: number;
  clicks: number;
  total: number;
};
export type Activity = {
  active_seconds: number;
  active_minutes: number;
  keys_per_active_minute: number;
  hourly: Point[];
  daily: Point[];
  apps: (AppStat & { active_seconds: number; scrolls: number })[];
  sessions: Session[];
  session_count: number;
  longest_session_seconds: number;
  coverage_start: string | null;
};
export type LiveCountUpdate = {
  key: string;
  count: number;
  date: string;
  revision: number;
};
export type LiveCountSnapshot = {
  revision: number;
  days: Record<string, Record<string, number>>;
};
export type Period = {
  live_counts?: LiveCountSnapshot;
  totals: Totals;
  counts: Record<string, number>;
  daily: { date: string; total: number }[];
  apps: AppStat[];
  peak_kps: number;
  peak_cps: number;
  active_days: number;
  activity: Activity;
};
export type Report = {
  start: string;
  end: string;
  previous_start: string;
  previous_end: string;
  current: Period;
  previous: Period;
};
export type ForegroundApp = {
  app: string;
  seconds: number;
  category: string;
};
export type ForegroundCategory = {
  category: string;
  seconds: number;
};
export type ForegroundDay = {
  date: string;
  categories: ForegroundCategory[];
};
export type ForegroundHour = {
  hour: number;
  categories: ForegroundCategory[];
};
export type ForegroundReport = {
  start: string;
  end: string;
  total_seconds: number;
  apps: ForegroundApp[];
  categories: ForegroundCategory[];
  by_date: ForegroundDay[];
  by_hour: ForegroundHour[];
  categories_meta?: { id: string; name: string; color: string }[];
  assignments?: { app: string; category: string }[];
};
export type Status = {
  integrity?: { rid: number; label: string; desktop_access: boolean };
  capture_enabled?: boolean;
  paused: boolean;
  today: string;
  counts: Record<string, number>;
  kps: number;
  cps: number;
  app: string;
  backend: string;
  listener: string;
  data_dir: string;
  last_saved: string | null;
  save_error: string | null;
  save_interval_secs: number;
};
export type Page =
  | "overview"
  | "analytics"
  | "keyboard"
  | "apps"
  | "foreground"
  | "sessions"
  | "settings";
