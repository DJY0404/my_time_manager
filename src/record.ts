import { invoke } from "@tauri-apps/api/core";
import { minutesText, showProblem, type DayRecord, type Problem, type RecordRow } from "./api";

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const labels: Record<RecordRow["status"], string> = { done: "완료", failed: "못했음", running: "진행 중", left: "남음", deleted: "삭제함" };
/** null이면 오늘. 자정이 지나도 오늘을 따라간다. */
let selected: string | null = null;
let shown: DayRecord | null = null;

const clock = (seconds: number) => new Date(seconds * 1000).toLocaleTimeString("ko-KR", { hour: "numeric", minute: "2-digit" });
const minutes = (seconds: number) => minutesText(Math.round(seconds / 60));
const date = (day: string) => new Date(`${day}T00:00:00`);

function move(day: string, by: number): string {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(Date.UTC(y, m - 1, d + by)).toISOString().slice(0, 10);
}

function line(className: string, text: string): HTMLElement {
  return Object.assign(document.createElement("span"), { className, textContent: text });
}

function rowView(row: RecordRow): HTMLLIElement {
  const li = document.createElement("li");
  li.className = `record ${row.status}`;
  const when = row.status === "done" && row.finishedAt !== null ? `${clock(row.finishedAt)} ` : "";
  li.append(line("title", row.title), line(`badge ${row.status}`, when + labels[row.status]));
  const estimate = `예상 ${minutesText(row.estimateMinutes)}${row.extendedMinutes ? ` (+${minutesText(row.extendedMinutes)})` : ""}`;
  li.append(line("detail", row.spans.length ? `${estimate} · 실제 ${minutes(row.workedSeconds)}` : `${estimate} · 시간 기록 없음`));
  if (row.spans.length) li.append(line("detail", row.spans.map(([a, b, why]) => `${clock(a)} ~ ${b === null ? "지금" : clock(b)}${why ? ` (중단: ${why})` : ""}`).join(", ")));
  if (row.status === "failed") {
    if (row.failReason) li.append(line("detail why", `못한 이유: ${row.failReason}`));
    const write = Object.assign(document.createElement("button"), { type: "button", textContent: row.failReason ? "이유 고치기" : "이유 적기" });
    write.addEventListener("click", async () => {
      try {
        await invoke("ask_fail_reason", { id: row.id });
        $("#stopped").scrollIntoView({ block: "nearest" });
      } catch (e) {
        showProblem(e as Problem);
      }
    });
    li.append(write);
  }
  if (row.unansweredSeconds >= 30) li.append(line("detail", `자리 비움 ${minutes(row.unansweredSeconds)}은 답이 없어서 쉰 시간으로 계산했어`));
  return li;
}

export async function renderRecord(): Promise<void> {
  try {
    shown = await invoke<DayRecord>("record", { day: selected });
  } catch (e) {
    return showProblem(e as Problem);
  }
  const { day, today, rows } = shown;
  $("#day-name").textContent = date(day).toLocaleDateString("ko-KR", { year: "numeric", month: "long", day: "numeric", weekday: "short" });
  $<HTMLInputElement>("#day").value = day;
  $<HTMLInputElement>("#day").max = today;
  $<HTMLButtonElement>("#next-day").disabled = day === today;
  const count = (status: RecordRow["status"]) => rows.filter((r) => r.status === status).length;
  const left = rows.filter((r) => r.status === "left" || r.status === "running");
  const parts = [["총 작업 시간", minutes(rows.reduce((sum, r) => sum + r.workedSeconds, 0))], ["완료", `${count("done")}개`]];
  if (count("failed")) parts.push(["못했음", `${count("failed")}개`]);
  if (left.length) parts.push([day === today ? `남은 일, ${minutesText(left.reduce((sum, r) => sum + r.leftMinutes, 0))}` : "남은 일", `${left.length}개`]);
  $("#day-total").className = rows.length ? "stats" : "";
  if (!rows.length) $("#day-total").textContent = "이날은 기록이 없어.";
  else $("#day-total").replaceChildren(...parts.map(([name, value]) => {
    const box = document.createElement("div");
    box.append(line("name", `${name} `), line("value", value));
    return box;
  }));
  $("#rows").replaceChildren(...rows.map(rowView));
}

export function showToday(): void {
  selected = null;
}

function go(day: string): void {
  selected = shown && day >= shown.today ? null : day;
  void renderRecord();
}

$("#prev-day").addEventListener("click", () => shown && go(move(shown.day, -1)));
$("#next-day").addEventListener("click", () => shown && go(move(shown.day, 1)));
$<HTMLInputElement>("#day").addEventListener("change", (e) => {
  const { value } = e.target as HTMLInputElement;
  if (value) go(value);
});
