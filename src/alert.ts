import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getView, minutesText, showProblem, type Problem, type Running, type View } from "./api";

type Kind = NonNullable<View["alert"]>;
interface Choice {
  id: string;
  label: string;
  action: (taskId: number) => Promise<unknown>;
}

const complete: Choice = { id: "complete", label: "완료", action: (id) => invoke("complete_task", { id }) };
const stop: Choice = { id: "stop", label: "중단", action: () => invoke("stop_task") };

const choices: Record<Kind, Choice[]> = {
  interval: [{ id: "continue", label: "계속", action: () => invoke("dismiss_alert") }, complete, stop],
  estimate: [{ id: "extend", label: "15분 연장", action: () => invoke("extend_task") }, complete, stop],
  return: [
    { id: "worked", label: "일했음", action: () => invoke("answer_return", { worked: true }) },
    { id: "rested", label: "쉬었음", action: () => invoke("answer_return", { worked: false }) },
  ],
  restart: [{ id: "resume", label: "이어하기", action: () => invoke("resume_task") }, complete, stop],
};

const minutes = (seconds: number) => minutesText(Math.max(1, Math.floor(seconds / 60)));
const messages: Record<Kind, (r: Running) => string> = {
  interval: (r) => `시작한 지 ${minutes(r.sessionSeconds)} 지났어`,
  estimate: (r) => `예상한 ${minutesText(r.estimateMinutes + r.extendedMinutes)}이 됐어. 끝났어? 더 할래?`,
  return: (r) => `${minutes(r.unansweredSeconds)} 자리를 비웠어. 비운 동안 일했어?`,
  restart: () => "하던 중에 앱이 꺼졌어. 이어서 할래?",
};

let shown = "";

async function paint(): Promise<void> {
  const { running, alert } = await getView();
  if (!running || !alert) return;
  document.querySelector("#title")!.textContent = running.title;
  document.querySelector("#message")!.textContent = messages[alert](running);
  // 누르는 도중에 버튼이 바뀌지 않도록 알림이 달라졌을 때만 새로 그린다.
  const key = `${alert}:${running.sessionId}`;
  if (key === shown) return;
  shown = key;
  document.querySelector(".buttons")!.replaceChildren(
    ...choices[alert].map((choice, i) => {
      const button = document.createElement("button");
      button.id = choice.id;
      button.textContent = choice.label;
      button.className = i === 0 ? "primary" : "";
      button.addEventListener("click", async () => {
        try {
          await choice.action(running.taskId);
          showProblem(null);
        } catch (e) {
          showProblem(e as Problem);
        }
      });
      return button;
    }),
  );
}

void listen("changed", paint);
setInterval(paint, 5000);
void paint();
