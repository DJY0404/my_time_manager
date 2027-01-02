import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { clockText, getView, minutesText, paintBar, showProblem, timeText, timeValue, type Problem, type Task, type View } from "./api";
import { renderRecord, showToday } from "./record";
import { renderPause, renderSettings } from "./settings";

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const list = $<HTMLUListElement>("#tasks");
const draft = $<HTMLFormElement>("#draft");
const draftTitle = $<HTMLInputElement>("#title");
const draftTime = $<HTMLInputElement>("#time");
const draftStart = $<HTMLInputElement>("#start");
const draftMust = $<HTMLInputElement>("#must");
const proposal = $("#proposal");
let editing: number | null = null;
/** 고치는 줄을 열 때 시작 시간 칸으로 바로 간다. */
let editStart = false;
let dragging = false;
/** 의견을 받아 순서를 고쳤으면, 다시 확인받는 말로 바꾼다. */
let changed = false;
let picking = false;
/** "너무 많아": 빼자고 물어볼 일의 id. 뒤에서부터 하나씩 묻는다. */
let dropping: number[] = [];
let carryOpen = false;
/** 가져오지 않겠다고 체크를 끈 지난 일 */
const unchecked = new Set<number>();

function button(label: string, action: () => void, name = ""): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = label;
  b.className = name;
  b.addEventListener("click", action);
  return b;
}

async function run(command: string, args = {}): Promise<boolean> {
  try {
    await invoke(command, args);
    showProblem(null);
    return true;
  } catch (e) {
    showProblem(e as Problem);
    return false;
  }
}

/** 순서를 바꾸는 의견을 반영하고 다시 확인받는다. */
async function opinion(command: string, args = {}): Promise<void> {
  picking = false;
  dropping = [];
  changed = true;
  if (!(await run(command, args))) changed = false;
  await render();
}

function say(text: string, ...buttons: HTMLButtonElement[]): void {
  const line = document.createElement("p");
  line.textContent = text;
  const row = document.createElement("div");
  row.className = "buttons";
  row.append(...buttons);
  proposal.replaceChildren(line, row);
}

const reasonForm = $<HTMLFormElement>("#stopped");
const reasonInput = $<HTMLInputElement>("#stop-reason");
let asked: View["ask"] = null;

/** 중단하거나 못한 이유를 묻는 칸. 다른 변화로 다시 그려도 적던 글은 그대로 둔다. */
function paintAsk({ ask }: View): void {
  reasonForm.hidden = ask === null;
  if (ask && (ask.id !== asked?.id || ask.why !== asked.why)) {
    const fail = ask.why === "fail";
    reasonInput.value = ask.reason;
    reasonInput.placeholder = fail ? "예: 앞의 일이 오래 걸려서" : "예: 전화가 와서";
    $("#stopped-text").textContent = fail
      ? `"${ask.title}" 왜 못했어? 적어두면 나중에 기록에서 볼 수 있어.`
      : `"${ask.title}" 중단했어. 왜 멈췄는지 적어둘래? 안 적어도 돼.`;
  }
  asked = ask;
}
const answerReason = async (reason: string) => asked === null || (await run("answer_reason", { why: asked.why, id: asked.id, reason }));
/** 적던 이유가 있으면 저장하고 나서 다음 일을 한다. */
const keepReason = async () => !reasonInput.value.trim() || reasonForm.hidden || (await answerReason(reasonInput.value));
async function runAndAsk(command: string, args = {}): Promise<void> {
  if (!(await keepReason()) || !(await run(command, args))) return;
  await render();
  reasonInput.focus();
}
reasonForm.addEventListener("submit", (e) => {
  e.preventDefault();
  void answerReason(reasonInput.value);
});
$("#stop-skip").addEventListener("click", () => answerReason(""));

const undoBar = $("#undo");
let undoTimer = 0;
let undoId = 0;
/** 잘못 눌렀을 때 바로 되돌릴 수 있게 잠깐 띄운다. */
async function completeTask(task: Task): Promise<void> {
  if (!(await run("complete_task", { id: task.id }))) return;
  undoId = task.id;
  undoBar.querySelector("span")!.textContent = `"${task.title}" 완료했어.`;
  undoBar.hidden = false;
  clearTimeout(undoTimer);
  undoTimer = window.setTimeout(() => (undoBar.hidden = true), 8000);
}
async function undo(id: number): Promise<void> {
  if (!(await run("undo_finish", { id }))) return;
  if (id === undoId) undoBar.hidden = true;
  open("tasks");
}
undoBar.querySelector("button")!.addEventListener("click", () => undo(undoId));

/** 지난 일을 오늘로 가져올지 묻는다. 묻는 중이면 true. */
function paintCarry({ leftovers, askCarry, running }: View): boolean {
  const box = $("#carry");
  box.hidden = running !== null || !leftovers.length;
  if (box.hidden) return false;
  if (!askCarry && !carryOpen) {
    box.className = "closed";
    box.replaceChildren(button(`지난 일 ${leftovers.length}개 보기`, () => { carryOpen = true; void render(); }));
    return false;
  }
  box.className = "";
  const ask = document.createElement("p");
  ask.textContent = "전에 못 끝낸 일이 있어. 오늘 할 일로 가져올까?";
  const rows = leftovers.map((t) => {
    const label = document.createElement("label");
    const check = Object.assign(document.createElement("input"), { type: "checkbox", checked: !unchecked.has(t.id) });
    check.addEventListener("change", () => (check.checked ? unchecked.delete(t.id) : unchecked.add(t.id)));
    label.append(check, `${t.title} (${minutesText(t.estimateMinutes)})`);
    const line = document.createElement("div");
    line.className = "leftover";
    line.append(label, button("못했음", () => runAndAsk("fail_task", { id: t.id })));
    return line;
  });
  const carry = async (ids: number[]) => {
    if (await run("carry_tasks", { ids })) carryOpen = false;
    await render();
  };
  const buttons = document.createElement("div");
  buttons.className = "buttons";
  buttons.append(
    button("고른 것 가져오기", () => carry(leftovers.map((t) => t.id).filter((id) => !unchecked.has(id))), "primary"),
    button("오늘은 안 가져올래", () => carry([])),
  );
  box.replaceChildren(ask, ...rows, buttons);
  return true;
}

async function startTask(id: number): Promise<void> {
  changed = false;
  if (await keepReason()) await run("start_task", { id });
}
function edit(id: number, start = false): void {
  editing = id;
  editStart = start;
  void render();
}

function paintProposal({ tasks, running, reason, snoozed }: View, asking: boolean): void {
  const planned = tasks.filter((t) => t.status === "planned" && !t.later);
  const waiting = tasks.find((t) => t.later);
  const first = planned[0];
  proposal.hidden = asking || running !== null || (!first && !tasks.length);
  if (proposal.hidden) return;
  if (!first && waiting) return say(`다음 일은 ${timeText(waiting.startAt!)} "${waiting.title}". 시간이 되면 알려줄게.`, button("지금 시작", () => startTask(waiting.id)));
  if (!first) {
    const text = tasks.some((t) => t.status === "failed") ? "오늘 할 일은 여기까지야." : "오늘 할 일을 다 끝냈어!";
    return say(text, button("오늘 기록 보기", () => open("record")));
  }
  if (snoozed) return say("10분 뒤에 다시 물어볼게.", button("지금 정하기", () => run("ask_now")));

  dropping = dropping.filter((id) => planned.some((t) => t.id === id));
  const drop = planned.find((t) => t.id === dropping[0]);
  if (drop) {
    const next = () => { dropping.shift(); void render(); };
    return say(
      `"${drop.title}" 오늘은 뺄까? 지우지 않고 다음 날 가져올지 물어볼게.`,
      button("뺄게", async () => { changed = true; await run("postpone_task", { id: drop.id }); }, "primary"),
      button("그대로 둘게", next),
      button("그만 뺄래", () => { dropping = []; void render(); }),
    );
  }
  if (picking) return say("뭐부터 할래? 목록에서 골라줘.", button("취소", () => { picking = false; void render(); }));

  const optional = planned.filter((t) => !t.mustDo).map((t) => t.id).reverse();
  say(
    changed ? `순서를 고쳤어. "${first.title}"부터 시작할까?` : `"${first.title}"부터 하는 게 어때? ${reason}`,
    button("이대로 시작", () => startTask(first.id), "primary"),
    button("다른 거 먼저", () => { picking = true; void render(); }),
    button("짧은 것부터", () => opinion("shortest_first")),
    button("너무 많아", () => {
      dropping = optional;
      if (optional.length) void render();
      else showProblem("남은 일이 모두 \"꼭\" 할 일이라 뺄 게 없어.");
    }),
    button("시간 정하기", () => edit(first.id, true)),
    button("나중에", () => run("snooze")),
  );
}

const plannedIds = () => [...list.querySelectorAll<HTMLElement>("li.planned:not(.later), li[data-editing]")].map((r) => Number(r.dataset.id));

/** 끌거나 위아래 화살표로 순서를 옮기는 손잡이 */
function handle(row: HTMLLIElement, task: Task): HTMLButtonElement {
  const grip = button("⠿", () => {}, "grip");
  grip.title = "끌어서 순서 바꾸기";
  grip.ariaLabel = `${task.title} 순서 바꾸기 (위아래 화살표)`;
  grip.addEventListener("pointerdown", () => {
    dragging = true;
    row.classList.add("dragging");
    // 줄을 옮기면 손잡이의 포인터 캡처가 풀리므로 창 전체에서 듣는다.
    const move = (e: PointerEvent) => {
      const rows = [...list.querySelectorAll<HTMLLIElement>("li.planned:not(.later)")].filter((r) => r !== row);
      const below = rows.find((r) => { const b = r.getBoundingClientRect(); return e.clientY < b.top + b.height / 2; });
      if (below) {
        if (row.nextElementSibling !== below) below.before(row);
      } else if (rows.length && rows.at(-1)!.nextElementSibling !== row) rows.at(-1)!.after(row);
    };
    const drop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", drop);
      window.removeEventListener("pointercancel", drop);
      dragging = false;
      void opinion("set_order", { ids: plannedIds() });
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", drop);
    window.addEventListener("pointercancel", drop);
  });
  grip.addEventListener("keydown", async (e) => {
    const step = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
    const ids = plannedIds();
    const from = ids.indexOf(task.id);
    if (!step || from + step < 0 || from + step >= ids.length) return;
    e.preventDefault();
    [ids[from], ids[from + step]] = [ids[from + step], ids[from]];
    await opinion("set_order", { ids });
    list.querySelector<HTMLElement>(`li[data-id="${task.id}"] .grip`)?.focus();
  });
  return grip;
}

/** 저장하고, 잘못된 칸이 있으면 표시하고 그 칸으로 돌아간다. */
async function submit(command: string, title: HTMLInputElement, time: HTMLInputElement, start: HTMLInputElement, extra = {}): Promise<boolean> {
  for (const field of [title, time, start]) field.classList.remove("bad");
  try {
    // 시각을 반만 적으면 값이 비어 버리므로, 안 적은 것으로 넘기지 않고 알려준다.
    if (start.validity.badInput) throw { field: "start", message: "시작 시간을 끝까지 적어줘. 오전, 오후도 골라야 해." } satisfies Problem;
    await invoke(command, { title: title.value, time: time.value, at: start.value, ...extra });
    showProblem(null);
    return true;
  } catch (e) {
    const problem = e as Problem;
    showProblem(problem);
    const field = problem.field === "title" ? title : problem.field === "time" ? time : problem.field === "start" ? start : null;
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
  const start = Object.assign(document.createElement("input"), { type: "time", value: timeValue(task.startAt), ariaLabel: "시작 시간" });
  const startLabel = Object.assign(document.createElement("label"), { className: "start", textContent: "시작 " });
  startLabel.append(start);
  startLabel.hidden = task.status === "running";
  const clear = button("시간 없애기", () => { start.value = ""; form.requestSubmit(); });
  clear.hidden = task.startAt === null;
  const save = document.createElement("button");
  save.className = "primary";
  save.textContent = "저장";
  const close = () => {
    editing = null;
    showProblem(null);
    void render();
  };
  form.append(title, time, startLabel, clear, save, button("취소", close));
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (await submit("update_task", title, time, start, { id: task.id })) close();
  });
  form.addEventListener("keydown", (e) => e.key === "Escape" && close());
  row.append(form);
  const field = editStart ? start : title;
  editStart = false;
  queueMicrotask(() => field.focus());
  return row;
}

function mustButton(task: Task): HTMLButtonElement {
  const must = button("꼭", () => run("set_must", { id: task.id, must: !task.mustDo }), task.mustDo ? "must on" : "must");
  must.title = "그날 꼭 해야 하는 일";
  must.ariaPressed = String(task.mustDo);
  return must;
}
/** 자주 쓰지 않는 버튼은 ⋯ 안에 넣는다. */
function menu(task: Task, ...buttons: HTMLButtonElement[]): HTMLDetailsElement {
  const box = document.createElement("details");
  box.className = "menu";
  const dots = Object.assign(document.createElement("summary"), { textContent: "⋯", title: "더 보기", ariaLabel: `${task.title} 더 보기` });
  const items = document.createElement("div");
  items.append(...buttons);
  box.append(dots, items);
  box.addEventListener("toggle", () => {
    // 아래에 자리가 없으면 위로 연다.
    if (box.open) box.classList.toggle("up", dots.getBoundingClientRect().bottom + items.offsetHeight + 90 > innerHeight && dots.getBoundingClientRect().top > items.offsetHeight);
  });
  return box;
}
function closeMenus(except: Node | null): void {
  for (const box of document.querySelectorAll<HTMLDetailsElement>("details.menu[open]")) if (!except || !box.contains(except)) box.open = false;
}
window.addEventListener("click", (e) => closeMenus(e.target as Node));
window.addEventListener("keydown", (e) => e.key === "Escape" && closeMenus(null));

const editButton = (task: Task) => button("수정", () => edit(task.id));
const deleteButton = (task: Task) => button("삭제", () => confirm(`"${task.title}" 삭제할까?`) && run("delete_task", { id: task.id }), "danger");

/** tomorrow: 내일 목록에서는 아직 시작하거나 끝낼 수 없다. */
function taskRow(task: Task, tomorrow = false): HTMLLIElement {
  const row = document.createElement("li");
  row.className = task.later ? "planned later" : task.status;
  row.dataset.id = String(task.id);
  const title = Object.assign(document.createElement("span"), { className: "title", textContent: task.title });
  const time = Object.assign(document.createElement("span"), { className: "worked" });
  time.dataset.task = String(task.id);
  const when = Object.assign(document.createElement("span"), { className: "when", textContent: task.startAt === null ? "" : timeText(task.startAt), hidden: task.startAt === null });
  if (tomorrow) {
    row.append(title, when, time, mustButton(task), menu(task, editButton(task), deleteButton(task)));
    return row;
  }
  const complete = button("완료", () => completeTask(task), task.status === "running" ? "finish" : "check");
  const fail = button("못했음", () => runAndAsk("fail_task", { id: task.id }));
  if (task.later) {
    complete.title = "완료";
    complete.ariaLabel = `${task.title} 완료`;
    row.append(complete, title, when, time, mustButton(task), menu(task, button("지금 시작", () => startTask(task.id)), fail, editButton(task), deleteButton(task)));
  } else if (task.status === "planned") {
    complete.title = "완료";
    complete.ariaLabel = `${task.title} 완료`;
    const first = button("이거 먼저", () => opinion("put_first", { id: task.id }), picking ? "first primary" : "first");
    row.append(handle(row, task), complete, title, first, when, time, mustButton(task), menu(task, fail, editButton(task), deleteButton(task)));
  } else if (task.status === "running") {
    const bar = Object.assign(document.createElement("div"), { className: "bar" });
    bar.append(document.createElement("i"));
    row.append(title, menu(task, fail, editButton(task), deleteButton(task)), time, bar, complete, button("중단", () => runAndAsk("stop_task")), mustButton(task));
  } else {
    const mark = Object.assign(document.createElement("span"), { className: "mark", ariaHidden: "true" });
    row.append(mark, title, time);
    if (task.status === "failed") row.append(Object.assign(document.createElement("span"), { className: "badge failed", textContent: "못했음" }));
    row.append(menu(task, button("되돌리기", () => undo(task.id)), deleteButton(task)));
  }
  return row;
}

function paintTimes(tasks: Task[]): void {
  for (const task of tasks) {
    const cell = document.querySelector<HTMLElement>(`[data-task="${task.id}"]`);
    if (!cell) continue;
    const estimate = `${minutesText(task.estimateMinutes)}${task.extendedMinutes ? ` (+${minutesText(task.extendedMinutes)})` : ""}`;
    const worked = task.workedSeconds || task.status === "running" ? clockText(task.workedSeconds) : "";
    cell.replaceChildren(...(worked ? [Object.assign(document.createElement("b"), { textContent: worked }), ` / ${estimate}`] : [estimate]));
    const bar = cell.parentElement!.querySelector<HTMLElement>(".bar");
    if (bar) paintBar(bar, task);
  }
}

let tomorrowDay = "";

function fill(target: HTMLElement, tasks: Task[], row: (task: Task) => HTMLLIElement): void {
  // 고치는 중인 줄은 다른 변화가 있어도 적던 내용을 지키기 위해 그대로 둔다.
  const kept = editing === null ? null : target.querySelector<HTMLLIElement>(`li[data-editing="${editing}"]`);
  const focused = kept?.contains(document.activeElement) ? (document.activeElement as HTMLElement) : null;
  target.replaceChildren(
    ...tasks.map((t) => {
      if (t.id !== editing) return row(t);
      const edit = kept ?? editRow(t);
      edit.dataset.editing = edit.dataset.id = String(t.id);
      edit.dataset.status = t.status;
      return edit;
    }),
  );
  // 줄을 다시 넣으면 커서가 빠지므로 적던 칸으로 돌려놓는다.
  focused?.focus();
}

async function render(): Promise<void> {
  if (dragging) return;
  try {
    const view = await getView();
    const { tasks } = view;
    paintAsk(view);
    // 고치던 일이 그사이 시작되거나 끝났으면 고치기를 닫고 지금 상태를 보여준다.
    const row = editing === null ? null : document.querySelector<HTMLElement>(`li[data-editing="${editing}"]`);
    if (row && [...tasks, ...view.tomorrow].find((t) => t.id === editing)?.status !== row.dataset.status) editing = null;
    paintProposal(view, paintCarry(view));
    fill(list, tasks, taskRow);
    fill($("#tomorrow-tasks"), view.tomorrow, (t) => taskRow(t, true));
    paintTimes([...tasks, ...view.tomorrow]);
    tomorrowDay = view.tomorrowDay;
    $("#tomorrow-name").textContent = `${new Date(`${tomorrowDay}T00:00:00`).toLocaleDateString("ko-KR", { month: "long", day: "numeric", weekday: "long" })}에 할 일`;
    $("#tomorrow-total").textContent = `예상 시간 합계: ${minutesText(view.tomorrow.reduce((sum, t) => sum + t.estimateMinutes, 0))}`;
    $("#today-name").textContent = new Date().toLocaleDateString("ko-KR", { month: "long", day: "numeric", weekday: "long" });
    $("#hint").hidden = tasks.length > 0;
    const open = tasks.filter((t) => t.status === "planned" || t.status === "running");
    const left = open.reduce((sum, t) => sum + Math.max(0, t.estimateMinutes + t.extendedMinutes - Math.floor(t.workedSeconds / 60)), 0);
    const done = tasks.filter((t) => t.status === "done").length;
    $("#total").textContent = `${tasks.length}개 중 ${done}개 완료 · 남은 일 ${open.length}개, ${minutesText(left)} · 예상 합계 ${minutesText(tasks.reduce((sum, t) => sum + t.estimateMinutes, 0))}`;
    $("#total").hidden = $("#day-bar").hidden = !tasks.length;
    $("#day-bar").style.setProperty("--done", `${(done / Math.max(1, tasks.length)) * 100}%`);
  } catch (e) {
    showProblem(e as Problem);
  }
}

async function add(start: boolean): Promise<void> {
  if (start && !(await keepReason())) return;
  if (await submit("add_task", draftTitle, draftTime, draftStart, { must: draftMust.checked, start, day: null })) {
    draft.reset();
    draftTitle.focus();
  }
}
draft.addEventListener("submit", (e) => {
  e.preventDefault();
  void add(false);
});
$("#start-now").addEventListener("click", () => add(true));

$<HTMLFormElement>("#tomorrow-draft").addEventListener("submit", async (e) => {
  e.preventDefault();
  const title = $<HTMLInputElement>("#tomorrow-title");
  const must = $<HTMLInputElement>("#tomorrow-must").checked;
  if (await submit("add_task", title, $<HTMLInputElement>("#tomorrow-time"), $<HTMLInputElement>("#tomorrow-start"), { must, start: false, day: tomorrowDay })) {
    $<HTMLFormElement>("#tomorrow-draft").reset();
    title.focus();
  }
});

type Page = "tasks" | "tomorrow" | "record" | "settings";
function open(page: Page): void {
  for (const name of ["tasks", "tomorrow", "record", "settings"] as const) {
    $(`#page-${name}`).hidden = name !== page;
    $(`#tab-${name}`).ariaCurrent = name === page ? "page" : null;
  }
  if (page === "record") {
    showToday();
    void renderRecord();
  }
  if (page === "settings") void renderSettings();
}
$("#tab-tasks").addEventListener("click", () => open("tasks"));
$("#tab-tomorrow").addEventListener("click", () => {
  open("tomorrow");
  $("#tomorrow-title").focus();
});
$("#tab-record").addEventListener("click", () => open("record"));
$("#tab-settings").addEventListener("click", () => open("settings"));
open("tasks");

void listen<Page>("show", (e) => open(e.payload));
void listen<number>("edit", (e) => edit(e.payload, true));
void listen("changed", () => {
  void render();
  if (!$("#page-record").hidden) void renderRecord();
  if (!$("#page-settings").hidden) void renderPause();
});
void listen<string>("problem", (e) => showProblem(e.payload));
setInterval(async () => {
  if (document.hidden) return;
  const { tasks } = await getView().catch(() => ({ tasks: [] as Task[] }));
  // 알림을 미루는 중에도 시작 시각이 되면 목록은 바로 바꾼다.
  const waiting = tasks.filter((t) => t.later).length;
  if (waiting !== list.querySelectorAll("li.later").length && editing === null) return render();
  paintTimes(tasks);
}, 1000);
void render();
draftTitle.focus();
