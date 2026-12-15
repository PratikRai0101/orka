#[cfg(target_os = "windows")]
use super::WIDTH;
use super::{panel_builder, LABEL};
#[cfg(target_os = "linux")]
use gtk::prelude::{GtkWindowExt, WidgetExt};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    webview::Color,
    AppHandle, Manager, WebviewWindow,
};

const OVERVIEW: &str = "orka-tray-sync-overview";

fn tray_id() -> String {
    format!("orka-system-tray-{}", crate::profiles::current())
}

pub(crate) fn install(app: &AppHandle) -> tauri::Result<()> {
    let overview = MenuItem::with_id(app, OVERVIEW, "Sync overview", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&overview])?;
    // Create the WebView during setup to avoid WebView2 reentrancy from a tray event.
    let location = format!("index.html?menu-bar=1&system-tray={}", std::env::consts::OS);
    let panel = panel_builder(app, "Thencee sync overview", &location)
        .background_color(Color(18, 18, 18, 255));
    #[cfg(target_os = "linux")]
    let panel = {
        let panel = panel.focused(true);
        if crate::profiles::current() == "default" {
            panel
        } else {
            // WebKitGTK creates a separate ephemeral context for each incognito view.
            // Give Tauri a distinct context key so it registers the app protocol again.
            let root = crate::db::root().map_err(std::io::Error::other)?;
            panel.data_directory(root.join("tray-webview"))
        }
    };
    let panel = panel.build()?;
    let tray = TrayIconBuilder::with_id(tray_id())
        .icon(tauri::include_image!("icons/32x32.png"))
        .tooltip("Thencee · Sync and activity")
        .menu(&menu)
        .on_menu_event(|app, event| {
            if event.id() == OVERVIEW {
                if let Err(error) = open_overview(app) {
                    eprintln!("Unable to open Orka sync overview: {error}");
                }
            }
        });

    #[cfg(target_os = "linux")]
    panel.on_window_event({
        let panel = panel.clone();
        move |event| {
            if matches!(event, tauri::WindowEvent::Focused(false)) {
                let _ = panel.hide();
            }
        }
    });

    #[cfg(target_os = "windows")]
    let tray = {
        use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};

        let dismissed = super::hide_on_blur(&panel);
        tray.show_menu_on_left_click(false)
            .on_tray_icon_event(move |tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    rect,
                    ..
                } = event
                {
                    if dismissed.lock().is_ok_and(|last| {
                        last.is_some_and(|last| {
                            last.elapsed() < std::time::Duration::from_millis(200)
                        })
                    }) {
                        return;
                    }
                    if let Err(error) = toggle(tray.app_handle(), rect) {
                        eprintln!("Unable to toggle Orka sync overview: {error}");
                    }
                }
            })
    };

    if let Err(error) = tray.build(app) {
        let _ = panel.destroy();
        return Err(error);
    }
    Ok(())
}

fn open_overview(app: &AppHandle) -> tauri::Result<()> {
    let Some(panel) = app.get_webview_window(LABEL) else {
        return Ok(());
    };
    #[cfg(target_os = "windows")]
    if !panel.is_visible()? {
        if let Some(rect) = tray_rect(app)? {
            place(&panel, rect, logical_height(&panel)?)?;
        } else {
            panel.center()?;
        }
    }
    // Linux indicators deliver menu selection without tray position. The compositor places the panel.
    show(&panel)
}

fn show(panel: &WebviewWindow) -> tauri::Result<()> {
    #[cfg(target_os = "windows")]
    {
        panel.show()?;
        panel.set_focus()?;
    }
    #[cfg(target_os = "linux")]
    present(panel)?;
    if let Ok(scope) = crate::db::CacheScope::current() {
        scope.record_usage("desktop_menubar_opened");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn present(window: &WebviewWindow) -> tauri::Result<()> {
    let target = window.clone();
    window.run_on_main_thread(move || match target.gtk_window() {
        Ok(window) => {
            // Match Tao's show_all before requesting activation.
            window.show_all();
            window.present();
        }
        Err(error) => eprintln!("Unable to present the Orka window: {error}"),
    })
}

#[cfg(target_os = "windows")]
fn toggle(app: &AppHandle, rect: tauri::Rect) -> tauri::Result<()> {
    let Some(panel) = app.get_webview_window(LABEL) else {
        return Ok(());
    };
    if panel.is_visible()? {
        return panel.hide();
    }
    place(&panel, rect, logical_height(&panel)?)?;
    show(&panel)
}

#[cfg(target_os = "windows")]
fn logical_height(panel: &WebviewWindow) -> tauri::Result<f64> {
    Ok(panel
        .inner_size()?
        .to_logical::<f64>(panel.scale_factor()?)
        .height)
}

#[cfg(target_os = "windows")]
fn tray_rect(app: &AppHandle) -> tauri::Result<Option<tauri::Rect>> {
    app.tray_by_id(&tray_id())
        .map(|tray| tray.rect())
        .transpose()
        .map(Option::flatten)
}

#[cfg(target_os = "windows")]
pub(super) fn resize(panel: &WebviewWindow, height: f64) -> tauri::Result<()> {
    if panel.is_visible()? {
        if let Some(rect) = tray_rect(panel.app_handle())? {
            return place(panel, rect, height);
        }
    }
    panel.set_size(tauri::LogicalSize::new(WIDTH, height))
}

#[cfg(target_os = "windows")]
fn place(panel: &WebviewWindow, anchor: tauri::Rect, height: f64) -> tauri::Result<()> {
    let position = anchor.position.to_physical::<f64>(1.0);
    let app = panel.app_handle();
    let monitor = app
        .monitor_from_point(position.x, position.y)?
        .or(app.primary_monitor()?);
    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor();
        let size = tauri::LogicalSize::new(WIDTH, height);
        let work = monitor.work_area();
        let position = super::tray_position::position(anchor, work, size.to_physical(scale), scale);
        if panel.scale_factor()? != scale {
            // Move away from the monitor edge before Windows picks a DPI for the old frame.
            panel.set_position(work.position)?;
        }
        panel.set_size(size)?;
        panel.set_position(position)?;
    }
    Ok(())
}
