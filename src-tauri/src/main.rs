#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alarm;
mod duration;
mod order;
mod presence;
mod settings;
mod store;
mod win;

use alarm::Kind;
use presence::Change;
use serde::Serialize;
use settings::Settings;
use chrono::Timelike;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use store::{RecordRow, Running, StartDue, Store, Task};
use tauri::menu::{Menu, MenuItem};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const SNOOZE_SECONDS: i64 = 10 * 60;
const PAUSE_SECONDS: i64 = 60 * 60;
/// 윈도우를 켤 때 자동으로 실행됐다는 표시
const AUTOSTART_ARG: &str = "--autostart";

struct App {
    store: Mutex<Store>,
    /// 알림 창이 떠 있으면 그 작업 구간의 id와 종류. 시작 시각 알림이면 할 일의 id
    alert_session: Mutex<Option<(i64, Kind)>>,
    /// 꺼졌다 켜져서 이어할지 물어야 하는 작업 구간의 id
    restarted_session: Mutex<Option<i64>>,
    /// 이유를 물어보는 중인 일
    ask: Mutex<Option<Ask>>,
}

#[derive(Serialize, serde::Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Why {
    /// 왜 중단했는지. id는 작업 구간
    Stop,
    /// 왜 못했는지. id는 할 일
    Fail,
}

#[derive(Serialize, Clone)]
struct Ask {
    why: Why,
    id: i64,
    title: String,
    /// 전에 적어둔 이유
    reason: String,
}

impl App {
    fn ask(&self) -> MutexGuard<'_, Option<Ask>> {
        self.ask.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn restarted(&self) -> MutexGuard<'_, Option<i64>> {
        self.restarted_session.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn alert(&self) -> MutexGuard<'_, Option<(i64, Kind)>> {
        self.alert_session.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    /// 제안 순서대로: 진행 중, 할 일, 완료
    tasks: Vec<Task>,
    running: Option<Running>,
    alert: Option<Kind>,
    /// 시작 시각 알림이 가리키는 일
    start_due: Option<StartDue>,
    ask: Option<Ask>,
    /// 내일 날짜와 미리 적어둔 할 일
    tomorrow_day: String,
    tomorrow: Vec<Task>,
    /// 맨 앞에 제안한 일의 이유
    reason: Option<&'static str>,
    /// "나중에"를 눌러 다시 묻기를 기다리는 중
    snoozed: bool,
    /// 지난 날에 못 끝낸 일. ask_carry 이면 오늘 아직 묻지 않았다.
    leftovers: Vec<Task>,
    ask_carry: bool,
}

/// field: 다시 입력받을 칸(title/time). 저장 실패면 save.
#[derive(Serialize)]
struct Problem {
    field: &'static str,
    message: String,
}

impl From<rusqlite::Error> for Problem {
    fn from(e: rusqlite::Error) -> Self {
        Problem { field: "save", message: format!("저장하지 못했어: {e}") }
    }
}

type Reply<T> = Result<T, Problem>;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn tomorrow() -> String {
    (chrono::Local::now().date_naive() + chrono::Days::new(1)).to_string()
}

fn check(title: &str, time: &str) -> Reply<(String, i64)> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Problem { field: "title", message: "할 일을 적어줘".into() });
    }
    let minutes = duration::parse_minutes(time).ok_or_else(|| Problem {
        field: "time",
        message: "시간을 알아듣지 못했어. 예: 40, 40분, 1시간 30분, 1.5시간".into(),
    })?;
    Ok((title.to_string(), minutes))
}

/// "17:30"처럼 적은 시작 시각을 그날의 UTC 초로 바꾼다. 비어 있으면 정하지 않은 것이다. before는 전에 정해둔 시각.
fn start_at(day: &str, text: &str, before: Option<i64>) -> Reply<Option<i64>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let problem = |message: &str| Problem { field: "start", message: message.into() };
    let at = chrono::NaiveDateTime::parse_from_str(&format!("{day} {text}"), "%Y-%m-%d %H:%M")
        .ok()
        .and_then(|t| t.and_local_timezone(chrono::Local).earliest())
        .ok_or_else(|| problem("시작 시간을 알아듣지 못했어."))?
        .timestamp();
    if Some(at) != before && at <= now() {
        return Err(problem("시작 시간이 이미 지났어. 오전, 오후를 확인해줘."));
    }
    Ok(Some(at))
}

/// 상태가 바뀐 뒤 작은 창과 알림 창을 맞추고 화면에 알린다.
fn refresh(app: &AppHandle) -> Reply<()> {
    let state = app.state::<App>();
    let (running, start) = {
        let store = state.store();
        (store.running(now())?, store.start_due(&today(), now())?)
    };
    let stale = {
        let mut alert = state.alert();
        let stale = alert.is_some_and(|(id, kind)| match kind {
            Kind::Start => start.as_ref().map(|s| s.id) != Some(id),
            _ => running.as_ref().map(|r| r.session_id) != Some(id),
        });
        if stale {
            *alert = None;
        }
        stale
    };
    if stale {
        hide(app, "alert");
    }
    if running.is_none() {
        hide(app, "mini");
    }
    let _ = app.emit("changed", ());
    Ok(())
}

fn hide(app: &AppHandle, label: &str) {
    if let Some(w) = app.get_webview_window(label) {
        win::hide(&w);
    }
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        win::show_with_focus(&w);
    }
}

/// page: tasks, tomorrow, record, settings
fn open_page(app: &AppHandle, page: &str) {
    let _ = app.emit("show", page);
    show_main(app);
}

fn show_quietly(app: &AppHandle, label: &str) {
    if let Some(w) = app.get_webview_window(label) {
        win::show_without_focus(&w);
    }
}

#[tauri::command]
fn view(state: State<App>) -> Reply<View> {
    let store = state.store();
    let now = now();
    let ordered = store.user_ordered(&today())?;
    let tasks = order::arrange(store.tasks(&today(), now)?, ordered);
    let alert = state.alert().map(|(_, kind)| kind);
    Ok(View {
        reason: tasks.iter().find(|t| t.ready()).map(|t| order::reason(t, ordered)),
        running: store.running(now)?,
        alert,
        start_due: if alert == Some(Kind::Start) { store.start_due(&today(), now)? } else { None },
        ask: state.ask().clone(),
        tomorrow: store.tasks(&tomorrow(), now)?.into_iter().filter(|t| t.status == "planned").collect(),
        tomorrow_day: tomorrow(),
        leftovers: store.leftovers(&today(), now)?,
        ask_carry: store.setting("carry_asked_day")?.as_deref() != Some(today().as_str()),
        snoozed: snooze_until(&store)?.is_some_and(|at| now < at),
        tasks,
    })
}

fn snooze_until(store: &Store) -> Reply<Option<i64>> {
    Ok(store.setting("snooze_until")?.and_then(|v| v.parse().ok()))
}

/// start: 적은 일을 제안 없이 바로 시작한다. at은 시작하기로 한 시각("17:30")이고 없으면 빈 글자다.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn add_task(app: AppHandle, state: State<App>, title: String, time: String, at: String, must: bool, start: bool, day: Option<String>) -> Reply<()> {
    let (title, minutes) = check(&title, &time)?;
    // 내일 할 일을 적는 사이에 자정이 지나면, 화면에 보이던 날짜(이제 오늘)에 넣는다.
    let day = day.filter(|d| *d == tomorrow()).unwrap_or_else(today);
    let at = if start { None } else { start_at(&day, &at, None)? };
    let id = {
        let store = state.store();
        let id = store.add(&title, minutes, must, &day)?;
        store.set_start(id, at)?;
        id
    };
    if start {
        return start_task(app.clone(), app.state(), id);
    }
    refresh(&app)
}

#[tauri::command]
fn set_must(app: AppHandle, state: State<App>, id: i64, must: bool) -> Reply<()> {
    state.store().set_must(id, must)?;
    refresh(&app)
}

#[tauri::command]
fn postpone_task(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    state.store().postpone(id)?;
    refresh(&app)
}

/// 지금 보이는 순서를 바탕으로 고친 순서를 저장한다.
fn reorder(app: &AppHandle, change: impl FnOnce(&[Task]) -> Vec<i64>) -> Reply<()> {
    {
        let state = app.state::<App>();
        let mut store = state.store();
        let day = today();
        let tasks = order::arrange(store.tasks(&day, now())?, store.user_ordered(&day)?);
        store.save_order(&change(&tasks), &day)?;
    }
    refresh(app)
}

fn planned_ids(tasks: &[Task]) -> Vec<i64> {
    tasks.iter().filter(|t| t.ready()).map(|t| t.id).collect()
}

#[tauri::command]
fn put_first(app: AppHandle, id: i64) -> Reply<()> {
    reorder(&app, |tasks| {
        let mut ids = planned_ids(tasks);
        order::to_front(&mut ids, id);
        ids
    })
}

#[tauri::command]
fn shortest_first(app: AppHandle) -> Reply<()> {
    reorder(&app, order::shortest)
}

/// 끌어서 옮긴 순서. 그사이 목록이 바뀌었으면 빠진 일은 뒤에 붙인다.
#[tauri::command]
fn set_order(app: AppHandle, ids: Vec<i64>) -> Reply<()> {
    reorder(&app, |tasks| {
        let planned = planned_ids(tasks);
        let mut result: Vec<i64> = ids.into_iter().filter(|id| planned.contains(id)).collect();
        result.extend(planned.iter().filter(|id| !result.contains(id)).copied().collect::<Vec<_>>());
        result
    })
}

#[tauri::command]
fn carry_tasks(app: AppHandle, state: State<App>, ids: Vec<i64>) -> Reply<()> {
    state.store().carry(&ids, &today())?;
    refresh(&app)
}

#[tauri::command]
fn snooze(app: AppHandle, state: State<App>) -> Reply<()> {
    state.store().set_setting("snooze_until", &(now() + SNOOZE_SECONDS).to_string())?;
    refresh(&app)
}

#[tauri::command]
fn ask_now(app: AppHandle, state: State<App>) -> Reply<()> {
    state.store().set_setting("snooze_until", "")?;
    refresh(&app)
}

#[tauri::command]
fn update_task(app: AppHandle, state: State<App>, id: i64, title: String, time: String, at: String) -> Reply<()> {
    let (title, minutes) = check(&title, &time)?;
    {
        let store = state.store();
        let (day, before) = store.plan(id)?;
        let at = start_at(&day, &at, before)?;
        store.update(id, &title, minutes)?;
        store.set_start(id, at)?;
    }
    refresh(&app)
}

/// 시작 시각 알림에서 "10분 뒤"
#[tauri::command]
fn delay_start(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    // 화면에는 분까지만 보이므로 분 단위로 올림한다.
    let at = (now() + SNOOZE_SECONDS + 59) / 60 * 60;
    state.store().set_start(id, Some(at))?;
    refresh(&app)
}

/// 시작 시각 알림에서 "시간 바꾸기". 할 일 창에서 그 일을 고치게 한다.
#[tauri::command]
fn change_start(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    state.store().set_start_asked(id)?;
    refresh(&app)?;
    open_page(&app, "tasks");
    let _ = app.emit("edit", id);
    Ok(())
}

#[tauri::command]
fn delete_task(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    state.store().delete(id, now())?;
    refresh(&app)
}

#[tauri::command]
fn start_task(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    *state.ask() = None;
    {
        let mut store = state.store();
        store.start(id, now())?;
        store.set_setting("snooze_until", "")?;
    }
    refresh(&app)?;
    show_quietly(&app, "mini");
    Ok(())
}

#[tauri::command]
fn stop_task(app: AppHandle, state: State<App>) -> Reply<()> {
    let stopped = {
        let mut store = state.store();
        let running = store.running(now())?;
        store.stop(now())?;
        running.map(|r| Ask { why: Why::Stop, id: r.session_id, title: r.title, reason: String::new() })
    };
    if stopped.is_none() {
        return refresh(&app);
    }
    // 알림 창은 입력을 받지 않으므로 중단 사유는 할 일 창에서 묻는다.
    *state.ask() = stopped;
    refresh(&app)?;
    let _ = app.emit("show", "tasks");
    show_quietly(&app, "main");
    Ok(())
}

/// 중단했거나 못한 이유를 적는다. 비어 있으면 묻는 칸만 닫는다.
#[tauri::command]
fn answer_reason(app: AppHandle, state: State<App>, why: Why, id: i64, reason: String) -> Reply<()> {
    if !reason.trim().is_empty() {
        let store = state.store();
        match why {
            Why::Stop => store.set_stop_reason(id, &reason)?,
            Why::Fail => store.set_fail_reason(id, &reason)?,
        }
    }
    *state.ask() = None;
    refresh(&app)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    autostart: bool,
    paused_until: Option<i64>,
}

#[tauri::command]
fn get_settings(app: AppHandle, state: State<App>) -> Reply<SettingsView> {
    let autostart = app.autolaunch().is_enabled().unwrap_or(false);
    let store = state.store();
    Ok(SettingsView { settings: Settings::load(&store)?, autostart, paused_until: paused_until(&store)? })
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<App>, settings: Settings, autostart: bool) -> Reply<()> {
    settings.check().map_err(|m| Problem { field: "settings", message: m.into() })?;
    {
        let store = state.store();
        let before = Settings::load(&store)?;
        settings.save(&store)?;
        // 간격이 바뀌면 횟수도 새 간격으로 다시 센다. 그러지 않으면 바로 울리거나 한참 안 울린다.
        if let (true, Some(r)) = (before.alert_minutes != settings.alert_minutes, store.running(now())?) {
            store.set_notified(r.session_id, alarm::passed(r.session_seconds, settings.alert_minutes))?;
        }
    }
    set_autostart(&app, autostart)
        .map_err(|e| Problem { field: "settings", message: format!("자동 실행을 바꾸지 못했어: {e}") })
}

fn set_autostart(app: &AppHandle, on: bool) -> Result<(), tauri_plugin_autostart::Error> {
    let auto = app.autolaunch();
    if on {
        auto.enable()
    } else if auto.is_enabled()? {
        auto.disable()
    } else {
        Ok(())
    }
}

/// 처음 켰을 때 자동 실행을 켠다. 그 뒤에는 사용자가 정한 대로 두고, 켜져 있으면 실행 파일 위치만 맞춘다.
fn prepare_autostart(app: &AppHandle, first_run: bool) {
    let on = first_run || app.autolaunch().is_enabled().unwrap_or(false);
    if on {
        let _ = set_autostart(app, true);
    }
}

fn paused_until(store: &Store) -> Reply<Option<i64>> {
    let until = store.setting("paused_until")?.and_then(|v| v.parse::<i64>().ok());
    Ok(until.filter(|at| now() < *at))
}

/// 알림을 1시간 멈추거나, 멈춰 있으면 다시 켠다.
#[tauri::command]
fn toggle_pause(app: AppHandle, state: State<App>) -> Reply<()> {
    let paused = {
        let store = state.store();
        let paused = paused_until(&store)?.is_none();
        store.set_setting("paused_until", &if paused { (now() + PAUSE_SECONDS).to_string() } else { String::new() })?;
        paused
    };
    if paused {
        dismiss_alert(app.clone(), app.state());
    }
    refresh(&app)
}

#[tauri::command]
fn complete_task(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    finish(&app, &state, id, Store::complete)
}

#[tauri::command]
fn fail_task(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    finish(&app, &state, id, Store::fail)?;
    ask_fail_reason(app.clone(), app.state(), id)
}

#[tauri::command]
fn undo_finish(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    state.store().undo_finish(id)?;
    {
        let mut ask = state.ask();
        if ask.as_ref().is_some_and(|a| a.why == Why::Fail && a.id == id) {
            *ask = None;
        }
    }
    refresh(&app)
}

/// 왜 못했는지 묻는다. 기록 화면에서 나중에 적거나 고칠 때도 쓴다.
#[tauri::command]
fn ask_fail_reason(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    let (title, reason) = state.store().title_and_fail_reason(id)?;
    *state.ask() = Some(Ask { why: Why::Fail, id, title, reason: reason.unwrap_or_default() });
    refresh(&app)
}

fn finish(app: &AppHandle, state: &App, id: i64, how: fn(&mut Store, i64, i64) -> rusqlite::Result<()>) -> Reply<()> {
    let (was_running, was_today, open) = {
        let mut store = state.store();
        let was_running = store.running(now())?.is_some_and(|r| r.task_id == id);
        how(&mut store, id, now())?;
        let tasks = store.tasks(&today(), now())?;
        let open = tasks.iter().any(|t| t.status == "planned" || t.status == "running");
        (was_running, tasks.iter().any(|t| t.id == id), open)
    };
    refresh(app)?;
    // 다 끝났으면 오늘 기록을, 남았으면 다음 일 제안을 보여준다.
    if was_today && !open {
        let _ = app.emit("show", "record");
    } else if was_running {
        let _ = app.emit("show", "tasks");
    }
    if was_running {
        show_quietly(app, "main");
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    day: String,
    today: String,
    rows: Vec<RecordRow>,
}

/// day가 없거나 잘못됐거나 앞날이면 오늘 기록을 보여준다.
#[tauri::command]
fn record(state: State<App>, day: Option<String>) -> Reply<Record> {
    let today = chrono::Local::now().date_naive();
    let day = day.and_then(|d| d.parse::<chrono::NaiveDate>().ok()).filter(|d| *d < today).unwrap_or(today);
    let (from, to) = (midnight(day), midnight(day + chrono::Days::new(1)));
    let name = day.to_string();
    let rows = state.store().record(&name, from, to, now())?;
    Ok(Record { rows, day: name, today: today.to_string() })
}

/// 그날 0시(현지 시각)의 UTC 초
fn midnight(day: chrono::NaiveDate) -> i64 {
    let start = day.and_time(chrono::NaiveTime::MIN);
    start.and_local_timezone(chrono::Local).earliest().map_or_else(|| start.and_utc().timestamp(), |t| t.timestamp())
}

#[tauri::command]
fn dismiss_alert(app: AppHandle, state: State<App>) {
    *state.alert() = None;
    hide(&app, "alert");
}

#[tauri::command]
fn extend_task(app: AppHandle, state: State<App>) -> Reply<()> {
    {
        let store = state.store();
        if let Some(r) = store.running(now())? {
            store.set_extended(r.task_id, alarm::extend(r.estimate_minutes, r.extended_minutes, r.worked_seconds))?;
        }
    }
    dismiss_alert(app.clone(), app.state());
    refresh(&app)
}

/// 비운 동안 일했는지에 대한 답
#[tauri::command]
fn answer_return(app: AppHandle, state: State<App>, worked: bool) -> Reply<()> {
    {
        let store = state.store();
        if let Some(r) = store.running(now())? {
            store.answer_breaks(r.session_id, worked)?;
            // 비운 시간이 한꺼번에 더해지면서 밀린 30분 알림이 바로 뜨지 않게 한다.
            if worked {
                let total = store.running(now())?.map_or(0, |r| r.session_seconds);
                let count = alarm::passed(total, Settings::load(&store)?.alert_minutes).max(store.notified(r.session_id)?);
                store.set_notified(r.session_id, count)?;
            }
        }
    }
    dismiss_alert(app.clone(), app.state());
    refresh(&app)
}

#[tauri::command]
fn resume_task(app: AppHandle, state: State<App>) {
    *state.restarted() = None;
    dismiss_alert(app.clone(), app.state());
}

#[tauri::command]
fn hide_mini(app: AppHandle) {
    hide(&app, "mini");
}

struct Clock {
    last_check: i64,
    last_saved: i64,
    pause_label: String,
}

/// 트레이 메뉴의 "알림 1시간 멈추기"
struct PauseItem(MenuItem<tauri::Wry>);

fn pause_text(until: Option<i64>) -> String {
    match until.and_then(|at| chrono::DateTime::from_timestamp(at, 0)) {
        Some(at) => format!("알림 다시 켜기 ({}까지 멈춤)", at.with_timezone(&chrono::Local).format("%H:%M")),
        None => "알림 1시간 멈추기".into(),
    }
}

/// 1초마다: 자리를 비웠는지, 알릴 때가 됐는지, 날짜가 바뀌었는지, 작은 창이 옮겨졌는지 본다.
///
/// 창을 다루는 호출은 화면 스레드를 기다린다. 화면 스레드도 저장소를 기다릴 수 있으므로
/// 저장소를 잠근 채로 창을 건드리면 서로 멈춘다. 잠금은 항상 블록 안에서 끝낸다.
fn tick(app: &AppHandle, clock: &mut Clock) -> Reply<()> {
    let state = app.state::<App>();
    let (now, idle, fullscreen) = (now(), idle_seconds(), win::fullscreen());
    let local = chrono::Local::now().time();
    let minute = i64::from(local.hour() * 60 + local.minute());
    let pause_label;
    let mut changed = false;
    let mut close_alert = false;
    let mut show = None;
    {
        let store = state.store();
        let settings = Settings::load(&store)?;
        let paused = paused_until(&store)?;
        pause_label = pause_text(paused);
        // 전체 화면, 알림 멈추기, 조용한 시간대에는 알림을 미룬다.
        let muted = fullscreen || paused.is_some() || settings.quiet_at(minute);
        if let Some(r) = store.running(now)? {
            let change = presence::observe(now, clock.last_check, idle, r.away_since, settings.away_minutes * 60);
            changed = change.is_some();
            match change {
                Some(Change::Left { at }) => store.leave(r.session_id, at)?,
                Some(Change::Back { at }) => store.come_back(r.session_id, at)?,
                Some(Change::Slept { from, to }) => {
                    store.leave(r.session_id, from)?;
                    store.come_back(r.session_id, to)?;
                }
                None => {}
            }
        }
        // 꺼져 있던 시간을 알 수 있게 켜져 있던 마지막 시각을 남긴다.
        if now - clock.last_saved >= 30 || now < clock.last_saved {
            store.set_setting("last_seen", &now.to_string())?;
            clock.last_saved = now;
        }

        let start = store.start_due(&today(), now)?.map(|s| (s.id, Kind::Start));
        if let Some(r) = store.running(now)? {
            let due = alarm::due(r.session_seconds, settings.alert_minutes, store.notified(r.session_id)?);
            let facts = alarm::Facts {
                away: r.away_since.is_some(),
                restarted: *state.restarted() == Some(r.session_id),
                unanswered: r.unanswered_seconds > 0,
                estimate_reached: alarm::estimate_reached(r.worked_seconds, r.estimate_minutes + r.extended_minutes),
                interval_due: due.is_some(),
            };
            let mut alert = state.alert();
            let open = alert.map(|(_, kind)| kind);
            let mut want = alarm::choose(&facts, open).map(|kind| (r.session_id, kind));
            if start.is_some() && alarm::start_fits(facts.away, want.map(|(_, kind)| kind)) {
                want = start;
            }
            match want {
                None => {
                    close_alert = open.is_some();
                    *alert = None;
                }
                // 미룬 알림은 기록을 남기지 않으므로 끝나면 한 번 띄운다.
                Some(_) if muted => {}
                Some((id, kind)) => {
                    if let (Some(count), Kind::Interval | Kind::Estimate) = (due, kind) {
                        store.set_notified(id, count)?;
                    }
                    if want != *alert || (kind == Kind::Interval && due.is_some()) {
                        *alert = want;
                        show = Some("alert");
                    }
                }
            }
        } else if muted {
            // 미뤘다가 끝난 뒤에 묻는다.
        } else if store.setting("last_day")?.as_deref() != Some(today().as_str()) {
            // 일하는 도중에는 묻지 않고, 그 일이 끝난 뒤 새 날의 입력 창을 띄운다.
            store.set_setting("last_day", &today())?;
            show = Some("main");
        } else if snooze_until(&store)?.is_some_and(|at| now >= at) {
            // "나중에"를 누른 지 10분이 지나면 다시 묻는다.
            store.set_setting("snooze_until", "")?;
            show = Some("main");
        } else if start.is_some() && *state.alert() != start {
            *state.alert() = start;
            show = Some("alert");
        }
        // 답하지 않은 채 날이 바뀌면 지난 일이 되므로 알림을 거둔다.
        let mut alert = state.alert();
        if start.is_none() && matches!(*alert, Some((_, Kind::Start))) {
            *alert = None;
            close_alert = true;
        }
    }
    clock.last_check = now;
    if clock.pause_label != pause_label {
        let _ = app.state::<PauseItem>().0.set_text(&pause_label);
        clock.pause_label = pause_label;
    }

    if close_alert {
        hide(app, "alert");
    }
    if changed || show.is_some() {
        let _ = app.emit("changed", ());
    }
    if let Some(label) = show {
        if label == "main" {
            let _ = app.emit("show", "tasks");
        }
        show_quietly(app, label);
    }

    let place = app.get_webview_window("mini").and_then(|w| match (w.is_visible(), w.outer_position()) {
        (Ok(true), Ok(p)) => Some(format!("{},{}", p.x, p.y)),
        _ => None,
    });
    if let Some(place) = place {
        let store = state.store();
        if store.setting("mini_position")?.as_deref() != Some(place.as_str()) {
            store.set_setting("mini_position", &place)?;
        }
    }
    Ok(())
}

/// MTM_IDLE_FILE 은 시험할 때만 쓴다. 파일에 적힌 초만큼 입력이 없었던 것으로 본다.
fn idle_seconds() -> i64 {
    std::env::var_os("MTM_IDLE_FILE")
        .and_then(|path| std::fs::read_to_string(path).ok()?.trim().parse().ok())
        .unwrap_or_else(win::idle_seconds)
}

fn run_clock(app: AppHandle) {
    std::thread::spawn(move || {
        let mut failing = false;
        let mut clock = Clock { last_check: now(), last_saved: 0, pause_label: String::new() };
        loop {
            std::thread::sleep(Duration::from_secs(1));
            match tick(&app, &mut clock) {
                Ok(()) => failing = false,
                Err(problem) => {
                    let _ = app.emit("problem", &problem.message);
                    if !failing {
                        show_quietly(&app, "main");
                    }
                    failing = true;
                }
            }
        }
    });
}

/// 일하던 중에 앱이 꺼졌으면, 꺼져 있던 시간을 자리 비움으로 남기고 이어할지 물을 구간을 돌려준다.
fn recover(store: &Store) -> Reply<Option<i64>> {
    let now = now();
    let last_seen = store.setting("last_seen")?.and_then(|v| v.parse::<i64>().ok());
    match (store.running(now)?, last_seen) {
        (Some(r), Some(seen)) if now - seen >= presence::GAP_SECONDS => {
            // 이미 자리를 비운 채 꺼졌으면 그 자리 비움이 이어진 것으로 본다.
            if r.away_since.is_none() {
                store.leave(r.session_id, seen)?;
                store.come_back(r.session_id, now)?;
            }
            Ok(Some(r.session_id))
        }
        _ => Ok(None),
    }
}

/// 저장된 위치가 지금 연결된 화면 안이면 그 자리에, 아니면 오른쪽 아래에 둔다.
fn place_mini(window: &WebviewWindow, saved: Option<String>) -> tauri::Result<()> {
    let saved = saved.and_then(|v| {
        let (x, y) = v.split_once(',')?;
        Some(PhysicalPosition::new(x.parse::<i32>().ok()?, y.parse::<i32>().ok()?))
    });
    if let Some(p) = saved {
        let on_screen = window.available_monitors()?.iter().any(|m| {
            let (o, s) = (m.position(), m.size());
            p.x >= o.x && p.y >= o.y && p.x < o.x + s.width as i32 - 40 && p.y < o.y + s.height as i32 - 40
        });
        if on_screen {
            return window.set_position(p);
        }
    }
    corner(window, true)
}

fn corner(window: &WebviewWindow, bottom: bool) -> tauri::Result<()> {
    if let Some(m) = window.primary_monitor()? {
        let (area, size) = (m.work_area(), window.outer_size()?);
        let gap = (16.0 * m.scale_factor()) as i32;
        let x = area.position.x + area.size.width as i32 - size.width as i32 - gap;
        let y = if bottom {
            area.position.y + area.size.height as i32 - size.height as i32 - gap
        } else {
            area.position.y + gap
        };
        window.set_position(PhysicalPosition::new(x, y))?;
    }
    Ok(())
}

/// 강제 종료 직후에는 화면 엔진이 아직 정리 중이라 "사용 중" 오류가 날 수 있어 잠시 다시 시도한다.
fn main_window(app: &tauri::App, show: bool) -> tauri::Result<WebviewWindow> {
    let mut tries = 0;
    loop {
        let result = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
            .title("할 일 시간 알리미")
            .inner_size(560.0, 640.0)
            .min_inner_size(440.0, 360.0)
            .visible(show)
            .build();
        if result.is_ok() || tries == 20 {
            return result;
        }
        tries += 1;
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn small_window(app: &tauri::App, label: &str, title: &str, w: f64, h: f64) -> tauri::Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(format!("{label}.html").into()))
        .title(title)
        .inner_size(w, h)
        .decorations(false)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "오늘 할 일", true, None::<&str>)?;
    let record = MenuItem::with_id(app, "record", "오늘 기록", true, None::<&str>)?;
    let mini = MenuItem::with_id(app, "mini", "시간 창 보이기/숨기기", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", pause_text(None), true, None::<&str>)?;
    app.manage(PauseItem(pause.clone()));
    let settings = MenuItem::with_id(app, "settings", "설정", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
    TrayIconBuilder::with_id("tray")
        .icon(app.default_window_icon().expect("icon").clone())
        .tooltip("할 일 시간 알리미")
        .menu(&Menu::with_items(app, &[&open, &record, &mini, &pause, &settings, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => open_page(app, "tasks"),
            "record" => open_page(app, "record"),
            "settings" => open_page(app, "settings"),
            "pause" => {
                if let Err(problem) = toggle_pause(app.clone(), app.state()) {
                    let _ = app.emit("problem", &problem.message);
                    show_main(app);
                }
            }
            "mini" => toggle_mini(app),
            "quit" => {
                let _ = app.state::<App>().store().set_setting("last_seen", &now().to_string());
                app.exit(0)
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_main(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn toggle_mini(app: &AppHandle) {
    let visible = app.get_webview_window("mini").is_some_and(|w| w.is_visible().unwrap_or(false));
    let working = matches!(app.state::<App>().store().running(now()), Ok(Some(_)));
    if visible {
        hide(app, "mini");
    } else if working {
        show_quietly(app, "mini");
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // MTM_DATA_DIR 은 시험할 때만 쓴다.
    let testing = std::env::var_os("MTM_DATA_DIR").is_some();
    let dir = match std::env::var_os("MTM_DATA_DIR") {
        Some(dir) => dir.into(),
        None => app.path().app_data_dir()?,
    };
    std::fs::create_dir_all(&dir)?;
    let store = Store::open(&dir.join("data.db"))?;
    let restarted = recover(&store).map_err(|p| p.message)?;
    let working = store.running(now())?.is_some();
    let mini_position = store.setting("mini_position")?;
    // 자동으로 켜졌을 때는 그날 처음이 아니면 트레이에만 둔다.
    let new_day = store.setting("last_day")?.as_deref() != Some(today().as_str());
    let show = new_day || !std::env::args().any(|a| a == AUTOSTART_ARG);
    store.set_setting("last_day", &today())?;
    let first_run = !testing && store.setting("autostart_prepared")?.is_none();
    if first_run {
        store.set_setting("autostart_prepared", "1")?;
    }
    app.manage(App { store: Mutex::new(store), alert_session: Mutex::new(None), restarted_session: Mutex::new(restarted), ask: Mutex::new(None) });

    main_window(app, show)?;
    if !testing {
        prepare_autostart(app.handle(), first_run);
    }
    let mini = small_window(app, "mini", "경과 시간", 250.0, 76.0)?;
    place_mini(&mini, mini_position)?;
    let alert = small_window(app, "alert", "알림", 360.0, 150.0)?;
    corner(&alert, false)?;
    if working {
        win::show_without_focus(&mini);
    }
    build_tray(app)?;
    run_clock(app.handle().clone());
    Ok(())
}

fn main() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_main(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![AUTOSTART_ARG])))
        .invoke_handler(tauri::generate_handler![
            view, add_task, update_task, delete_task, start_task, stop_task, complete_task, dismiss_alert, hide_mini,
            set_must, postpone_task, put_first, shortest_first, set_order, snooze, ask_now, carry_tasks, extend_task,
            answer_return, resume_task, fail_task, undo_finish, delay_start, change_start, record,
            answer_reason, ask_fail_reason, get_settings, save_settings, toggle_pause
        ])
        .setup(|app| {
            if let Err(e) = setup(app) {
                win::error_box(&format!("앱을 시작하지 못했어.\n{e}"));
                std::process::exit(1);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // 창을 닫아도 앱은 트레이에 남는다.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                hide(window.app_handle(), window.label());
            }
        })
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
