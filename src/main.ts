import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { clockText, getView, minutesText, showProblem, type Problem, type Task } from "./api";

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const list = $<HTMLUListElement>("#tasks");
const draft = $<HTMLFormElement>("#draft");
const draftTitle = $<HTMLInputElement>("#title");
const draftTime = $<HTMLInputElement>("#time");
let editing: number | null = null;

function button(label: string, action: () => void, name = ""): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = label;
  b.className = name;
  b.addEventListener("click", action);
  return b;
}

async function run(command: string, args = {}): Promise<void> {
  try {
    await invoke(command, args);
    showProblem(null);
  } catch (e) {
    showProblem(e as Problem);
  }
}

/** 저장하고, 잘못된 칸이 있으면 표시하고 그 칸으로 돌아간다. */
async function submit(command: string, title: HTMLInputElement, time: HTMLInputElement, extra = {}): Promise<boolean> {
  title.classList.remove("bad");
  time.classList.remove("bad");
  try {
    await invoke(command, { title: title.value, time: time.value, ...extra });
    showProblem(null);
    return true;
  } catch (e) {
    const problem = e as Problem;
    showProblem(problem);
    const field = problem.field === "title" ? title : problem.field === "time" ? time : null;
    field?.classList.add("bad");
    field?.focus();
    return false;
  }
}

function editRow(task: Task): HTMLLIElement {
  const row = document.createElement("li");
  const form = document.createElement("form");
  const title = Object.assign(document.createElement("input"), { value: task.title, ariaLabel: "할 일" });
  const time = Object.assign(document.createElement("input"), { value: minutesText(task.estimateMinutes), ariaLabel: "예상 시간", className: "time" });
  const save = document.createElement("button");
  save.textContent = "저장";
  const close = () => {
    editing = null;
    showProblem(null);
    void render();
  };
  form.append(title, time, save, button("취소", close));
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (await submit("update_task", title, time, { id: task.id })) close();
  });
  form.addEventListener("keydown", (e) => e.key === "Escape" && close());
  row.append(form);
  queueMicrotask(() => title.focus());
  return row;
}

function taskRow(task: Task): HTMLLIElement {
  const row = document.createElement("li");
  row.className = task.status;
  const title = Object.assign(document.createElement("span"), { className: "title", textContent: task.title });
  const time = Object.assign(document.createElement("span"), { className: "worked" });
  time.dataset.task = String(task.id);
  row.append(title, time);
  if (task.status === "planned") row.append(button(task.workedSeconds ? "이어서" : "시작", () => run("start_task", { id: task.id }), "primary"));
  if (task.status === "running") row.append(button("중단", () => run("stop_task")));
  if (task.status !== "done") {
    row.append(button("완료", () => run("complete_task", { id: task.id })));
    row.append(button("수정", () => { editing = task.id; void render(); }));
  }
  row.append(button("삭제", () => confirm(`"${task.title}" 삭제할까?`) && run("delete_task", { id: task.id })));
  return row;
}

function paintTimes(tasks: Task[]): void {
  for (const task of tasks) {
    const cell = list.querySelector<HTMLElement>(`[data-task="${task.id}"]`);
    if (cell) cell.textContent = `${task.workedSeconds ? `${clockText(task.workedSeconds)} / ` : ""}${minutesText(task.estimateMinutes)}`;
  }
}

async function render(): Promise<void> {
  try {
    const { tasks } = await getView();
    // 고치는 중인 줄은 다른 변화가 있어도 적던 내용을 지키기 위해 그대로 둔다.
    const kept = editing === null ? null : list.querySelector<HTMLLIElement>(`li[data-editing="${editing}"]`);
    list.replaceChildren(
      ...tasks.map((t) => {
        if (t.id !== editing) return taskRow(t);
        const row = kept ?? editRow(t);
        row.dataset.editing = String(t.id);
        return row;
      }),
    );
    paintTimes(tasks);
    $("#hint").hidden = tasks.length > 0;
    $("#total").textContent = `예상 시간 합계: ${minutesText(tasks.reduce((sum, t) => sum + t.estimateMinutes, 0))}`;
  } catch (e) {
    showProblem(e as Problem);
  }
}

draft.addEventListener("submit", async (e) => {
  e.preventDefault();
  if (await submit("add_task", draftTitle, draftTime)) {
    draft.reset();
    draftTitle.focus();
  }
});

void listen("changed", render);
void listen<string>("problem", (e) => showProblem(e.payload));
setInterval(async () => {
  if (!document.hidden) paintTimes((await getView().catch(() => ({ tasks: [] }))).tasks);
}, 1000);
void render();
draftTitle.focus();
