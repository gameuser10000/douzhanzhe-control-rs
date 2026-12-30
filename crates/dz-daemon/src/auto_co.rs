//! 全自动分核降压寻优引擎 v9。
//!
//! v8 及以前测不出真实极限：安静模式 35W 功耗墙下核心只有 3 GHz 出头，
//! 低频「通过」不代表高频稳定；下限又锁死在 -30。
//!
//! v9：
//! - 测试期间整机切到斗战模式，确认功耗墙、温度墙和频率上限都已放开，结束后恢复。
//! - 每核先在 0 档测基准频率，跑不到高频的档位不算通过。
//! - 稳定标准：VT3 + BKT + FPU 全过（见 `stress.rs`）。
//! - 短测圈范围、长测定极限（见 `co_search.rs`），下限最低 -30。
//! - 综合验证失败时定位到具体核心再回退，不再所有核一起退。
//! - 断点先落盘再改电压，死机重启后该档按失败处理；旧版断点整份作废。

use crate::co_search::{CoreSearch, Depth, Next};
use crate::stress::{
    discover_core_pins, find_ycruncher_bins, now_unix_ms, run_load, CorePin, Load, StepError,
    YCruncherBins, CORE_COUNT,
};
use directories::ProjectDirs;
use dz_hal::HalController;
use dz_protocol::{AutoCoConfig, AutoCoStatus, CoreTuneState, CpuPowerConfig, PerCoreCoEntry, ThermalMode};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

const ENGINE_VERSION: u32 = 9;
/// 最低只测到 -30。更低的档位在这颗 8940HX 上没有可靠依据，不提供
const CO_HARD_FLOOR: i32 = -30;
/// 单核 BKT 至少要跑到的频率。实测本机斗战模式 4.65–4.83 GHz，安静模式只有 3.4 GHz
const MIN_BOOST_MHZ: u32 = 4500;
/// 降压后的频率不应低于 0 档基准的这个比例，否则多半是过热或功耗受限
const MIN_BASELINE_RATIO: f32 = 0.94;
const LOW_CLOCK_RETRIES: u32 = 4;
/// 测试期间的最低功耗墙（长时 / 短时 / 峰值，W）与温度墙
const TEST_STAPM_W: u32 = 65;
const TEST_SLOW_W: u32 = 75;
const TEST_FAST_W: u32 = 90;
const TEST_TCTL_C: u32 = 95;
const TEST_FMAX_MHZ: u32 = 5350;
const QUICK_PHASE_SEC: u64 = 20;
const VERIFY_ROUNDS: usize = 8;
const VERIFY_BACKOFF: i32 = 2;

/// 测试前的整机状态。文件存在即表示测试没有正常收尾，下次启动要恢复
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedEnv {
    pub mode: ThermalMode,
    fmax_mhz: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
pub enum EnvChange {
    Testing(ThermalMode),
    Restored(ThermalMode),
}

type EnvHook = Box<dyn Fn(EnvChange) + Send>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Probing {
    idx: usize,
    mv: i32,
    depth: Depth,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Checkpoint {
    engine_version: u32,
    /// 正在测试的档位；重启后仍存在说明这一档导致死机
    probing: Option<Probing>,
    verifying: bool,
    verified: bool,
    searches: Vec<CoreSearch>,
    cores: Vec<CoreTuneState>,
}

struct SleepInhibitor;

impl SleepInhibitor {
    fn acquire() -> Self {
        unsafe {
            let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        }
        Self
    }
}

impl Drop for SleepInhibitor {
    fn drop(&mut self) {
        unsafe {
            let _ = SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

struct Shared {
    status: Mutex<AutoCoStatus>,
    searches: Mutex<Vec<CoreSearch>>,
    stop: AtomicBool,
    checkpoint_path: PathBuf,
    env_path: PathBuf,
}

impl Shared {
    fn status(&self) -> MutexGuard<'_, AutoCoStatus> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn searches(&self) -> MutexGuard<'_, Vec<CoreSearch>> {
        self.searches.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, probing: Option<Probing>, verifying: bool) -> Result<(), String> {
        let cp = {
            let searches = self.searches().clone();
            let st = self.status();
            Checkpoint {
                engine_version: ENGINE_VERSION,
                probing,
                verifying,
                verified: st.verified,
                searches,
                cores: st.cores.clone(),
            }
        };
        write_durable(&self.checkpoint_path, &cp).map_err(|e| format!("保存断点失败: {e}"))
    }
}

#[derive(Clone)]
pub struct AutoCoEngine {
    shared: Arc<Shared>,
}

fn is_done_status(s: &str) -> bool {
    matches!(s, "limit" | "capped30" | "failed")
}

fn count_done(cores: &[CoreTuneState]) -> usize {
    cores.iter().filter(|c| is_done_status(&c.status)).count()
}

impl AutoCoEngine {
    pub fn new() -> Self {
        let dir = ProjectDirs::from("com", "Douzhanzhe", "DouzhanzheControlV3")
            .map(|d| d.config_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("config"));
        let _ = std::fs::create_dir_all(&dir);
        Self::open(dir.join("auto_co_checkpoint.json"), dir.join("auto_co_env.json"))
    }

    fn open(checkpoint_path: PathBuf, env_path: PathBuf) -> Self {
        let raw = std::fs::read_to_string(&checkpoint_path).ok();
        let (cp, crash_note, info) = load_checkpoint(raw.as_deref());
        let completed = count_done(&cp.cores);
        let message = if find_ycruncher_bins().is_none() {
            "未找到 y-cruncher 组件，请检查 assets/y-cruncher/Binaries 目录".into()
        } else if let Some(note) = crash_note.clone().or(info) {
            note
        } else if completed == CORE_COUNT && !cp.verified {
            "各核极限已测完，还差全核综合验证，点「继续」完成".into()
        } else if completed == CORE_COUNT {
            "已完成并通过全核综合验证".into()
        } else if cp.searches.iter().any(CoreSearch::started) {
            format!("已保存进度（{completed}/{CORE_COUNT} 核完成），可从断点继续")
        } else {
            "就绪。测试会切到斗战模式，过程中可能死机重启，请先保存文件并关闭占 CPU 的程序".into()
        };
        let status = AutoCoStatus {
            running: false,
            current_ccd: None,
            current_core: None,
            current_mv: 0,
            step_progress_pct: 0,
            completed_cores: completed,
            total_cores: CORE_COUNT,
            message,
            crash_recovered_note: crash_note.clone(),
            verified: cp.verified,
            current_mhz: None,
            cores: cp.cores,
        };
        let shared = Arc::new(Shared {
            status: Mutex::new(status),
            searches: Mutex::new(cp.searches),
            stop: AtomicBool::new(false),
            checkpoint_path,
            env_path,
        });
        if raw.is_some() {
            // 立即写回已处理的断点，避免同一次死机被重复计入
            let _ = shared.save(None, false);
        }
        Self { shared }
    }

    pub fn status(&self) -> AutoCoStatus {
        self.shared.status().clone()
    }

    pub fn is_running(&self) -> bool {
        self.shared.status().running
    }

    /// 纯内存构造测试用引擎（不读写磁盘断点文件）
    #[cfg(test)]
    pub fn for_test(running: bool) -> Self {
        let mut status = AutoCoStatus {
            running,
            current_ccd: None,
            current_core: None,
            current_mv: 0,
            step_progress_pct: 0,
            completed_cores: 0,
            total_cores: CORE_COUNT,
            message: String::new(),
            crash_recovered_note: None,
            verified: false,
            current_mhz: None,
            cores: default_core_states(),
        };
        status.completed_cores = count_done(&status.cores);
        Self {
            shared: Arc::new(Shared {
                status: Mutex::new(status),
                searches: Mutex::new(vec![CoreSearch::default(); CORE_COUNT]),
                stop: AtomicBool::new(false),
                checkpoint_path: PathBuf::new(),
                env_path: PathBuf::new(),
            }),
        }
    }

    /// 测试用：直接把 running 标志切回 false（模拟寻优线程收尾结束）
    #[cfg(test)]
    pub fn set_running_for_test(&self, running: bool) {
        self.shared.status().running = running;
    }

    /// 上次测试没有正常收尾（死机、断电或服务被终止）时，返回测试前的整机状态
    pub fn interrupted_env(&self) -> Option<SavedEnv> {
        let raw = std::fs::read_to_string(&self.shared.env_path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// 恢复中断前的模式，并把可能残留的逐核降压清零。返回是否成功
    pub fn recover_interrupted_env(&self, hal: &HalController, env: &SavedEnv) -> bool {
        if let Err(e) = zero_all(hal) {
            tracing::warn!("[AutoCo] 清零残留逐核降压失败: {e}");
        }
        let ok = restore_env(hal, env);
        if ok {
            let _ = std::fs::remove_file(&self.shared.env_path);
        }
        ok
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let mut st = self.shared.status();
        if st.running {
            st.message = "正在暂停，保存进度并恢复原来的模式和降压...".into();
        }
    }

    pub fn start(
        &self,
        hal: Arc<HalController>,
        cfg: AutoCoConfig,
        mode: ThermalMode,
        on_env: EnvHook,
    ) -> Result<(), String> {
        let bins = find_ycruncher_bins()
            .ok_or_else(|| "未找到 y-cruncher 烤机组件 (assets/y-cruncher/Binaries)".to_string())?;
        {
            let mut searches = self.shared.searches();
            let mut st = self.shared.status();
            if st.running {
                return Err("全自动分核测试已在运行中".into());
            }
            if !cfg.resume {
                *searches = vec![CoreSearch::default(); CORE_COUNT];
                st.cores = default_core_states();
            }
            st.running = true;
            st.verified = false;
            st.crash_recovered_note = None;
            st.step_progress_pct = 0;
            st.completed_cores = count_done(&st.cores);
            st.message = "正在准备测试环境（约 8 秒）：准备切到斗战模式...".into();
        }
        self.shared.stop.store(false, Ordering::SeqCst);
        let runner = Runner {
            shared: Arc::clone(&self.shared),
            hal,
            bins,
            pins: discover_core_pins(),
            step: cfg.step_mv.clamp(1, 10),
            floor: cfg.min_mv.clamp(CO_HARD_FLOOR, -5),
            full_sec: cfg.duration_per_step_sec.clamp(180, 900) as u64,
            margin: cfg.safety_margin_mv.clamp(0, 10),
            background_pct: 0,
        };
        std::thread::spawn(move || runner.run(mode, on_env));
        Ok(())
    }
}

/// 解析断点。返回 (断点, 死机提示, 普通提示)
fn load_checkpoint(raw: Option<&str>) -> (Checkpoint, Option<String>, Option<String>) {
    let fresh = || Checkpoint {
        engine_version: ENGINE_VERSION,
        searches: vec![CoreSearch::default(); CORE_COUNT],
        cores: default_core_states(),
        ..Checkpoint::default()
    };
    let Some(raw) = raw else {
        return (fresh(), None, None);
    };
    let mut cp = match serde_json::from_str::<Checkpoint>(raw) {
        Ok(cp)
            if cp.engine_version == ENGINE_VERSION
                && cp.searches.len() == CORE_COUNT
                && cp.cores.len() == CORE_COUNT =>
        {
            cp
        }
        _ => {
            let info = "旧版测试结果是在低频下得到的，已全部作废，请重新测试".to_string();
            return (fresh(), None, Some(info));
        }
    };
    for c in cp.cores.iter_mut().filter(|c| c.status == "testing") {
        c.status = "pending".into();
        c.note = "已暂停，可从断点继续".into();
    }
    let mut note = None;
    if let Some(p) = cp.probing.take().filter(|p| p.idx < CORE_COUNT) {
        cp.searches[p.idx].failed(p.mv, p.depth);
        let slot = &mut cp.cores[p.idx];
        slot.status = "pending".into();
        slot.note = format!("{} 档测试时死机，已记为失败", p.mv);
        note = Some(format!(
            "上次测到 {} 的 {} 档时电脑死机或重启，该档已记为失败。点「继续」接着测",
            core_name(p.idx),
            p.mv
        ));
    } else if cp.verifying {
        for c in cp.cores.iter_mut().filter(|c| c.best_mv < 0) {
            c.best_mv = (c.best_mv + VERIFY_BACKOFF).min(0);
            c.note = format!("综合验证时死机，已回退到 {} 档", c.best_mv);
        }
        note = Some(format!(
            "上次全核综合验证时死机，无法判断是哪个核，所有核心已回退 {VERIFY_BACKOFF} 档。点「继续」重新验证"
        ));
    }
    cp.verifying = false;
    (cp, note, None)
}

fn default_core_states() -> Vec<CoreTuneState> {
    (0..CORE_COUNT)
        .map(|idx| CoreTuneState {
            ccd: (idx / 8) as u8,
            core: (idx % 8) as u8,
            status: "pending".into(),
            best_mv: 0,
            testing_mv: 0,
            note: "等待测试".into(),
        })
        .collect()
}

fn core_name(idx: usize) -> String {
    format!("CCD{}·C{}", idx / 8, idx % 8)
}

/// 先写临时文件并刷盘再替换，死机时不会留下半截文件
fn write_durable<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(value)?)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

fn recommend_mv(limit_mv: i32, margin: i32) -> i32 {
    (limit_mv + margin.max(0)).min(0)
}

fn snapshot_co(hal: &HalController) -> Option<Vec<i32>> {
    (0..CORE_COUNT)
        .map(|i| hal.read_per_core_co((i / 8) as u8, (i % 8) as u8))
        .collect()
}

fn apply_co(hal: &HalController, values: &[i32]) -> Result<(), String> {
    let entries: Vec<PerCoreCoEntry> = values
        .iter()
        .enumerate()
        .map(|(i, &mv)| PerCoreCoEntry { ccd: (i / 8) as u8, core: (i % 8) as u8, mv })
        .collect();
    let results = hal.apply_per_core_co(&entries)?;
    match results.iter().find(|r| r.status != 0x01 || r.readback.is_some_and(|rb| rb != r.mv)) {
        Some(r) => Err(format!(
            "CCD{}·C{} 写入 {} 档未生效（状态 0x{:02X}，回读 {:?}）",
            r.ccd, r.core, r.mv, r.status, r.readback
        )),
        None => Ok(()),
    }
}

fn zero_all(hal: &HalController) -> Result<(), String> {
    apply_co(hal, &[0; CORE_COUNT])
}

/// 切模式的 WMI 调用偶尔会失败一次，需要重试
fn set_mode(hal: &HalController, mode: ThermalMode) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..6 {
        match hal.set_thermal_mode(mode) {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err(last)
}

fn restore_env(hal: &HalController, env: &SavedEnv) -> bool {
    if let Some(mhz) = env.fmax_mhz {
        if let Err(e) = hal.apply_cpu_power(&CpuPowerConfig { fmax_mhz: Some(mhz), ..empty_power() }) {
            tracing::warn!("[AutoCo] 恢复频率上限失败: {e}");
        }
    }
    match set_mode(hal, env.mode) {
        Ok(()) => true,
        Err(e) => {
            tracing::error!("[AutoCo] 恢复性能模式失败: {e}");
            false
        }
    }
}

fn empty_power() -> CpuPowerConfig {
    CpuPowerConfig {
        stapm_mw: None,
        fast_mw: None,
        slow_mw: None,
        temp_limit_c: None,
        co_all_mv: None,
        turbo_disabled: None,
        max_cores_pct: None,
        fmax_mhz: None,
    }
}

enum Halt {
    Stopped,
    Abort(String),
}

struct Runner {
    shared: Arc<Shared>,
    hal: Arc<HalController>,
    bins: YCruncherBins,
    pins: Vec<CorePin>,
    step: i32,
    floor: i32,
    full_sec: u64,
    margin: i32,
    background_pct: u8,
}

impl Runner {
    fn run(mut self, mode: ThermalMode, on_env: EnvHook) {
        let _awake = SleepInhibitor::acquire();
        let saved_co = snapshot_co(&self.hal);
        let env = SavedEnv { mode, fmax_mhz: self.hal.get_fmax_status(None).current_fmax_mhz };

        let outcome = write_durable(&self.shared.env_path, &env)
            .map_err(|e| Halt::Abort(format!("无法保存测试前的状态: {e}")))
            .and_then(|()| {
                on_env(EnvChange::Testing(ThermalMode::Gaming));
                self.prepare()
            })
            .and_then(|()| self.search_all())
            .and_then(|()| self.verify());

        let co_restored = match &saved_co {
            Some(values) => apply_co(&self.hal, values),
            None => zero_all(&self.hal),
        };
        let mode_restored = restore_env(&self.hal, &env);
        if mode_restored {
            let _ = std::fs::remove_file(&self.shared.env_path);
        }

        {
            let mut st = self.shared.status();
            st.current_ccd = None;
            st.current_core = None;
            st.current_mhz = None;
            st.step_progress_pct = 0;
            st.completed_cores = count_done(&st.cores);
            for c in st.cores.iter_mut().filter(|c| c.status == "testing") {
                c.status = "pending".into();
                c.note = "已暂停，可从断点继续".into();
            }
            let mut msg = match outcome {
                Ok(()) => "寻优完成，已通过全核综合验证。点「填入并应用推荐值」后才会生效".to_string(),
                Err(Halt::Stopped) => {
                    format!("已暂停并保存进度（{}/{} 核完成）", st.completed_cores, st.total_cores)
                }
                Err(Halt::Abort(reason)) => format!("测试已停止：{reason}。进度已保存"),
            };
            if let Err(e) = co_restored {
                msg.push_str(&format!("。注意：恢复原来的逐核降压失败（{e}），请重新应用一次"));
            } else if saved_co.is_none() {
                msg.push_str("。未能读到测试前的逐核降压，已全部归零");
            }
            if !mode_restored {
                msg.push_str("。注意：切回原性能模式失败，请手动切换");
            }
            st.message = msg;
        }
        if let Err(e) = self.shared.save(None, false) {
            tracing::error!("[AutoCo] {e}");
        }
        // 先恢复再标记结束，避免后台的功耗保持任务提前介入
        self.shared.status().running = false;
        on_env(EnvChange::Restored(if mode_restored { env.mode } else { ThermalMode::Gaming }));
    }

    fn check_stop(&self) -> Result<(), Halt> {
        if self.shared.stop.load(Ordering::Relaxed) { Err(Halt::Stopped) } else { Ok(()) }
    }

    fn sleep(&self, sec: u64) -> Result<(), Halt> {
        for _ in 0..sec * 5 {
            self.check_stop()?;
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    fn say(&self, msg: String) {
        self.shared.status().message = msg;
    }

    fn prepare(&mut self) -> Result<(), Halt> {
        self.say("准备环境 [1/4]：正在将 16 核逐核降压清零并回读校验...".into());
        zero_all(&self.hal).map_err(|e| Halt::Abort(format!("无法将逐核降压归零：{e}")))?;
        self.check_stop()?;
        self.say("准备环境 [2/4]：正在切换斗战模式...".into());
        self.enter_test_mode()?;
        self.check_stop()?;
        self.say("准备环境 [3/4]：功耗墙已放开，正在采样初始负载与温度...".into());
        let _ = self.hal.sample_telemetry();
        self.sleep(3)?;
        self.background_pct = self.hal.sample_telemetry().cpu_usage_pct;
        self.say("准备环境 [4/4]：环境就绪，即将开始第 1 核 0 档基准测试...".into());
        Ok(())
    }

    fn enter_test_mode(&self) -> Result<(), Halt> {
        set_mode(&self.hal, ThermalMode::Gaming)
            .map_err(|e| Halt::Abort(format!("切换到斗战模式失败：{e}")))?;
        self.sleep(3)?;
        self.say("准备环境 [2/4]：斗战模式已切换，正在放开核心数限制...".into());
        if let Err(e) = self.hal.sync_max_active_cores_pct(100) {
            tracing::warn!("[AutoCo] 放开核心数限制失败: {e}");
        }
        self.say("准备环境 [2/4]：正在读取功耗墙与频率上限...".into());
        let st = self.hal.get_fmax_status(None);
        let raise = |now: Option<f32>, min: u32| now.is_some_and(|w| w < min as f32 - 1.0).then_some(min);
        let cfg = CpuPowerConfig {
            stapm_mw: raise(st.pm_stapm_w, TEST_STAPM_W).map(|w| w * 1000),
            slow_mw: raise(st.pm_slow_w, TEST_SLOW_W).map(|w| w * 1000),
            fast_mw: raise(st.pm_fast_w, TEST_FAST_W).map(|w| w * 1000),
            temp_limit_c: raise(st.pm_tctl_limit_c, TEST_TCTL_C),
            fmax_mhz: st.current_fmax_mhz.is_some_and(|m| m + 50 < TEST_FMAX_MHZ).then_some(TEST_FMAX_MHZ),
            ..empty_power()
        };
        self.hal
            .apply_cpu_power(&cfg)
            .map_err(|e| Halt::Abort(format!("放开功耗墙失败：{e}")))?;
        self.say("准备环境 [2/4]：功耗墙与温度墙已下发，等待固件生效...".into());
        self.sleep(1)
    }

    /// 测试途中按了 Fn 快捷键等导致功耗墙变低时，重新切回测试环境
    fn ensure_test_mode(&self) -> Result<(), Halt> {
        let low = self.hal.get_fmax_status(None).pm_stapm_w.is_some_and(|w| w < TEST_STAPM_W as f32 * 0.9);
        if low {
            tracing::warn!("[AutoCo] 功耗墙被改低，重新切到斗战模式");
            self.enter_test_mode()?;
        }
        Ok(())
    }

    fn cooldown(&self) -> Result<(), Halt> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(30) {
            let st = self.hal.get_fmax_status(None);
            let (Some(t), Some(limit)) = (st.pm_tctl_value_c, st.pm_tctl_limit_c) else {
                return Ok(());
            };
            if t < limit - 10.0 {
                return Ok(());
            }
            self.sleep(1)?;
        }
        Ok(())
    }

    fn load(&self, load: Load, logical: &[usize], sec: u64, since_ms: u64, from: u8, to: u8) -> Result<Option<u32>, StepError> {
        let shared = &self.shared;
        run_load(&self.bins, load, logical, sec, since_ms, &shared.stop, &mut |frac, mhz| {
            let mut st = shared.status();
            st.step_progress_pct = from + (frac * (to - from) as f64) as u8;
            if mhz.is_some() {
                st.current_mhz = mhz;
            }
        })
    }

    fn logical_for(&self, idx: usize, load: Load) -> Vec<usize> {
        let all = &self.pins[idx].logical;
        if load.single_thread() { all[..1].to_vec() } else { all.clone() }
    }

    fn search_all(&self) -> Result<(), Halt> {
        for idx in 0..CORE_COUNT {
            let mut baseline = None;
            loop {
                self.check_stop()?;
                let next = self.shared.searches()[idx].next(self.step, self.floor);
                let Next::Probe(mv, depth) = next else {
                    self.finish_core(idx, next)?;
                    break;
                };
                let base = match baseline {
                    Some(b) => b,
                    None => *baseline.insert(self.baseline(idx)?),
                };
                self.probe(idx, mv, depth, base)?;
            }
        }
        Ok(())
    }

    fn mark_testing(&self, idx: usize, mv: i32, note: String) {
        let mut st = self.shared.status();
        st.current_ccd = Some((idx / 8) as u8);
        st.current_core = Some((idx % 8) as u8);
        st.current_mv = mv;
        st.step_progress_pct = 0;
        st.message = format!("{} @ {mv} 档：{note}", core_name(idx));
        let slot = &mut st.cores[idx];
        slot.status = "testing".into();
        slot.testing_mv = mv;
        slot.note = note;
    }

    /// 0 档基准：确认能冲到高频，也确认测试器在不降压时不报错
    fn baseline(&self, idx: usize) -> Result<u32, Halt> {
        self.mark_testing(idx, 0, "测 0 档基准频率".into());
        self.set_core(idx, 0)?;
        self.boost_check(idx, MIN_BOOST_MHZ, now_unix_ms()).map_err(|e| match e {
            StepError::Unstable { reason, .. } => {
                Halt::Abort(format!("{} 在 0 档就报错（{reason}），先排查散热、内存或其他超频", core_name(idx)))
            }
            other => halt(other),
        })
    }

    /// 单线程 BKT 频率检查。跑不到目标频率时降温重试，仍不够则停止整个测试
    fn boost_check(&self, idx: usize, need: u32, since_ms: u64) -> Result<u32, StepError> {
        let logical = self.logical_for(idx, Load::Bkt);
        let mut best = 0;
        for attempt in 0..=LOW_CLOCK_RETRIES {
            if attempt > 0 {
                self.say(format!("{} 只跑到 {best} MHz，等降温后重试（{attempt}/{LOW_CLOCK_RETRIES}）", core_name(idx)));
                self.sleep(15).map_err(step_error)?;
                self.ensure_test_mode().map_err(step_error)?;
            }
            self.cooldown().map_err(step_error)?;
            let mhz = self
                .load(Load::Bkt, &logical, 12, since_ms, 0, 10)?
                .ok_or_else(|| StepError::Harness("读不到核心频率，无法判断是否跑到高频".into()))?;
            best = best.max(mhz);
            if mhz >= need {
                return Ok(mhz);
            }
        }
        let t = self.hal.get_fmax_status(None);
        Err(StepError::Harness(format!(
            "{} 最高只跑到 {best} MHz（需要 {need} MHz），低频下的结果不可信。开测时后台占用 CPU {}%，温度墙 {:.0}°C；请关闭后台程序、改善散热后再继续",
            core_name(idx),
            self.background_pct,
            t.pm_tctl_limit_c.unwrap_or(0.0)
        )))
    }

    fn set_core(&self, idx: usize, mv: i32) -> Result<(), Halt> {
        let mut values = [0; CORE_COUNT];
        values[idx] = mv;
        apply_co(&self.hal, &values).map_err(Halt::Abort)
    }

    fn probe(&self, idx: usize, mv: i32, depth: Depth, baseline: u32) -> Result<(), Halt> {
        self.ensure_test_mode()?;
        let kind = if depth == Depth::Quick { "短测" } else { "长测" };
        self.mark_testing(idx, mv, format!("{kind} VT3 + BKT + FPU"));
        self.shared.save(Some(Probing { idx, mv, depth }), false).map_err(Halt::Abort)?;
        self.set_core(idx, mv)?;

        let need = MIN_BOOST_MHZ.max((baseline as f32 * MIN_BASELINE_RATIO) as u32);
        let result = self.stress_core(idx, mv, depth, need);
        self.set_core(idx, 0)?;
        {
            let mut searches = self.shared.searches();
            match &result {
                Ok(()) => searches[idx].passed(mv, depth),
                Err(StepError::Unstable { reason, .. }) => {
                    tracing::info!("[AutoCo] {} {mv} 档{kind}失败: {reason}", core_name(idx));
                    searches[idx].failed(mv, depth);
                }
                Err(_) => {}
            }
        }
        self.shared.save(None, false).map_err(Halt::Abort)?;
        match result {
            Ok(()) | Err(StepError::Unstable { .. }) => Ok(()),
            Err(e) => Err(halt(e)),
        }
    }

    fn stress_core(&self, idx: usize, mv: i32, depth: Depth, need: u32) -> Result<(), StepError> {
        let since = now_unix_ms();
        let full = self.full_sec;
        let phases: Vec<(Load, u64)> = match depth {
            Depth::Quick => vec![
                (Load::Vt3Avx512, QUICK_PHASE_SEC),
                (Load::FpuSse, QUICK_PHASE_SEC),
            ],
            Depth::Full => vec![
                (Load::Bkt, full / 3),
                (Load::Vt3Avx2, full / 6),
                (Load::Vt3Avx512, full / 6),
                (Load::FpuSse, full / 6),
                (Load::FpuAvx512, full / 6),
            ],
        };
        // 频率检查本身就是一段 BKT
        self.boost_check(idx, need, since)?;
        let span = 90 / phases.len() as u8;
        for (i, &(load, sec)) in phases.iter().enumerate() {
            self.say(format!("{} @ {mv} 档：{}（{sec} 秒）", core_name(idx), load.label()));
            let from = 10 + i as u8 * span;
            let mhz = self.load(load, &self.logical_for(idx, load), sec, since, from, from + span)?;
            if load == Load::Bkt && mhz.is_some_and(|m| m < need) {
                // 长时间 BKT 途中降频：降温后补测一次频率，跑不到就停，不当作通过
                self.boost_check(idx, need, since)?;
                self.load(load, &self.logical_for(idx, load), sec, since, from, from + span)?
                    .filter(|&m| m >= need)
                    .ok_or_else(|| {
                        StepError::Harness(format!(
                            "{} 持续测试时频率掉到 {} MHz 以下，低频下的结果不可信，请改善散热或关闭后台程序",
                            core_name(idx),
                            need
                        ))
                    })?;
            }
        }
        Ok(())
    }

    fn finish_core(&self, idx: usize, result: Next) -> Result<(), Halt> {
        let (limit, status) = match result {
            Next::Floor(l) => (l, "capped30"),
            Next::Limit(0) => (0, "failed"),
            Next::Limit(l) => (l, "limit"),
            Next::Probe(..) => unreachable!("搜索尚未结束"),
        };
        {
            let mut st = self.shared.status();
            let slot = &mut st.cores[idx];
            if slot.status == status {
                return Ok(()); // 续测时跳过已完成的核，保留综合验证的回退结果
            }
            let best = recommend_mv(limit, self.margin);
            slot.status = status.into();
            slot.best_mv = best;
            slot.testing_mv = limit;
            slot.note = match status {
                "capped30" => format!("到下限 {limit} 档仍稳定，极限可能更低 → 推荐 {best} 档"),
                "failed" => "-1 档也不稳定，保持 0 档".into(),
                _ => format!("极限 {limit} 档 → 推荐 {best} 档"),
            };
            st.completed_cores = count_done(&st.cores);
        }
        self.shared.save(None, false).map_err(Halt::Abort)
    }

    /// 全核综合验证：所有推荐值同时生效。失败时定位核心并只回退它
    fn verify(&self) -> Result<(), Halt> {
        for round in 1..=VERIFY_ROUNDS {
            self.check_stop()?;
            self.ensure_test_mode()?;
            let values: Vec<i32> = self.shared.status().cores.iter().map(|c| c.best_mv).collect();
            self.shared.save(None, true).map_err(Halt::Abort)?;
            let failure = match self.verify_once(&values, round) {
                Ok(()) => {
                    self.shared.status().verified = true;
                    return self.shared.save(None, false).map_err(Halt::Abort);
                }
                Err((idxs, StepError::Unstable { reason, logical })) => {
                    let mut culprits = if idxs.is_empty() { self.cores_of(&logical) } else { idxs };
                    culprits.retain(|&i| values[i] < 0);
                    if culprits.is_empty() {
                        culprits = self.isolate(&values)?;
                    }
                    (culprits, reason)
                }
                Err((_, e)) => return Err(halt(e)),
            };
            let (culprits, reason) = failure;
            if culprits.is_empty() {
                return Err(Halt::Abort(format!("所有核心已是 0 档，综合验证仍报错（{reason}），请排查散热或内存")));
            }
            let mut st = self.shared.status();
            for i in culprits {
                let slot = &mut st.cores[i];
                slot.best_mv = (slot.best_mv + VERIFY_BACKOFF).min(0);
                slot.note = format!("综合验证报错，已回退到 {} 档", slot.best_mv);
            }
        }
        Err(Halt::Abort(format!("综合验证回退 {VERIFY_ROUNDS} 轮后仍未通过，建议加大安全余量后重测")))
    }

    fn cores_of(&self, logical: &[usize]) -> Vec<usize> {
        (0..CORE_COUNT)
            .filter(|&i| self.pins[i].logical.iter().any(|l| logical.contains(l)))
            .collect()
    }

    fn all_logical(&self) -> Vec<usize> {
        self.pins.iter().flat_map(|p| p.logical.iter().copied()).collect()
    }

    fn verify_once(&self, values: &[i32], round: usize) -> Result<(), (Vec<usize>, StepError)> {
        let none = |e| (Vec::new(), e);
        apply_co(&self.hal, values).map_err(|e| none(StepError::Harness(e)))?;
        let since = now_unix_ms();
        for idx in 0..CORE_COUNT {
            self.say(format!("综合验证第 {round} 轮 [1/3]：{} 单核爆发", core_name(idx)));
            let p = (idx * 30 / CORE_COUNT) as u8;
            self.load(Load::Bkt, &self.logical_for(idx, Load::Bkt), 8, since, p, p + 1)
                .map_err(|e| (vec![idx], e))?;
        }
        let sec = self.full_sec.max(180);
        for (n, load, from) in [(2, Load::MixedAvx512, 30u8), (3, Load::Bkt, 65)] {
            self.say(format!("综合验证第 {round} 轮 [{n}/3]：全核 {}（约 {sec} 秒）", load.label()));
            self.load(load, &self.all_logical(), sec, since, from, from + 34).map_err(none)?;
        }
        Ok(())
    }

    /// 报错没有点名核心时，每次只给一半核心降压来缩小范围。
    /// 单独测两半都不复现时，返回当前范围内的全部核心
    fn isolate(&self, values: &[i32]) -> Result<Vec<usize>, Halt> {
        let mut group: Vec<usize> = (0..CORE_COUNT).filter(|&i| values[i] < 0).collect();
        while group.len() > 1 {
            let (a, b) = group.split_at(group.len() / 2);
            if self.group_fails(a, values)? {
                group = a.to_vec();
            } else if self.group_fails(b, values)? {
                group = b.to_vec();
            } else {
                break;
            }
        }
        Ok(group)
    }

    fn group_fails(&self, group: &[usize], values: &[i32]) -> Result<bool, Halt> {
        let mut only = [0; CORE_COUNT];
        for &i in group {
            only[i] = values[i];
        }
        apply_co(&self.hal, &only).map_err(Halt::Abort)?;
        self.say(format!("综合验证报错，正在排查：{} 到 {}", core_name(group[0]), core_name(group[group.len() - 1])));
        let since = now_unix_ms();
        for load in [Load::MixedAvx512, Load::Bkt] {
            match self.load(load, &self.all_logical(), 60, since, 0, 99) {
                Ok(_) => {}
                Err(StepError::Unstable { .. }) => return Ok(true),
                Err(e) => return Err(halt(e)),
            }
        }
        Ok(false)
    }
}

fn step_error(h: Halt) -> StepError {
    match h {
        Halt::Stopped => StepError::Stopped,
        Halt::Abort(s) => StepError::Harness(s),
    }
}

fn halt(e: StepError) -> Halt {
    match e {
        StepError::Stopped => Halt::Stopped,
        StepError::Harness(s) | StepError::Unstable { reason: s, .. } => Halt::Abort(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp_json(cp: &Checkpoint) -> String {
        serde_json::to_string(cp).unwrap()
    }

    fn running() -> Checkpoint {
        load_checkpoint(None).0
    }

    #[test]
    fn legacy_checkpoint_is_fully_discarded() {
        let raw = r#"{"engine_version":8,"in_progress":false,"phase":"binary","testing_ccd":0,"testing_core":0,"testing_mv":-20,"safe_mv":-20,"cores":[]}"#;
        let (cp, crash, info) = load_checkpoint(Some(raw));
        assert!(cp.searches.iter().all(|s| !s.started()));
        assert_eq!(cp.cores.len(), CORE_COUNT);
        // 作废不是死机，不能触发「跳过恢复日常降压」
        assert!(crash.is_none() && info.is_some());
    }

    #[test]
    fn crash_during_probe_counts_as_failure_once() {
        let mut cp = running();
        cp.searches[3].passed(-10, Depth::Quick);
        cp.probing = Some(Probing { idx: 3, mv: -15, depth: Depth::Quick });
        let (cp, crash, _) = load_checkpoint(Some(&cp_json(&cp)));
        assert!(crash.unwrap().contains("CCD0·C3"));
        assert_eq!(cp.searches[3].fail, Some(-15));
        let (_, crash, _) = load_checkpoint(Some(&cp_json(&cp)));
        assert!(crash.is_none());
    }

    #[test]
    fn crash_during_verify_backs_off_every_core() {
        let mut cp = running();
        cp.verifying = true;
        cp.cores[0].best_mv = -20;
        cp.cores[1].best_mv = -1;
        let (cp, crash, _) = load_checkpoint(Some(&cp_json(&cp)));
        assert!(crash.is_some());
        assert_eq!((cp.cores[0].best_mv, cp.cores[1].best_mv, cp.cores[2].best_mv), (-18, 0, 0));
    }

    #[test]
    fn durable_checkpoint_round_trips() {
        let path = std::env::temp_dir().join(format!("dz_cp_test_{}.json", std::process::id()));
        write_durable(&path, &running()).unwrap();
        write_durable(&path, &running()).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let (cp, crash, info) = load_checkpoint(Some(&raw));
        assert_eq!(cp.engine_version, ENGINE_VERSION);
        assert!(crash.is_none() && info.is_none());
    }

    #[test]
    fn margin_never_recommends_positive() {
        assert_eq!(recommend_mv(-30, 5), -25);
        assert_eq!(recommend_mv(-3, 5), 0);
        assert_eq!(recommend_mv(0, 5), 0);
        assert_eq!(recommend_mv(-18, 0), -18);
    }
}
