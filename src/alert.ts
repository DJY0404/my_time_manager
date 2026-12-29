import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getView, minutesText, showProblem, type Problem } from "./api";

let taskId: number | null = null;

async function paint(): Promise<void> {
  const { running, alert } = await getView();
  taskId = running?.taskId ?? null;
  if (!running) return;
  const estimate = alert === "estimate";
  document.querySelector<HTMLElement>("#continue")!.hidden = estimate;
  document.querySelector<HTMLElement>("#extend")!.hidden = !estimate;
  document.querySelector("#title")!.textContent = running.title;
  document.querySelector("#message")!.textContent = estimate
    ? `예상한 ${minutesText(running.estimateMinutes + running.extendedMinutes)}이 됐어. 끝났어? 더 할래?`
    : `시작한 지 ${minutesText(Math.floor(running.sessionSeconds / 60))} 지났어`;
}

function on(id: string, action: () => Promise<unknown>): void {
  document.querySelector(id)!.addEventListener("click", async () => {
    try {
      await action();
      showProblem(null);
    } catch (e) {
      showProblem(e as Problem);
    }
  });
}

on("#continue", () => invoke("dismiss_alert"));
on("#extend", () => invoke("extend_task"));
on("#complete", () => (taskId === null ? invoke("dismiss_alert") : invoke("complete_task", { id: taskId })));
on("#stop", () => invoke("stop_task"));
void listen("changed", paint);
setInterval(paint, 5000);
void paint();
