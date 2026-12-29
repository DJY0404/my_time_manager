import { invoke } from "@tauri-apps/api/core";

export interface Task {
  id: number;
  title: string;
  estimateMinutes: number;
  status: "planned" | "running" | "done" | "failed";
  workedSeconds: number;
  mustDo: boolean;
  carried: boolean;
  extendedMinutes: number;
}
export interface Running {
  sessionId: number;
  taskId: number;
  title: string;
  sessionSeconds: number;
  workedSeconds: number;
  estimateMinutes: number;
  extendedMinutes: number;
  awaySince: number | null;
  unansweredSeconds: number;
}
export interface View {
  tasks: Task[];
  running: Running | null;
  alert: "interval" | "estimate" | "return" | "restart" | null;
  reason: string | null;
  ask: { why: "stop" | "fail"; id: number; title: string; reason: string } | null;
  tomorrowDay: string;
  tomorrow: Task[];
  snoozed: boolean;
  leftovers: Task[];
  askCarry: boolean;
}
export interface RecordRow {
  id: number;
  failReason: string | null;
  title: string;
  estimateMinutes: number;
  extendedMinutes: number;
  status: "done" | "failed" | "running" | "left" | "deleted";
  workedSeconds: number;
  unansweredSeconds: number;
  finishedAt: number | null;
  spans: [number, number | null, string | null][];
  leftMinutes: number;
}
export interface DayRecord {
  day: string;
  today: string;
  rows: RecordRow[];
}
export interface Problem {
  field: "title" | "time" | "save" | "settings";
  message: string;
}

export interface SettingsView {
  alertMinutes: number;
  awayMinutes: number;
  quietOn: boolean;
  quietStart: string;
  quietEnd: string;
  autostart: boolean;
  pausedUntil: number | null;
}

export const getView = () => invoke<View>("view");

export function minutesText(minutes: number): string {
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return [h ? `${h}시간` : "", m || !h ? `${m}분` : ""].filter(Boolean).join(" ");
}

export function clockText(seconds: number): string {
  const two = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(seconds / 3600);
  return `${h ? `${h}:` : ""}${two(Math.floor(seconds / 60) % 60)}:${two(seconds % 60)}`;
}

export function showProblem(problem: Partial<Problem> | string | null): void {
  const box = document.querySelector<HTMLElement>("#problem")!;
  box.hidden = problem === null;
  box.textContent = problem === null ? "" : typeof problem === "string" ? problem : (problem.message ?? String(problem));
}
