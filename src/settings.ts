import { invoke } from "@tauri-apps/api/core";
import { showProblem, type Problem, type SettingsView } from "./api";

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const input = (id: string) => $<HTMLInputElement>(id);
const saved = $("#settings-saved");

function paintPause(until: number | null): void {
  const time = until === null ? "" : new Date(until * 1000).toLocaleTimeString("ko-KR", { hour: "numeric", minute: "2-digit" });
  $("#pause-text").textContent = until === null ? "알림이 켜져 있어." : `${time}까지 알림을 멈췄어. 그동안 온 알림은 끝나면 한 번만 띄울게.`;
  $("#pause").textContent = until === null ? "알림 1시간 멈추기" : "알림 다시 켜기";
}

/** 멈춤 상태만 새로 그린다. 적고 있던 값은 건드리지 않는다. */
export async function renderPause(): Promise<void> {
  paintPause((await invoke<SettingsView>("get_settings")).pausedUntil);
}

export async function renderSettings(): Promise<void> {
  try {
    const s = await invoke<SettingsView>("get_settings");
    input("#alert-minutes").value = String(s.alertMinutes);
    input("#away-minutes").value = String(s.awayMinutes);
    input("#quiet-on").checked = s.quietOn;
    input("#quiet-start").value = s.quietStart;
    input("#quiet-end").value = s.quietEnd;
    input("#autostart").checked = s.autostart;
    saved.hidden = true;
    paintPause(s.pausedUntil);
  } catch (e) {
    showProblem(e as Problem);
  }
}

$<HTMLFormElement>("#settings").addEventListener("input", () => (saved.hidden = true));
$<HTMLFormElement>("#settings").addEventListener("submit", async (e) => {
  e.preventDefault();
  try {
    await invoke("save_settings", {
      settings: {
        alertMinutes: Math.trunc(Number(input("#alert-minutes").value)),
        awayMinutes: Math.trunc(Number(input("#away-minutes").value)),
        quietOn: input("#quiet-on").checked,
        quietStart: input("#quiet-start").value,
        quietEnd: input("#quiet-end").value,
      },
      autostart: input("#autostart").checked,
    });
    showProblem(null);
    saved.hidden = false;
  } catch (e) {
    showProblem(e as Problem);
  }
});
$("#pause").addEventListener("click", () => invoke("toggle_pause").catch((e) => showProblem(e as Problem)));
