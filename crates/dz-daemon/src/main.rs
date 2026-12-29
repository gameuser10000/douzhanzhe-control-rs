//! `dz-daemon` — 独立轻量硬件控制守护进程（支持 Windows Service & 控制台开发模式）。
//!
//! 核心优势：
//! - 常驻内存 < 8 MB，彻底脱离 Chromium/WebView2。
//! - 通过带 Windows ACL 权限控制的 Named Pipe 提供强类型 JSON-Line RPC。
//! - 窗口不可见时自动休眠遥测采样，仅在风扇曲线激活时按需唤醒。

mod auto_co;
mod co_search;
mod fan_curve;
mod service;
mod storage;
mod stress;

use crate::auto_co::{AutoCoEngine, EnvChange};
use crate::fan_curve::FanCurveEngine;
use crate::storage::{mode_key, ConfigStore, PersistedState, ALL_MODES};
use dz_hal::HalController;
use dz_protocol::{
    ControlPanelState, IpcEnvelope, IpcRequest, IpcResponse, TelemetryFrame, ThermalMode,
    PIPE_NAME,
};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ServerOptions;
use tokio::sync::{Mutex, RwLock};
use tracing_subscriber::EnvFilter;

struct DaemonContext {
    hal: Arc<HalController>,
    store: ConfigStore,
    state: Mutex<PersistedState>,
    fan_curve: Mutex<FanCurveEngine>,
    auto_co: AutoCoEngine,
    latest_telemetry: RwLock<TelemetryFrame>,
    ui_visible: AtomicBool,
    last_telemetry_req_ms: AtomicU64,
    /// 最近一次成功应用到硬件的 ITSM 模式（用于延迟补发与后台保持选中正确档位）
    active_mode: AtomicU8,
    /// 最近一次成功下发 FMax 的值（0 表示尚未下发过）
    last_fmax_mhz: AtomicU64,
    /// 最近一次手动/脚本下发或保存 CPU 功耗参数的时间戳（ms），后台保持在此期间避让
    last_cpu_op_ms: AtomicU64,
}

/// 供服务控制线程在退出时访问硬件
static EXIT_HAL: OnceLock<Arc<HalController>> = OnceLock::new();

/// 进程退出前把风扇交还 BIOS。限时等待，避免 WMI 卡死时拖住服务停止或系统关机。
pub(crate) fn release_fans_before_exit(reason: &str) {
    let Some(hal) = EXIT_HAL.get().cloned() else { return };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = hal
            .release_fans_for_shutdown()
            .or_else(|_| hal.release_fans_for_shutdown());
        let _ = tx.send(result);
    });
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(())) => tracing::info!("[Fan] {reason}：风扇已交还 BIOS"),
        Ok(Err(e)) => tracing::error!("[Fan] {reason}：交还 BIOS 失败: {e}"),
        Err(_) => tracing::error!("[Fan] {reason}：交还 BIOS 超时"),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let is_service = std::env::args().any(|a| a == "--service");
    if is_service {
        service::run_as_windows_service(|| {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("build tokio runtime");
            if let Err(e) = rt.block_on(run_daemon(true)) {
                tracing::error!("dz-daemon 服务异常退出: {e}");
                release_fans_before_exit("服务异常退出");
                std::process::exit(1);
            }
        })
    } else {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let result = rt.block_on(run_daemon(false));
        release_fans_before_exit("守护进程退出");
        result
    }
}

async fn run_daemon(is_service: bool) -> anyhow::Result<()> {
    tracing::info!(
        "dz-daemon v{} 启动中 (mode={})",
        env!("CARGO_PKG_VERSION"),
        if is_service { "windows-service" } else { "console" }
    );

    let hal = Arc::new(HalController::init());
    let _ = EXIT_HAL.set(Arc::clone(&hal));
    let store = ConfigStore::open();
    let persisted = store.load();
    let initial_curve = persisted.fan_curve.clone();
    let initial_frame = hal.sample_telemetry();
    let initial_mode = ThermalMode::from_u8(initial_frame.thermal_mode);
    let mut fan_engine = FanCurveEngine::new(initial_curve);
    fan_engine.release_on_start(hal.as_ref());

    let ctx = Arc::new(DaemonContext {
        hal,
        store,
        state: Mutex::new(persisted),
        fan_curve: Mutex::new(fan_engine),
        auto_co: AutoCoEngine::new(),
        latest_telemetry: RwLock::new(initial_frame),
        ui_visible: AtomicBool::new(false),
        last_telemetry_req_ms: AtomicU64::new(0),
        active_mode: AtomicU8::new(initial_mode.as_u8()),
        last_fmax_mhz: AtomicU64::new(0),
        last_cpu_op_ms: AtomicU64::new(0),
    });

    // 启动初始化时若存档已开启定频，记录目标值供状态回显
    {
        let cp = ctx.state.lock().await.control_panel_for(initial_mode);
        if cp.fmax_enabled {
            ctx.last_fmax_mhz.store(cp.fmax_mhz as u64, Ordering::Relaxed);
        }
    }

    // 后台任务 0：开机/服务启动后延迟 2s 自动恢复已保存并开启的 CPU/CO/GPU 控制参数
    {
        let ctx = Arc::clone(&ctx);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Some(env) = ctx.auto_co.interrupted_env() {
                let worker = Arc::clone(&ctx);
                let mode = env.mode;
                let restored = tokio::task::spawn_blocking(move || {
                    worker.auto_co.recover_interrupted_env(&worker.hal, &env)
                })
                .await
                .unwrap_or(false);
                if restored {
                    ctx.active_mode.store(mode.as_u8(), Ordering::Relaxed);
                    tracing::info!("[AutoCo] 上次寻优异常中断，已恢复测试前的性能模式");
                }
            }
            let mode = ThermalMode::from_u8(ctx.active_mode.load(Ordering::Relaxed));
            let cp = ctx.state.lock().await.control_panel_for(mode);
            let crash_recovered = ctx.auto_co.status().crash_recovered_note.is_some();
            apply_saved_control_state(&ctx.hal, &cp, crash_recovered);
        });
    }

    // 后台任务 1：按需遥测采样（UI 可见或近 5 秒内有拉取请求时按 750ms 实时采样，否则休眠）
    {
        let ctx = Arc::clone(&ctx);
        tokio::spawn(async move {
            loop {
                let recently_polled = now_ms()
                    .saturating_sub(ctx.last_telemetry_req_ms.load(Ordering::Relaxed))
                    < 5000;
                if ctx.ui_visible.load(Ordering::Relaxed) || recently_polled {
                    let frame = ctx.hal.sample_telemetry();
                    *ctx.latest_telemetry.write().await = frame;
                    tokio::time::sleep(Duration::from_millis(750)).await;
                } else {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        });
    }

    // 后台任务 2：风扇安全检查（最长 2s 一次）+ 曲线评估（按用户设定间隔，默认 5s）
    {
        let ctx = Arc::clone(&ctx);
        tokio::spawn(async move {
            loop {
                let worker = Arc::clone(&ctx);
                let poll = tokio::task::spawn_blocking(move || {
                    let mut engine = worker.fan_curve.blocking_lock();
                    engine.tick(worker.hal.as_ref());
                    engine.poll_interval()
                })
                .await
                .unwrap_or(Duration::from_secs(2));
                tokio::time::sleep(poll).await;
            }
        });
    }

    // 后台任务 3：已开启 CPU 参数保持（定频 / 功耗墙 / 温度墙）
    // 固件切换散热模式或第三方工具改功耗时，硬件限制会被重置；仅拉回控制面板中已开启的项，未开启项绝不触碰。
    {
        let ctx = Arc::clone(&ctx);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let since_op = now_ms().saturating_sub(ctx.last_cpu_op_ms.load(Ordering::Relaxed));
                if since_op < 3500 || ctx.auto_co.is_running() {
                    continue;
                }
                let mode = ThermalMode::from_u8(ctx.active_mode.load(Ordering::Relaxed));
                let cp = ctx.state.lock().await.control_panel_for(mode);
                if cp.limit_cores_enabled {
                    sync_core_limit(&ctx, core_limit_pct(&ctx.hal, &cp)).await;
                }
                enforce_enabled_cpu_limits(&ctx, &cp).await;
            }
        });
    }

    // 主循环：Named Pipe 服务器（带 SDDL ACL：允许 SYSTEM、管理员及本机交互式登录用户读写）
    tracing::info!("Named Pipe 监听就绪: {}", PIPE_NAME);
    let mut first = true;
    loop {
        let server = create_secure_pipe_server(PIPE_NAME, first)?;
        first = false;

        server.connect().await?;
        let ctx_conn = Arc::clone(&ctx);
        tokio::spawn(async move {
            if let Err(e) = handle_client(server, ctx_conn).await {
                tracing::debug!("客户端连接关闭: {}", e);
            }
        });
    }
}

/// 创建带 Windows SDDL 安全描述符的 Named Pipe，解决高权守护进程与普通权限 UI 进程跨权限通信被拒绝的问题。
fn create_secure_pipe_server(
    pipe_name: &str,
    first_instance: bool,
) -> anyhow::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use windows::core::w;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    let mut sd = PSECURITY_DESCRIPTOR::default();
    // D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU) -> SYSTEM/管理员完全控制，本机交互式用户可读写
    let sddl = w!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)");
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl,
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
    }

    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };

    let result = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first_instance)
            .create_with_security_attributes_raw(pipe_name, &mut sa as *mut _ as *mut _)
    };

    unsafe {
        let _ = LocalFree(HLOCAL(sd.0));
    }

    Ok(result?)
}

async fn handle_client(
    pipe: tokio::net::windows::named_pipe::NamedPipeServer,
    ctx: Arc<DaemonContext>,
) -> anyhow::Result<()> {
    let (read_half, mut write_half) = tokio::io::split(pipe);
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    while reader.read_line(&mut line).await? > 0 {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            let response = match serde_json::from_str::<IpcEnvelope>(trimmed) {
                Ok(env) => dispatch(env, &ctx).await,
                Err(e) => IpcResponse::err(0, format!("非法 IPC 请求 JSON: {e}")),
            };
            let mut out = serde_json::to_string(&response)?;
            out.push('\n');
            write_half.write_all(out.as_bytes()).await?;
            write_half.flush().await?;
        }
        line.clear();
    }
    Ok(())
}

async fn dispatch(env: IpcEnvelope, ctx: &Arc<DaemonContext>) -> IpcResponse {
    let id = env.id;
    match env.request {
        request if ctx.auto_co.is_running() && conflicts_with_auto_co(&request) => {
            skipped_by_auto_co(id)
        }
        IpcRequest::Ping => IpcResponse::success(id, serde_json::json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") })),
        IpcRequest::Shutdown => {
            tracing::info!("收到 Shutdown IPC 指令，守护进程即将退出以触发自动热重启");
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_millis(120)).await;
                release_fans_before_exit("热重启");
                // 非零退出码会触发 Windows SCM 的 failure actions= restart/500 自动拉起新版
                std::process::exit(1);
            });
            IpcResponse::success(id, true)
        }
        IpcRequest::GetCapabilities => IpcResponse::success(id, ctx.hal.capabilities()),
        IpcRequest::GetTelemetry => {
            ctx.last_telemetry_req_ms.store(now_ms(), Ordering::Relaxed);
            let frame = ctx.latest_telemetry.read().await.clone();
            IpcResponse::success(id, frame)
        }
        IpcRequest::SetUiVisible { visible } => {
            ctx.ui_visible.store(visible, Ordering::Relaxed);
            if visible {
                let fresh = ctx.hal.sample_telemetry();
                *ctx.latest_telemetry.write().await = fresh;
            }
            IpcResponse::success(id, true)
        }
        IpcRequest::SetThermalMode { mode } => match ctx.hal.set_thermal_mode(mode) {
            Ok(()) => {
                apply_mode_control_state(ctx, mode, Duration::from_millis(1500));
                IpcResponse::success(id, true)
            }
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::SetPowerPlan { plan } => match ctx.hal.set_power_plan(plan) {
            Ok(()) => {
                schedule_cpu_limits_reassert(ctx, Duration::from_millis(1200));
                IpcResponse::success(id, true)
            }
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::ListPowerSchemes => {
            IpcResponse::success(id, ctx.hal.list_power_schemes())
        }
        IpcRequest::SetPowerSchemeByGuid { guid } => {
            match ctx.hal.set_power_scheme_by_guid(&guid) {
                Ok(()) => {
                    schedule_cpu_limits_reassert(ctx, Duration::from_millis(1200));
                    IpcResponse::success(id, true)
                }
                Err(e) => IpcResponse::err(id, e),
            }
        }
        IpcRequest::ApplyCpuPower(cfg) => {
            ctx.last_cpu_op_ms.store(now_ms(), Ordering::Relaxed);
            match ctx.hal.apply_cpu_power(&cfg) {
                Ok(()) => {
                    if let Some(mhz) = cfg.fmax_mhz {
                        ctx.last_fmax_mhz.store(mhz.clamp(2000, 5600) as u64, Ordering::Relaxed);
                    }
                    IpcResponse::success(id, true)
                }
                Err(e) => IpcResponse::err(id, e),
            }
        }
        IpcRequest::GetFmaxStatus => {
            let last = match ctx.last_fmax_mhz.load(Ordering::Relaxed) {
                0 => None,
                v => Some(v as u32),
            };
            IpcResponse::success(id, ctx.hal.get_fmax_status(last))
        }
        IpcRequest::ApplyPerCoreCo { entries } => match ctx.hal.apply_per_core_co(&entries) {
            Ok(results) => IpcResponse::success(id, results),
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::ResetPerCoreCo => {
            let zeros = (0..2)
                .flat_map(|ccd| (0..8).map(move |core| dz_protocol::PerCoreCoEntry { ccd, core, mv: 0 }))
                .collect::<Vec<_>>();
            match ctx.hal.apply_per_core_co(&zeros) {
                Ok(results) => IpcResponse::success(id, results),
                Err(e) => IpcResponse::err(id, e),
            }
        }
        IpcRequest::ProbePerCoreCo => {
            let probe = ctx.hal.probe_per_core_co();
            IpcResponse::success(id, probe)
        }
        IpcRequest::StartAutoCo(cfg) => match ctx.auto_co.start(
            Arc::clone(&ctx.hal),
            cfg,
            ThermalMode::from_u8(ctx.active_mode.load(Ordering::Relaxed)),
            auto_co_env_hook(ctx),
        ) {
            Ok(()) => IpcResponse::success(id, true),
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::StopAutoCo => {
            ctx.auto_co.stop();
            IpcResponse::success(id, true)
        }
        IpcRequest::GetAutoCoStatus => IpcResponse::success(id, ctx.auto_co.status()),
        IpcRequest::GetControlState => {
            let mode = ThermalMode::from_u8(ctx.active_mode.load(Ordering::Relaxed));
            let cp = ctx.state.lock().await.control_panel_for(mode);
            IpcResponse::success(id, cp)
        }
        IpcRequest::GetControlStateForMode { mode } => {
            let cp = ctx.state.lock().await.control_panel_for(mode);
            IpcResponse::success(id, cp)
        }
        IpcRequest::GetAllControlStates => {
            let st = ctx.state.lock().await;
            let mut map = serde_json::Map::new();
            for mode in ALL_MODES {
                map.insert(
                    mode_key(mode).to_string(),
                    serde_json::to_value(st.control_panel_for(mode)).unwrap_or_default(),
                );
            }
            IpcResponse::success(id, map)
        }
        IpcRequest::SaveControlState(cp) => {
            let mode = ThermalMode::from_u8(ctx.active_mode.load(Ordering::Relaxed));
            save_mode_control_state(ctx, id, mode, cp).await
        }
        IpcRequest::SaveControlStateForMode { mode, state } => {
            save_mode_control_state(ctx, id, mode, state).await
        }
        IpcRequest::ApplyGpuOc(cfg) => match ctx.hal.apply_gpu_oc(&cfg) {
            Ok(()) => IpcResponse::success(id, true),
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::SetFanManual { fan_type, enable, speed_rpm100 } => {
            let target = match (enable, speed_rpm100) {
                (true, None) => return IpcResponse::err(id, "手动定速缺少目标转速".to_string()),
                (true, some) => some,
                (false, _) => None,
            };
            match ctx.fan_curve.lock().await.set_manual(ctx.hal.as_ref(), fan_type, target) {
                Ok(()) => IpcResponse::success(id, true),
                Err(e) => IpcResponse::err(id, e),
            }
        }
        IpcRequest::GetFanCurve => {
            let status = ctx.fan_curve.lock().await.status(ctx.hal.as_ref());
            IpcResponse::success(id, status)
        }
        IpcRequest::UpdateFanCurve(cfg) => {
            let (applied, saved_cfg) = {
                let mut engine = ctx.fan_curve.lock().await;
                let applied = engine.update_config(ctx.hal.as_ref(), cfg);
                (applied, engine.config().clone())
            };
            let mut st = ctx.state.lock().await;
            st.fan_curve = saved_cfg;
            let _ = ctx.store.save(&st);
            match applied {
                Ok(()) => IpcResponse::success(id, true),
                Err(e) => IpcResponse::err(id, e),
            }
        }
        IpcRequest::SetGpuMuxMode { mode } => match ctx.hal.set_gpu_mux_mode(mode) {
            Ok(()) => IpcResponse::success(id, true),
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::SetKbBacklight { level } => match ctx.hal.set_kb_backlight(level) {
            Ok(()) => IpcResponse::success(id, true),
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::SetFnLock { enabled } => match ctx.hal.set_fn_lock(enabled) {
            Ok(()) => IpcResponse::success(id, true),
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::SetTouchpadLock { locked } => match ctx.hal.set_touchpad_lock(locked) {
            Ok(()) => IpcResponse::success(id, true),
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::GetDisplayColorStatus => {
            let active = ctx
                .state
                .lock()
                .await
                .appearance
                .get("iccProfile")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            IpcResponse::success(id, dz_hal::display_color::get_status(active))
        }
        IpcRequest::AutoCalibrateDisplay => match dz_hal::display_color::auto_calibrate() {
            Ok((panel_id, file_name)) => {
                let mut st = ctx.state.lock().await;
                if !st.appearance.is_object() {
                    st.appearance = serde_json::json!({});
                }
                st.appearance["iccProfile"] = serde_json::Value::String(file_name.clone());
                let _ = ctx.store.save(&st);
                IpcResponse::success(
                    id,
                    serde_json::json!({ "panelId": panel_id, "fileName": file_name }),
                )
            }
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::ApplyColorProfile { file_name } => {
            match dz_hal::display_color::apply_profile(&file_name) {
                Ok(()) => {
                    let mut st = ctx.state.lock().await;
                    if !st.appearance.is_object() {
                        st.appearance = serde_json::json!({});
                    }
                    st.appearance["iccProfile"] = serde_json::Value::String(file_name);
                    let _ = ctx.store.save(&st);
                    IpcResponse::success(id, true)
                }
                Err(e) => IpcResponse::err(id, e),
            }
        }
        IpcRequest::ResetColorProfile => match dz_hal::display_color::reset_to_srgb() {
            Ok(()) => {
                let mut st = ctx.state.lock().await;
                if let Some(obj) = st.appearance.as_object_mut() {
                    obj.remove("iccProfile");
                }
                let _ = ctx.store.save(&st);
                IpcResponse::success(id, true)
            }
            Err(e) => IpcResponse::err(id, e),
        },
        IpcRequest::ListGameRules => {
            let rules = ctx.state.lock().await.game_rules.clone();
            IpcResponse::success(id, rules)
        }
        IpcRequest::SaveGameRules { rules } => {
            let mut st = ctx.state.lock().await;
            st.game_rules = rules;
            match ctx.store.save(&st) {
                Ok(()) => IpcResponse::success(id, true),
                Err(e) => IpcResponse::err(id, e),
            }
        }
        IpcRequest::ExportBackup { categories } => {
            let st = ctx.state.lock().await;
            let sig = &ctx.hal.capabilities().hardware_signature;
            let bundle = ctx.store.export_backup(&st, sig, &categories);
            IpcResponse::success(id, bundle)
        }
        IpcRequest::ImportBackup(bundle) => {
            let mut st = ctx.state.lock().await;
            let sig = &ctx.hal.capabilities().hardware_signature;
            match ctx.store.import_backup(&mut st, sig, bundle) {
                Ok(()) => {
                    let fc = st.fan_curve.clone();
                    drop(st);
                    match ctx.fan_curve.lock().await.update_config(ctx.hal.as_ref(), fc) {
                        Ok(()) => IpcResponse::success(id, true),
                        Err(e) => IpcResponse::err(id, e),
                    }
                }
                Err(e) => IpcResponse::err(id, e),
            }
        }
    }
}

async fn save_mode_control_state(
    ctx: &Arc<DaemonContext>,
    id: u64,
    mode: ThermalMode,
    cp: ControlPanelState,
) -> IpcResponse {
    ctx.last_cpu_op_ms.store(now_ms(), Ordering::Relaxed);
    let mut st = ctx.state.lock().await;
    st.set_control_panel_for(mode, cp);
    match ctx.store.save(&st) {
        Ok(()) => IpcResponse::success(id, true),
        Err(e) => IpcResponse::err(id, e),
    }
}

/// 寻优期间会破坏测试环境的操作（含写入当前 active_mode 存档的请求：
/// 寻优期间 active_mode 被强制设为斗战，写 SaveControlState 会污染斗战存档）
fn conflicts_with_auto_co(request: &IpcRequest) -> bool {
    matches!(
        request,
        IpcRequest::SetThermalMode { .. }
            | IpcRequest::SetPowerPlan { .. }
            | IpcRequest::SetPowerSchemeByGuid { .. }
            | IpcRequest::ApplyCpuPower(_)
            | IpcRequest::ApplyPerCoreCo { .. }
            | IpcRequest::ResetPerCoreCo
            | IpcRequest::SaveControlState(_)
    )
}

/// 寻优期间的冲突请求一律静默跳过（返回 ok=true 且不写硬件/存档）：
/// 前端切档联动、滑块防抖与多窗口同步都会在寻优切模式时自动触发这些请求，
/// 报错只会弹出一串误导用户的「配置失败」toast，并不能阻止调用方继续重试。
fn skipped_by_auto_co(id: u64) -> IpcResponse {
    IpcResponse::success(
        id,
        serde_json::json!({ "applied": false, "skipped": "auto_co" }),
    )
}

/// 寻优线程切换 / 恢复性能模式后，同步守护进程记录的当前模式和 CPU 限制
fn auto_co_env_hook(ctx: &Arc<DaemonContext>) -> Box<dyn Fn(EnvChange) + Send> {
    let ctx = Arc::clone(ctx);
    let runtime = tokio::runtime::Handle::current();
    Box::new(move |change| match change {
        EnvChange::Testing(mode) => ctx.active_mode.store(mode.as_u8(), Ordering::Relaxed),
        EnvChange::Restored(mode) => {
            let _guard = runtime.enter();
            if !ctx.auto_co.is_running() {
                apply_mode_control_state(&ctx, mode, Duration::from_millis(1500));
            }
        }
    })
}

/// 切换模式时按新档位独立存档下发 CPU 限制，并延迟补发一次以覆盖固件重算
fn apply_mode_control_state(ctx: &Arc<DaemonContext>, mode: ThermalMode, delay: Duration) {
    if ctx.auto_co.is_running() {
        return;
    }
    ctx.active_mode.store(mode.as_u8(), Ordering::Relaxed);
    ctx.last_cpu_op_ms.store(now_ms(), Ordering::Relaxed);
    let ctx = Arc::clone(ctx);
    tokio::spawn(async move {
        if ctx.auto_co.is_running() || ctx.active_mode.load(Ordering::Relaxed) != mode.as_u8() {
            return;
        }
        let cp = ctx.state.lock().await.control_panel_for(mode);
        if cp.fmax_enabled {
            ctx.last_fmax_mhz.store(cp.fmax_mhz as u64, Ordering::Relaxed);
        }
        apply_cpu_limits_only(&ctx.auto_co, &ctx.hal, &cp, &ctx.last_fmax_mhz);
        tokio::time::sleep(delay).await;
        // 延迟期间用户可能已开始寻优，必须复查，不能把旧存档写进测试环境
        if ctx.auto_co.is_running() || ctx.active_mode.load(Ordering::Relaxed) != mode.as_u8() {
            return;
        }
        let cp = ctx.state.lock().await.control_panel_for(mode);
        ctx.last_cpu_op_ms.store(now_ms(), Ordering::Relaxed);
        apply_cpu_limits_only(&ctx.auto_co, &ctx.hal, &cp, &ctx.last_fmax_mhz);
        settle_cpu_limits(&ctx, mode).await;
    });
}

/// 模式或电源计划切换后：把核心数限制同步到当前电源方案，并校正被固件打折的功耗墙
async fn settle_cpu_limits(ctx: &Arc<DaemonContext>, mode: ThermalMode) {
    if ctx.auto_co.is_running() {
        return;
    }
    let cp = ctx.state.lock().await.control_panel_for(mode);
    sync_core_limit(ctx, core_limit_pct(&ctx.hal, &cp)).await;
    tokio::time::sleep(PM_REFRESH).await;
    if !ctx.auto_co.is_running() && ctx.active_mode.load(Ordering::Relaxed) == mode.as_u8() {
        enforce_enabled_cpu_limits(ctx, &cp).await;
    }
}

/// 控制面板的核心数限制换算为百分比（与前端取整方式一致）；未开启时为 100
fn core_limit_pct(hal: &HalController, cp: &dz_protocol::ControlPanelState) -> u32 {
    if !cp.limit_cores_enabled {
        return 100;
    }
    let total = hal
        .capabilities()
        .per_core_topology
        .as_ref()
        .map(|t| (t.ccd_count as u32) * (t.cores_per_ccd as u32))
        .unwrap_or(16)
        .max(1);
    ((cp.active_cores_limit * 100 + total / 2) / total).clamp(5, 100)
}

async fn sync_core_limit(ctx: &Arc<DaemonContext>, pct: u32) {
    if ctx.auto_co.is_running() {
        return;
    }
    let hal = Arc::clone(&ctx.hal);
    match tokio::task::spawn_blocking(move || hal.sync_max_active_cores_pct(pct)).await {
        Ok(Ok(true)) => {
            ctx.last_cpu_op_ms.store(now_ms(), Ordering::Relaxed);
            tracing::info!("[CpuKeep] 已将核心数限制 {pct}% 同步到当前电源方案");
        }
        Ok(Err(e)) => tracing::warn!("[CpuKeep] 同步核心数限制失败: {e}"),
        _ => {}
    }
}

/// 切换电源计划后固件会重算 SMU 功耗墙，延迟补发当前模式的 CPU 限制
fn schedule_cpu_limits_reassert(ctx: &Arc<DaemonContext>, delay: Duration) {
    let mode = ThermalMode::from_u8(ctx.active_mode.load(Ordering::Relaxed));
    let expected = mode.as_u8();
    let ctx = Arc::clone(ctx);
    ctx.last_cpu_op_ms.store(now_ms(), Ordering::Relaxed);
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let mode = ThermalMode::from_u8(ctx.active_mode.load(Ordering::Relaxed));
        if mode.as_u8() != expected || ctx.auto_co.is_running() {
            // 期间已切换模式，由新模式的补发任务负责
            return;
        }
        let cp = ctx.state.lock().await.control_panel_for(mode);
        ctx.last_cpu_op_ms.store(now_ms(), Ordering::Relaxed);
        apply_cpu_limits_only(&ctx.auto_co, &ctx.hal, &cp, &ctx.last_fmax_mhz);
        settle_cpu_limits(&ctx, mode).await;
    });
}

/// 只下发控制面板里已开启的功耗墙 / 温度墙 / 定频（FMax），不触碰核心数、睿频开关、CO 或 GPU
fn apply_cpu_limits_only(
    auto_co: &AutoCoEngine,
    hal: &Arc<HalController>,
    cp: &dz_protocol::ControlPanelState,
    last_fmax: &AtomicU64,
) {
    if auto_co.is_running() {
        return;
    }
    let cfg = dz_protocol::CpuPowerConfig {
        stapm_mw: cp.stapm_enabled.then_some(cp.stapm_w * 1000),
        fast_mw: cp.fast_enabled.then_some(cp.fast_w * 1000),
        slow_mw: cp.slow_enabled.then_some(cp.slow_w * 1000),
        temp_limit_c: cp.temp_enabled.then_some(cp.temp_limit),
        co_all_mv: None,
        turbo_disabled: None,
        max_cores_pct: None,
        fmax_mhz: cp.fmax_enabled.then_some(cp.fmax_mhz),
    };
    if cfg.stapm_mw.is_none()
        && cfg.fast_mw.is_none()
        && cfg.slow_mw.is_none()
        && cfg.temp_limit_c.is_none()
        && cfg.fmax_mhz.is_none()
    {
        return;
    }
    match hal.apply_cpu_power(&cfg) {
        Ok(()) => {
            if let Some(mhz) = cfg.fmax_mhz {
                last_fmax.store(mhz.clamp(2000, 5600) as u64, Ordering::Relaxed);
            }
        }
        Err(e) => tracing::warn!("[CpuKeep] 下发 CPU 限制失败: {e}"),
    }
}

/// 写入 SMU 后等待 PM 表刷新的时间
const PM_REFRESH: Duration = Duration::from_millis(1100);

/// 节能类电源方案会让固件把所有功耗墙按同一比例打折（实测 0.8）。
/// 传入 (目标 W, 回读 W)，仅当各项折扣一致且幅度合理时返回该比例，其余情况一律不补偿。
fn uniform_power_scale(pairs: &[(u32, Option<f32>)]) -> Option<f32> {
    let mut scale: Option<f32> = None;
    for &(target, actual) in pairs {
        if target == 0 {
            return None;
        }
        let ratio = actual? / target as f32;
        if !(0.6..=0.95).contains(&ratio) {
            return None;
        }
        match scale {
            Some(s) if (s - ratio).abs() > 0.03 => return None,
            Some(_) => {}
            None => scale = Some(ratio),
        }
    }
    scale
}

/// 回读功耗墙，若被固件等比打折则放大写入值，使实际生效值等于控制面板目标值
fn compensate_power_scale(
    auto_co: &AutoCoEngine,
    hal: &HalController,
    cp: &dz_protocol::ControlPanelState,
) {
    if auto_co.is_running() {
        return;
    }
    let st = hal.get_fmax_status(None);
    let pairs: Vec<(u32, Option<f32>)> = [
        (cp.stapm_enabled, cp.stapm_w, st.pm_stapm_w),
        (cp.fast_enabled, cp.fast_w, st.pm_fast_w),
        (cp.slow_enabled, cp.slow_w, st.pm_slow_w),
    ]
    .into_iter()
    .filter(|(enabled, ..)| *enabled)
    .map(|(_, target, actual)| (target, actual))
    .collect();
    let Some(scale) = uniform_power_scale(&pairs) else {
        return;
    };
    let scaled = |enabled: bool, w: u32| enabled.then(|| (w as f32 * 1000.0 / scale).round() as u32);
    let cfg = dz_protocol::CpuPowerConfig {
        stapm_mw: scaled(cp.stapm_enabled, cp.stapm_w),
        fast_mw: scaled(cp.fast_enabled, cp.fast_w),
        slow_mw: scaled(cp.slow_enabled, cp.slow_w),
        temp_limit_c: None,
        co_all_mv: None,
        turbo_disabled: None,
        max_cores_pct: None,
        fmax_mhz: None,
    };
    match hal.apply_cpu_power(&cfg) {
        Ok(()) => tracing::info!("[CpuKeep] 固件将功耗墙按 {scale:.2} 打折，已补偿至控制面板目标值"),
        Err(e) => tracing::warn!("[CpuKeep] 补偿功耗墙失败: {e}"),
    }
}

/// 检测硬件实际功耗墙/温度墙/FMax 是否偏离控制面板已开启的目标值，偏离则拉回
async fn enforce_enabled_cpu_limits(ctx: &Arc<DaemonContext>, cp: &dz_protocol::ControlPanelState) {
    let has_power_target =
        cp.stapm_enabled || cp.fast_enabled || cp.slow_enabled || cp.temp_enabled;
    if (!has_power_target && !cp.fmax_enabled) || ctx.auto_co.is_running() {
        return;
    }

    let hal = Arc::clone(&ctx.hal);
    let auto_co = ctx.auto_co.clone();
    let last_fmax = AtomicU64::new(ctx.last_fmax_mhz.load(Ordering::Relaxed));
    let cp_clone = cp.clone();
    let drifted = tokio::task::spawn_blocking(move || -> Option<bool> {
        if auto_co.is_running() {
            return Some(false);
        }
        let mut mismatch = false;
        if has_power_target {
            let st = hal.get_fmax_status(None);
            let diff = |actual: Option<f32>, target: u32| -> bool {
                match actual {
                    Some(a) => (a - target as f32).abs() > 1.5,
                    None => false, // 读不到 PM 时不盲目重发，交给用户手动应用
                }
            };
            if (cp_clone.stapm_enabled && diff(st.pm_stapm_w, cp_clone.stapm_w))
                || (cp_clone.fast_enabled && diff(st.pm_fast_w, cp_clone.fast_w))
                || (cp_clone.slow_enabled && diff(st.pm_slow_w, cp_clone.slow_w))
                || (cp_clone.temp_enabled && diff(st.pm_tctl_limit_c, cp_clone.temp_limit))
            {
                mismatch = true;
            }
        }
        if cp_clone.fmax_enabled {
            if let Some(cur) = hal.get_fmax_status(None).current_fmax_mhz {
                if cur.abs_diff(cp_clone.fmax_mhz) > 50 {
                    mismatch = true;
                }
            }
        }
        if mismatch {
            apply_cpu_limits_only(&auto_co, &hal, &cp_clone, &last_fmax);
            if has_power_target {
                std::thread::sleep(PM_REFRESH);
                compensate_power_scale(&auto_co, &hal, &cp_clone);
            }
        }
        Some(mismatch)
    })
    .await
    .ok()
    .flatten()
    .unwrap_or(false);

    if drifted {
        ctx.last_cpu_op_ms.store(now_ms(), Ordering::Relaxed);
        if cp.fmax_enabled {
            ctx.last_fmax_mhz.store(cp.fmax_mhz as u64, Ordering::Relaxed);
        }
        tracing::info!("[CpuKeep] 检测到固件/外部覆盖已开启的 CPU 限制，已按控制面板目标值拉回");
    }
}

/// 开机 / 服务启动时自动恢复用户上次保存并开启的控制面板参数（CPU 功耗/核心限制、全核/逐核 CO、GPU 超频）
fn apply_saved_control_state(
    hal: &Arc<HalController>,
    cp: &dz_protocol::ControlPanelState,
    crash_recovered: bool,
) {
    // 1. CPU 功耗墙 / 温度墙 / 核心限制 / 禁用睿频 / 全核 CO
    let has_cpu = false
        || cp.stapm_enabled
        || cp.fast_enabled
        || cp.slow_enabled
        || cp.temp_enabled
        || cp.limit_cores_enabled
        || cp.turbo_off
        || cp.fmax_enabled
        || (cp.all_core_co_enabled && !crash_recovered);

    if has_cpu {
        let max_cores_pct = cp.limit_cores_enabled.then(|| core_limit_pct(hal, cp));
        let cfg = dz_protocol::CpuPowerConfig {
            stapm_mw: cp.stapm_enabled.then_some(cp.stapm_w * 1000),
            fast_mw: cp.fast_enabled.then_some(cp.fast_w * 1000),
            slow_mw: cp.slow_enabled.then_some(cp.slow_w * 1000),
            temp_limit_c: cp.temp_enabled.then_some(cp.temp_limit),
            co_all_mv: (cp.all_core_co_enabled && !crash_recovered).then_some(cp.co_all),
            turbo_disabled: cp.turbo_off.then_some(true),
            max_cores_pct,
            fmax_mhz: cp.fmax_enabled.then_some(cp.fmax_mhz),
        };
        match hal.apply_cpu_power(&cfg) {
            Ok(()) => tracing::info!("[BootRestore] 已自动恢复 CPU 功耗/核心/全核降压配置"),
            Err(e) => tracing::warn!("[BootRestore] 恢复 CPU 配置失败: {e}"),
        }
    }

    // 2. 逐核 CO（仅当已开启且上次未触发自动降压崩溃回退时恢复，防止循环重启）
    if cp.per_core_enabled && !cp.all_core_co_enabled && !crash_recovered && !cp.per_core.is_empty() {
        let entries: Vec<dz_protocol::PerCoreCoEntry> = cp
            .per_core
            .iter()
            .enumerate()
            .map(|(idx, &mv)| dz_protocol::PerCoreCoEntry {
                ccd: (idx / 8) as u8,
                core: (idx % 8) as u8,
                mv,
            })
            .collect();
        match hal.apply_per_core_co(&entries) {
            Ok(_) => tracing::info!("[BootRestore] 已自动恢复 {} 核逐核降压 (Per-Core CO)", entries.len()),
            Err(e) => tracing::warn!("[BootRestore] 恢复逐核 CO 失败: {e}"),
        }
    }

    // 3. GPU 频率与超频
    if cp.gpu_lock_enabled
        || cp.gpu_core_offset_enabled
        || cp.gpu_mem_offset_enabled
        || cp.gpu_temp_limit_enabled
    {
        let gpu_cfg = dz_protocol::GpuOcConfig {
            core_lock_mhz: cp.gpu_lock_enabled.then_some(cp.gpu_lock_mhz),
            core_offset_mhz: cp.gpu_core_offset_enabled.then_some(cp.gpu_core_offset),
            mem_offset_mhz: cp.gpu_mem_offset_enabled.then_some(cp.gpu_mem_freq),
            temp_limit_c: cp.gpu_temp_limit_enabled.then_some(cp.gpu_temp_limit),
        };
        match hal.apply_gpu_oc(&gpu_cfg) {
            Ok(()) => tracing::info!("[BootRestore] 已自动恢复 GPU 频率与超频配置"),
            Err(e) => tracing::warn!("[BootRestore] 恢复 GPU 配置失败: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{conflicts_with_auto_co, skipped_by_auto_co, uniform_power_scale, AutoCoEngine};
    use dz_protocol::{
        ControlPanelState, CpuPowerConfig, IpcRequest, PerCoreCoEntry, PowerPlan, ThermalMode,
    };

    #[test]
    fn detects_uniform_power_saver_discount() {
        let s = uniform_power_scale(&[(35, Some(28.0)), (45, Some(36.0)), (40, Some(32.0))]).unwrap();
        assert!((s - 0.8).abs() < 0.001);
    }

    #[test]
    fn never_compensates_when_readback_is_not_a_uniform_discount() {
        // 已达标、偏高、读不到、单项被固件截断、幅度异常、无已开启项
        assert_eq!(uniform_power_scale(&[(35, Some(35.0)), (45, Some(45.0))]), None);
        assert_eq!(uniform_power_scale(&[(35, Some(43.8))]), None);
        assert_eq!(uniform_power_scale(&[(35, Some(28.0)), (45, None)]), None);
        assert_eq!(uniform_power_scale(&[(35, Some(35.0)), (90, Some(72.0))]), None);
        assert_eq!(uniform_power_scale(&[(35, Some(10.0))]), None);
        assert_eq!(uniform_power_scale(&[]), None);
    }

    #[test]
    fn auto_co_conflict_list_covers_mode_power_cpu_and_co_writes() {
        let conflicts = [
            IpcRequest::SetThermalMode { mode: ThermalMode::Gaming },
            IpcRequest::SetPowerPlan { plan: PowerPlan::Balanced },
            IpcRequest::SetPowerSchemeByGuid { guid: "381b4222-f694-41f0-9685-ff5bb260df2e".into() },
            IpcRequest::ApplyCpuPower(CpuPowerConfig {
                stapm_mw: Some(35_000),
                fast_mw: None,
                slow_mw: None,
                temp_limit_c: Some(80),
                co_all_mv: None,
                turbo_disabled: None,
                max_cores_pct: None,
                fmax_mhz: None,
            }),
            IpcRequest::ApplyPerCoreCo {
                entries: vec![PerCoreCoEntry { ccd: 0, core: 0, mv: -10 }],
            },
            IpcRequest::ResetPerCoreCo,
            IpcRequest::SaveControlState(ControlPanelState::default()),
        ];
        for req in &conflicts {
            assert!(conflicts_with_auto_co(req), "{req:?} must be skipped while auto_co runs");
        }
    }

    #[test]
    fn auto_co_does_not_block_reads_pause_or_other_controls() {
        let allowed = [
            IpcRequest::GetAutoCoStatus,
            IpcRequest::StopAutoCo,
            IpcRequest::GetControlState,
            IpcRequest::GetControlStateForMode { mode: ThermalMode::Gaming },
            IpcRequest::SaveControlStateForMode {
                mode: ThermalMode::Silent,
                state: ControlPanelState::default(),
            },
            IpcRequest::GetTelemetry,
            IpcRequest::Ping,
            IpcRequest::SetKbBacklight { level: 2 },
        ];
        for req in &allowed {
            assert!(!conflicts_with_auto_co(req), "{req:?} should stay available");
        }
    }

    #[test]
    fn skipped_response_is_success_with_skipped_marker_not_error() {
        let resp = skipped_by_auto_co(42);
        assert!(resp.ok);
        assert_eq!(resp.id, 42);
        assert!(resp.error.is_none());
        let data = resp.data.expect("payload");
        assert_eq!(data["applied"], false);
        assert_eq!(data["skipped"], "auto_co");
    }

    #[test]
    fn auto_co_running_flag_toggles_independently_of_stop_request() {
        let engine = AutoCoEngine::for_test(true);
        assert!(engine.is_running());
        // 调用 stop() 只设置停止请求标志，引擎收尾完成前 is_running() 仍为 true，
        // 后台延迟任务因此在收尾完成前也不会抢着写硬件
        engine.stop();
        assert!(engine.is_running());
        engine.set_running_for_test(false);
        assert!(!engine.is_running());
    }
}
