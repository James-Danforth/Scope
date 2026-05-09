use tauri::{Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

const OVERLAY_WIDTH: u32 = 72;
/// Fixed vertical size: room for toolbar + orb + padding (must match `tauri.conf.json` window height).
const OVERLAY_HEIGHT: u32 = 336;
const MARGIN_PX: i32 = 16;

fn place_bottom_right(window: &WebviewWindow, width: u32, height: u32) -> tauri::Result<()> {
    let Some(monitor) = window.primary_monitor()? else {
        return Ok(());
    };
    let wa = monitor.work_area();
    let x = wa.position.x + wa.size.width as i32 - width as i32 - MARGIN_PX;
    let bottom = wa.position.y + wa.size.height as i32;
    let y = bottom - height as i32 - MARGIN_PX;
    window.set_position(PhysicalPosition::new(x, y))?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let window = app
                .get_webview_window("main")
                .expect("main window must exist");
            let _ = window.set_size(PhysicalSize::new(OVERLAY_WIDTH, OVERLAY_HEIGHT));
            let _ = place_bottom_right(&window, OVERLAY_WIDTH, OVERLAY_HEIGHT);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
