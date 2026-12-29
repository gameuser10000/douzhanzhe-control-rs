//! `dz-ui` — Tauri v2 按需渲染托盘宿主。
//!
//! 设计要点：
//! - 关闭窗口时 **真正销毁 WebView2 进程**，后台内存瞬间归零（仅留 <8MB 的 `dz-daemon`）。
//! - 点击托盘图标时即时重建主窗口并通知守护进程恢复遥测采样。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod pipe_client;

mod updater;

#[cfg(windows)]
mod single_instance;

use dz_protocol::IpcRequest;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

#[tauri::command]
async fn daemon_rpc(request: IpcRequest) -> Result<serde_json::Value, String> {
    pipe_client::send_request(request).await
}

/// 整机硬件清单（只读，UI 进程内直接查询，不经过守护进程）
#[tauri::command]
async fn hardware_inventory() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(dz_hal::inventory::collect)
        .await
        .map_err(|e| format!("读取硬件清单失败: {e}"))
}

/// 当前运行版本，前端「关于」卡片直接显示，不再写死
#[tauri::command]
fn app_version() -> String {
    updater::CURRENT_VERSION.to_string()
}

/// 查询 GitHub Releases 是否有新版
#[tauri::command]
async fn update_check(app: AppHandle) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || updater::check(&app))
        .await
        .map_err(|e| format!("更新检查任务失败: {e}"))?
}

/// 下载并校验更新包，进度通过 `dz-update` 事件回传
#[tauri::command]
async fn update_download(app: AppHandle) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || updater::download(&app))
        .await
        .map_err(|e| format!("更新下载任务失败: {e}"))?
}

/// 提权执行安装包内的 install.bat 并退出，让守护进程可被覆盖
#[tauri::command]
fn update_apply(app: AppHandle, package_dir: String) -> Result<(), String> {
    updater::apply(&app, &package_dir)
}

fn open_or_focus_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        return;
    }

    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("斗战者控制台")
        .inner_size(1200.0, 780.0)
        .min_inner_size(960.0, 640.0)
        .decorations(false)
        .center();

    if let Ok(win_icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png")) {
        builder = builder.icon(win_icon).unwrap_or_else(|_| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("斗战者控制台")
                .inner_size(1200.0, 780.0)
                .min_inner_size(960.0, 640.0)
                .decorations(false)
                .center()
        });
    }

    if let Ok(win) = builder.build() {
        let _ = tauri::async_runtime::spawn(async {
            let _ = pipe_client::send_request(IpcRequest::SetUiVisible { visible: true }).await;
        });

        win.on_window_event(|event| {
            if let WindowEvent::Destroyed = event {
                // WebView2 已彻底释放，通知守护进程进入零唤醒休眠态
                let _ = tauri::async_runtime::spawn(async {
                    let _ =
                        pipe_client::send_request(IpcRequest::SetUiVisible { visible: false }).await;
                });
            }
        });
    }
}

fn main() {
    // 重复启动时不再新建托盘图标，已在运行的实例负责把窗口唤到前台。
    #[cfg(windows)]
    if !single_instance::claim_or_signal_existing() {
        return;
    }

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            daemon_rpc,
            hardware_inventory,
            app_version,
            update_check,
            update_download,
            update_apply
        ])
        .setup(|app| {
            let open_item = MenuItem::with_id(app, "open", "打开斗战者控制台", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出托盘", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open_item, &quit_item])?;

            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))?;

            TrayIconBuilder::new()
                .icon(tray_icon)
                .menu(&menu)
                .tooltip("斗战者控制台 v3 (Rust + Tauri v2)")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => open_or_focus_main_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        ..
                    } = event
                    {
                        open_or_focus_main_window(tray.app_handle());
                    }
                })
                .build(app)?;

            #[cfg(windows)]
            {
                let handle = app.handle().clone();
                single_instance::listen_for_show(move || {
                    let focus_handle = handle.clone();
                    let _ = handle.run_on_main_thread(move || {
                        open_or_focus_main_window(&focus_handle);
                    });
                });
            }

            // 启动时默认打开主窗口（若传 --minimized 则仅驻留托盘，不创建 WebView2）
            if !std::env::args().any(|a| a == "--minimized") {
                open_or_focus_main_window(app.handle());
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("启动 Tauri v2 宿主失败")
        .run(|_app_handle, event| {
            // 关闭最后一个窗口时不退出托盘进程，确保 WebView2 被销毁而托盘常驻
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}
