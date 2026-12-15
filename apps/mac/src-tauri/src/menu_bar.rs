use crate::{db, sync};
use serde_json::{json, Value};
use tauri::Manager;

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod system_tray;
#[cfg(any(target_os = "windows", test))]
mod tray_position;
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) use system_tray::install;

pub const LABEL: &str = "menu-bar";
const WIDTH: f64 = 360.0;

pub fn allows_command(command: &str) -> bool {
    [
        "menu_bar_snapshot",
        "menu_bar_action",
        "menu_bar_resize",
        "sync_now",
    ]
    .contains(&command)
}

pub(crate) fn resize_height(label: &str, height: f64) -> db::Result<f64> {
    if label != LABEL {
        return Err("Only the menu bar can resize its panel".into());
    }
    if !height.is_finite() {
        return Err("Invalid menu bar height".into());
    }
    Ok(height.clamp(120.0, 480.0).ceil())
}

#[cfg(target_os = "macos")]
pub(crate) fn resized_frame(
    mut frame: objc2_foundation::NSRect,
    height: f64,
    work: Option<objc2_foundation::NSRect>,
) -> objc2_foundation::NSRect {
    let top = frame.origin.y + frame.size.height;
    frame.size.width = WIDTH;
    frame.size.height = height;
    if let Some(work) = work {
        frame.size.height = height.min((work.size.height - 16.0).max(1.0));
        frame.origin.x = frame.origin.x.clamp(
            work.origin.x + 8.0,
            (work.origin.x + work.size.width - WIDTH - 8.0).max(work.origin.x + 8.0),
        );
        frame.origin.y = (top - frame.size.height).clamp(
            work.origin.y + 8.0,
            (work.origin.y + work.size.height - frame.size.height - 8.0).max(work.origin.y + 8.0),
        );
    } else {
        frame.origin.y = top - height;
    }
    frame
}

#[tauri::command]
pub fn menu_bar_resize(window: tauri::WebviewWindow, height: f64) -> db::Result<()> {
    let height = resize_height(window.label(), height)?;
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWindow;
        let target = window.clone();
        window
            .run_on_main_thread(move || {
                let Ok(pointer) = target.ns_window() else {
                    return;
                };
                let native = unsafe { &*(pointer as *const NSWindow) };
                let work = native.screen().map(|screen| screen.visibleFrame());
                native.setFrame_display(resized_frame(native.frame(), height, work), true);
            })
            .map_err(|error| error.to_string())
    }
    #[cfg(target_os = "windows")]
    {
        system_tray::resize(&window, height).map_err(|error| error.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    window
        .set_size(tauri::LogicalSize::new(WIDTH, height))
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn menu_bar_snapshot() -> db::Result<Value> {
    let db = db::open()?;
    let running = db::daemon_running()?;
    snapshot(&db, running)
}

pub(crate) fn snapshot(db: &rusqlite::Connection, running: bool) -> db::Result<Value> {
    let onboarding = crate::onboarding::snapshot(db)?["active"] == true;
    let summary = sync::Summary::read(db, running)?;
    Ok(json!({
        "user":db::get(db,"user")?, "onboarding":onboarding,
        "running":running,
        "sync":summary.status, "progress":summary.progress,
        "projectCount":summary.project_count, "pending":summary.pending, "issues":summary.issues
    }))
}

pub fn open_main(app: &tauri::AppHandle) -> tauri::Result<()> {
    // On Wayland the active tray panel must stay mapped until the main window takes focus.
    #[cfg(not(target_os = "linux"))]
    if let Some(panel) = app.get_webview_window(LABEL) {
        panel.hide()?;
    }
    #[cfg(target_os = "macos")]
    app.show()?;
    if let Some(window) = app.get_webview_window("main") {
        #[cfg(target_os = "linux")]
        system_tray::present(&window)?;
        #[cfg(not(target_os = "linux"))]
        {
            window.unminimize()?;
            window.show()?;
            window.set_focus()?;
        }
        if let Ok(scope) = db::CacheScope::current() {
            scope.record_usage("desktop_workspace_opened");
        }
    }
    Ok(())
}

#[tauri::command]
pub fn menu_bar_action(app: tauri::AppHandle, action: String) -> db::Result<()> {
    match action.as_str() {
        "sync" => {
            let scope = db::CacheScope::current().ok();
            crate::commands::sync_now()?;
            if let Some(scope) = scope {
                scope.record_usage("sync_manual_requested");
            }
            Ok(())
        }
        "open" => open_main(&app).map_err(|error| error.to_string()),
        "close" => app
            .get_webview_window(LABEL)
            .map(|window| window.hide())
            .transpose()
            .map(|_| ())
            .map_err(|error| error.to_string()),
        "quit" => {
            if let Some(panel) = app.get_webview_window(LABEL) {
                panel.hide().map_err(|error| error.to_string())?;
            }
            app.exit(0);
            Ok(())
        }
        _ => Err("Unknown menu bar action".into()),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn panel_builder<'a>(
    app: &'a tauri::AppHandle,
    title: &str,
    location: &str,
) -> tauri::WebviewWindowBuilder<'a, tauri::Wry, tauri::AppHandle> {
    tauri::WebviewWindowBuilder::new(app, LABEL, tauri::WebviewUrl::App(location.into()))
        .title(title)
        .inner_size(WIDTH, 260.0)
        .visible(false)
        .focused(false)
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .incognito(crate::profiles::current() != "default")
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn hide_on_blur(
    panel: &tauri::WebviewWindow,
) -> std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>> {
    let dismissed = std::sync::Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
    let last_dismissed = dismissed.clone();
    let target = panel.clone();
    panel.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Focused(false)) {
            if let Ok(mut last) = last_dismissed.lock() {
                *last = Some(std::time::Instant::now());
            }
            let _ = target.hide();
        }
    });
    dismissed
}

#[cfg(target_os = "macos")]
pub fn install(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::{
        tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
        window::{Effect, EffectState, EffectsBuilder},
    };

    let panel = panel_builder(app, "Thencee menu bar", "index.html?menu-bar=1")
        .visible_on_all_workspaces(true)
        .transparent(true)
        .effects(
            EffectsBuilder::new()
                .effect(Effect::HudWindow)
                .state(EffectState::Active)
                .radius(18.0)
                .build(),
        )
        .build()?;
    let dismissed = hide_on_blur(&panel);
    TrayIconBuilder::with_id("orka-menu-bar")
        .icon(tauri::include_image!("icons/menu-bar.png"))
        .icon_as_template(true)
        .tooltip("Thencee · Sync and activity")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                if dismissed.lock().is_ok_and(|last| {
                    last.is_some_and(|last| last.elapsed() < std::time::Duration::from_millis(200))
                }) {
                    return;
                }
                if let Err(error) = toggle(tray.app_handle(), rect) {
                    eprintln!("Unable to open Orka menu bar: {error}");
                }
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn open_overview(app: &tauri::AppHandle) -> tauri::Result<()> {
    if let Some(rect) = app
        .tray_by_id("orka-menu-bar")
        .map(|tray| tray.rect())
        .transpose()?
        .flatten()
    {
        return toggle(app, rect);
    }
    if let Some(panel) = app.get_webview_window(LABEL) {
        panel.center()?;
        panel.show()?;
        panel.set_focus()?;
        if let Ok(scope) = db::CacheScope::current() {
            scope.record_usage("desktop_menubar_opened");
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn toggle(app: &tauri::AppHandle, rect: tauri::Rect) -> tauri::Result<()> {
    let Some(panel) = app.get_webview_window(LABEL) else {
        return Ok(());
    };
    if panel.is_visible()? {
        return panel.hide();
    }
    let position = rect.position.to_physical::<f64>(1.0);
    let monitor = app
        .monitor_from_point(position.x, position.y)?
        .or(app.primary_monitor()?);
    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor();
        let size = rect.size.to_physical::<f64>(scale);
        let work = monitor.work_area();
        let panel_size = panel.outer_size()?.to_logical::<f64>(panel.scale_factor()?);
        let width = panel_size.width * scale;
        let height = panel_size.height * scale;
        let inset = 8.0 * scale;
        let x = (position.x + size.width / 2.0 - width / 2.0).clamp(
            work.position.x as f64 + inset,
            (work.position.x as f64 + work.size.width as f64 - width - inset)
                .max(work.position.x as f64 + inset),
        );
        let y = (position.y + size.height + inset).clamp(
            work.position.y as f64 + inset,
            (work.position.y as f64 + work.size.height as f64 - height - inset)
                .max(work.position.y as f64 + inset),
        );
        panel.set_position(tauri::PhysicalPosition::new(x, y))?;
    }
    panel.show()?;
    panel.set_focus()?;
    if let Ok(scope) = db::CacheScope::current() {
        scope.record_usage("desktop_menubar_opened");
    }
    Ok(())
}
