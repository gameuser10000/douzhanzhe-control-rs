//! 原生 Windows Service Control Manager (SCM) 服务握手模块。
//!
//! 当 `dz-daemon.exe --service` 由 Windows 服务管理器拉起时，
//! 通过 `StartServiceCtrlDispatcherW` 注册控制回调并上报 `SERVICE_RUNNING`。

use std::sync::OnceLock;
use windows::core::{w, PWSTR};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};

static STATUS_HANDLE: OnceLock<isize> = OnceLock::new();
static RUNNER: OnceLock<fn()> = OnceLock::new();

fn set_status(state: u32, controls_accepted: u32) {
    set_status_with_hint(state, controls_accepted, 0);
}

fn set_status_with_hint(state: u32, controls_accepted: u32, wait_hint_ms: u32) {
    if let Some(&raw) = STATUS_HANDLE.get() {
        let handle = SERVICE_STATUS_HANDLE(raw as *mut _);
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE(state),
            dwControlsAccepted: controls_accepted,
            dwWin32ExitCode: 0,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: wait_hint_ms,
        };
        unsafe {
            let _ = SetServiceStatus(handle, &status);
        }
    }
}

unsafe extern "system" fn service_ctrl_handler(control: u32) {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            set_status_with_hint(SERVICE_STOP_PENDING.0, 0, 5000);
            crate::release_fans_before_exit("服务停止");
            set_status(SERVICE_STOPPED.0, 0);
            std::process::exit(0);
        }
        SERVICE_CONTROL_INTERROGATE => {
            set_status(
                SERVICE_RUNNING.0,
                SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
            );
        }
        _ => {}
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    if let Ok(handle) =
        RegisterServiceCtrlHandlerW(w!("DouzhanzheControlDaemon"), Some(service_ctrl_handler))
    {
        let _ = STATUS_HANDLE.set(handle.0 as isize);
        set_status(SERVICE_START_PENDING.0, 0);
        set_status(
            SERVICE_RUNNING.0,
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
        );
    }

    if let Some(run_fn) = RUNNER.get() {
        run_fn();
    }
    set_status(SERVICE_STOPPED.0, 0);
}

pub fn run_as_windows_service(run_fn: fn()) -> anyhow::Result<()> {
    let _ = RUNNER.set(run_fn);
    let mut name: Vec<u16> = "DouzhanzheControlDaemon\0".encode_utf16().collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR::null(),
            lpServiceProc: None,
        },
    ];
    unsafe {
        StartServiceCtrlDispatcherW(table.as_ptr())
            .map_err(|e| anyhow::anyhow!("StartServiceCtrlDispatcherW 失败: {e}"))?;
    }
    Ok(())
}
