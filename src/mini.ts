import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { clockText, getView, paintBar } from "./api";

const text = (id: string, value: string): void => {
  document.querySelector(id)!.textContent = value;
};

async function paint(): Promise<void> {
  const { running } = await getView();
  if (!running) return;
  text("#name", running.title);
  text("#clock", clockText(running.sessionSeconds));
  paintBar(document.querySelector(".bar")!, running);
  // 나눠서 한 일이면 전체 시간도 함께 보여준다.
  document.body.classList.toggle("away", running.awaySince !== null);
  if (running.awaySince !== null) return text("#sum", "자리 비움");
  text("#sum", running.workedSeconds > running.sessionSeconds ? `합계 ${clockText(running.workedSeconds)}` : "");
}

document.querySelector("#hide")!.addEventListener("click", () => invoke("hide_mini"));
void listen("changed", paint);
setInterval(paint, 1000);
void paint();
