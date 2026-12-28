#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alarm;
mod duration;
mod order;
mod store;
mod win;

use serde::Serialize;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use store::{Running, Store, Task};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const DEFAULT_ALERT_MINUTES: i64 = 30;
const SNOOZE_SECONDS: i64 = 10 * 60;

#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
enum AlertKind {
    /// 30분마다
    Interval,
    /// 예상 시간이 됨
    Estimate,
}

struct App {
    store: Mutex<Store>,
    /// 알림 창이 떠 있으면 그 작업 구간의 id와 종류
    alert_session: Mutex<Option<(i64, AlertKind)>>,
    alert_minutes: i64,
}

impl App {
    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn alert(&self) -> MutexGuard<'_, Option<(i64, AlertKind)>> {
        self.alert_session.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    /// 제안 순서대로: 진행 중, 할 일, 완료
    tasks: Vec<Task>,
    running: Option<Running>,
    alert: Option<AlertKind>,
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

/// 상태가 바뀐 뒤 작은 창과 알림 창을 맞추고 화면에 알린다.
fn refresh(app: &AppHandle) -> Reply<()> {
    let state = app.state::<App>();
    let running = state.store().running(now())?;
    let stale = {
        let mut alert = state.alert();
        let stale = alert.is_some_and(|(id, _)| running.as_ref().map(|r| r.session_id) != Some(id));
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
        let _ = w.hide();
    }
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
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
    Ok(View {
        reason: tasks.iter().find(|t| t.status == "planned").map(|t| order::reason(t, ordered)),
        running: store.running(now)?,
        alert: state.alert().map(|(_, kind)| kind),
        leftovers: store.leftovers(&today(), now)?,
        ask_carry: store.setting("carry_asked_day")?.as_deref() != Some(today().as_str()),
        snoozed: snooze_until(&store)?.is_some_and(|at| now < at),
        tasks,
    })
}

fn snooze_until(store: &Store) -> Reply<Option<i64>> {
    Ok(store.setting("snooze_until")?.and_then(|v| v.parse().ok()))
}

/// start: 적은 일을 제안 없이 바로 시작한다.
#[tauri::command]
fn add_task(app: AppHandle, state: State<App>, title: String, time: String, must: bool, start: bool) -> Reply<()> {
    let (title, minutes) = check(&title, &time)?;
    let id = state.store().add(&title, minutes, must, &today())?;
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
    tasks.iter().filter(|t| t.status == "planned").map(|t| t.id).collect()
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
fn update_task(app: AppHandle, state: State<App>, id: i64, title: String, time: String) -> Reply<()> {
    let (title, minutes) = check(&title, &time)?;
    state.store().update(id, &title, minutes)?;
    refresh(&app)
}

#[tauri::command]
fn delete_task(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    state.store().delete(id, now())?;
    refresh(&app)
}

#[tauri::command]
fn start_task(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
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
    state.store().stop(now())?;
    refresh(&app)
}

#[tauri::command]
fn complete_task(app: AppHandle, state: State<App>, id: i64) -> Reply<()> {
    let next = {
        let mut store = state.store();
        let was_running = store.running(now())?.is_some_and(|r| r.task_id == id);
        store.complete(id, now())?;
        was_running
    };
    refresh(&app)?;
    // 하던 일이 끝났으면 다음 일을 제안하는 창을 띄운다.
    if next {
        show_quietly(&app, "main");
    }
    Ok(())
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

#[tauri::command]
fn hide_mini(app: AppHandle) {
    hide(&app, "mini");
}

/// 1초마다: 알릴 때가 됐는지, 날짜가 바뀌었는지, 작은 창이 옮겨졌는지 본다.
///
/// 창을 다루는 호출은 화면 스레드를 기다린다. 화면 스레드도 저장소를 기다릴 수 있으므로
/// 저장소를 잠근 채로 창을 건드리면 서로 멈춘다. 잠금은 항상 블록 안에서 끝낸다.
fn tick(app: &AppHandle) -> Reply<()> {
    let state = app.state::<App>();
    let mut outdated = false;
    let show = {
        let store = state.store();
        match store.running(now())? {
            Some(r) => {
                let due = alarm::due(r.session_seconds, state.alert_minutes, store.notified(r.session_id)?);
                if let Some(count) = due {
                    store.set_notified(r.session_id, count)?;
                }
                // 겹치면 예상 시간 알림만 띄운다.
                let kind = if alarm::estimate_reached(r.worked_seconds, r.estimate_minutes + r.extended_minutes) {
                    Some(AlertKind::Estimate)
                } else {
                    due.map(|_| AlertKind::Interval)
                };
                let mut alert = state.alert();
                let open = alert.map(|(_, kind)| kind);
                if kind.is_some() && (kind != open || due.is_some()) {
                    *alert = kind.map(|k| (r.session_id, k));
                    Some("alert")
                } else {
                    // 예상 시간을 늘려서 더는 물을 필요가 없으면 닫는다.
                    outdated = kind.is_none() && open == Some(AlertKind::Estimate);
                    if outdated {
                        *alert = None;
                    }
                    None
                }
            }
            // 일하는 도중에는 묻지 않고, 그 일이 끝난 뒤 새 날의 입력 창을 띄운다.
            None if store.setting("last_day")?.as_deref() != Some(today().as_str()) => {
                store.set_setting("last_day", &today())?;
                Some("main")
            }
            // "나중에"를 누른 지 10분이 지나면 다시 묻는다.
            None if snooze_until(&store)?.is_some_and(|at| now() >= at) => {
                store.set_setting("snooze_until", "")?;
                Some("main")
            }
            None => None,
        }
    };
    if outdated {
        hide(app, "alert");
    }
    if let Some(label) = show {
        let _ = app.emit("changed", ());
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

fn run_clock(app: AppHandle) {
    std::thread::spawn(move || {
        let mut failing = false;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            match tick(&app) {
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
fn main_window(app: &tauri::App) -> tauri::Result<WebviewWindow> {
    let mut tries = 0;
    loop {
        let result = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
            .title("할 일 시간 알리미")
            .inner_size(560.0, 640.0)
            .min_inner_size(440.0, 360.0)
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
    let mini = MenuItem::with_id(app, "mini", "시간 창 보이기/숨기기", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
    TrayIconBuilder::with_id("tray")
        .icon(app.default_window_icon().expect("icon").clone())
        .tooltip("할 일 시간 알리미")
        .menu(&Menu::with_items(app, &[&open, &mini, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => show_main(app),
            "mini" => toggle_mini(app),
            "quit" => app.exit(0),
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
    // MTM_DATA_DIR, MTM_ALERT_MINUTES 는 시험할 때만 쓴다.
    let dir = match std::env::var_os("MTM_DATA_DIR") {
        Some(dir) => dir.into(),
        None => app.path().app_data_dir()?,
    };
    std::fs::create_dir_all(&dir)?;
    let store = Store::open(&dir.join("data.db"))?;
    let alert_minutes = std::env::var("MTM_ALERT_MINUTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|m| *m > 0)
        .unwrap_or(DEFAULT_ALERT_MINUTES);
    let working = store.running(now())?.is_some();
    let mini_position = store.setting("mini_position")?;
    store.set_setting("last_day", &today())?;
    app.manage(App { store: Mutex::new(store), alert_session: Mutex::new(None), alert_minutes });

    main_window(app)?;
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
        .invoke_handler(tauri::generate_handler![
            view, add_task, update_task, delete_task, start_task, stop_task, complete_task, dismiss_alert, hide_mini,
            set_must, postpone_task, put_first, shortest_first, set_order, snooze, ask_now, carry_tasks, extend_task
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
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
