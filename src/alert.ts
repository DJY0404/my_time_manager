import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getView, minutesText, showProblem, type Problem } from "./api";

let taskId: number | null = null;

async function paint(): Promise<void> {
  const { running } = await getView();
  taskId = running?.taskId ?? null;
  if (running) {
    document.querySelector("#message")!.textContent = `${running.title} 시작한 지 ${minutesText(Math.floor(running.sessionSeconds / 60))} 지났어`;
  }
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
on("#complete", () => invoke("complete_task", { id: taskId }));
on("#stop", () => invoke("stop_task"));
void listen("changed", paint);
setInterval(paint, 5000);
void paint();
