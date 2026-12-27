//! y-cruncher 压测执行器：绑核、实测频率、WHEA 巡检、解析报错核心。
//!
//! 稳定标准为 VT3 + BKT + FPU 三项全部通过。FPU 用 y-cruncher 的浮点测试
//! （SFTv4 / FFTv4），会校验计算结果，不只看有没有死机。
//! 不用 BBP：它单次计算太长且不能中断，会吃光时间让后面的测试项跑不到。

use dz_hal::telemetry::CoreClock;
use std::ffi::OsStr;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{s, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
use windows::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};

const CREATE_NO_WINDOW: u32 = 0x08_00_00_00;
pub const CORE_COUNT: usize = 16;

pub struct YCruncherBins {
    pub dir: PathBuf,
    pub sse_exe: PathBuf,
    pub zen2_exe: PathBuf,
    pub zen4_exe: PathBuf,
}

#[derive(Clone, Debug)]
pub struct CorePin {
    pub logical: Vec<usize>,
}

pub fn find_ycruncher_bins() -> Option<YCruncherBins> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets").join("y-cruncher").join("Binaries"));
            candidates.push(
                dir.join("..")
                    .join("..")
                    .join("assets")
                    .join("y-cruncher")
                    .join("Binaries"),
            );
        }
    }
    candidates.push(PathBuf::from("assets").join("y-cruncher").join("Binaries"));

    for dir in candidates {
        let sse = dir.join("05-A64 ~ Kasumi.exe");
        let zen2 = dir.join("19-ZN2 ~ Kagari.exe");
        let zen4 = dir.join("22-ZN4 ~ Kizuna.exe");
        if sse.is_file() && zen2.is_file() && zen4.is_file() {
            return Some(YCruncherBins {
                dir,
                sse_exe: sse,
                zen2_exe: zen2,
                zen4_exe: zen4,
            });
        }
    }
    None
}

pub fn discover_core_pins() -> Vec<CorePin> {
    let mut pins = read_os_core_pins().unwrap_or_default();
    pins.sort_by_key(|p| p.logical.first().copied().unwrap_or(usize::MAX));
    if pins.len() < CORE_COUNT {
        pins = (0..CORE_COUNT)
            .map(|i| CorePin {
                logical: vec![i * 2, i * 2 + 1],
            })
            .collect();
    }
    pins.truncate(CORE_COUNT);
    pins
}

fn read_os_core_pins() -> Option<Vec<CorePin>> {
    unsafe {
        let mut len = 0u32;
        let _ = GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(buf.as_mut_ptr() as *mut _),
            &mut len,
        )
        .ok()?;

        let mut pins = Vec::new();
        let mut offset = 0usize;
        while offset + 8 <= buf.len() {
            let size = u32::from_le_bytes(buf[offset + 4..offset + 8].try_into().ok()?) as usize;
            if size < 8 || offset + size > buf.len() {
                break;
            }
            // SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX:
            // Relationship(4) Size(4) then PROCESSOR_RELATIONSHIP.
            // PROCESSOR_RELATIONSHIP: Flags(1) EfficiencyClass(1) Reserved(20) GroupCount(2) GroupMask.
            let rel = i32::from_le_bytes(buf[offset..offset + 4].try_into().ok()?);
            if rel == 0 {
                let group_count_off = offset + 8 + 22;
                if group_count_off + 2 <= offset + size {
                    let group_count =
                        u16::from_le_bytes(buf[group_count_off..group_count_off + 2].try_into().ok()?);
                    let mut logical = Vec::new();
                    let mut mask_off = group_count_off + 2;
                    for _ in 0..group_count {
                        if mask_off + 16 > offset + size {
                            break;
                        }
                        let mask = u64::from_le_bytes(buf[mask_off..mask_off + 8].try_into().ok()?);
                        let group =
                            u16::from_le_bytes(buf[mask_off + 8..mask_off + 10].try_into().ok()?);
                        for bit in 0..64u32 {
                            if mask & (1u64 << bit) != 0 {
                                logical.push(group as usize * 64 + bit as usize);
                            }
                        }
                        mask_off += 16;
                    }
                    if !logical.is_empty() {
                        pins.push(CorePin { logical });
                    }
                }
            }
            offset += size;
        }
        if pins.is_empty() {
            None
        } else {
            Some(pins)
        }
    }
}

#[derive(Debug)]
pub enum StepError {
    /// 核心不稳：计算出错、WHEA 报错或卡死。cores 为报错里点名的逻辑处理器
    Unstable { reason: String, logical: Vec<usize> },
    /// 测试器自身问题，不能算核心不稳
    Harness(String),
    Stopped,
}

impl StepError {
    fn unstable(reason: impl Into<String>) -> Self {
        Self::Unstable { reason: reason.into(), logical: Vec::new() }
    }
}

/// 测试负载。SSE 版单线程最容易冲高频；VT3 / AVX-512 压满供电
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    Bkt,
    Vt3Avx2,
    Vt3Avx512,
    FpuSse,
    FpuAvx512,
    /// 仅综合验证用：VT3 与 FPU 轮流
    MixedAvx512,
}

impl Load {
    fn tests(self) -> &'static [&'static str] {
        match self {
            Self::Bkt => &["BKT"],
            Self::Vt3Avx2 | Self::Vt3Avx512 => &["VT3"],
            Self::FpuSse | Self::FpuAvx512 => &["SFTv4", "FFTv4"],
            Self::MixedAvx512 => &["VT3", "SFTv4", "FFTv4"],
        }
    }

    fn exe(self, bins: &YCruncherBins) -> &Path {
        match self {
            Self::Bkt | Self::FpuSse => &bins.sse_exe,
            Self::Vt3Avx2 => &bins.zen2_exe,
            Self::Vt3Avx512 | Self::FpuAvx512 | Self::MixedAvx512 => &bins.zen4_exe,
        }
    }

    /// 单核测试时是否只用一个线程（更容易冲到高频）
    pub fn single_thread(self) -> bool {
        matches!(self, Self::Bkt | Self::FpuSse)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bkt => "BKT 高睿频",
            Self::Vt3Avx2 => "VT3 AVX2",
            Self::Vt3Avx512 => "VT3 AVX-512",
            Self::FpuSse => "FPU 单线程",
            Self::FpuAvx512 => "FPU AVX-512",
            Self::MixedAvx512 => "VT3 + FPU",
        }
    }
}

/// 把约 `sec` 秒平均分给各测试项，单项 5–20 秒，返回 (单项秒数, 一轮秒数, 轮数)。
/// y-cruncher 总会跑完整轮，所以按整轮安排才不会超时。
pub fn schedule(tests: usize, sec: u64) -> (u64, u64, u64) {
    let tests = tests.max(1) as u64;
    let per_test = (sec / tests).clamp(5, 20);
    let round = per_test * tests;
    (per_test, round, (sec / round).max(1))
}

/// 运行一段负载，返回被测首个逻辑处理器的频率中位数（MHz，读不到时为 None）
pub fn run_load(
    bins: &YCruncherBins,
    load: Load,
    logical: &[usize],
    sec: u64,
    since_ms: u64,
    stop: &AtomicBool,
    on_tick: &mut dyn FnMut(f64, Option<u32>),
) -> Result<Option<u32>, StepError> {
    let (per_test, round, rounds) = schedule(load.tests().len(), sec);
    let mut mhz = Vec::new();
    for i in 0..rounds {
        let base = i as f64 / rounds as f64;
        run_round(bins, load, logical, per_test, round, since_ms, stop, &mut mhz, &mut |f, now| {
            on_tick(base + f / rounds as f64, now)
        })?;
        // 停一下让频率掉下去再拉起来，瞬态切换最容易暴露电压不足；同时等 WHEA 落盘
        std::thread::sleep(Duration::from_millis(1500));
        check_whea(since_ms)?;
    }
    Ok(median(&mut mhz))
}

fn median(v: &mut [u32]) -> Option<u32> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    Some(v[v.len() / 2])
}

fn check_whea(since_ms: u64) -> Result<(), StepError> {
    match whea_count_since(since_ms) {
        Ok(0) => Ok(()),
        Ok(n) => Err(StepError::unstable(format!("捕获 {n} 条 WHEA 硬件报错"))),
        Err(e) => Err(StepError::Harness(format!("WHEA 巡检失败：{e}"))),
    }
}

fn write_config(path: &Path, logical: &[usize], load: Load, per_test: u64, total: u64) -> Result<(), String> {
    let list = |items: Vec<String>| items.iter().map(|i| format!("            {i}")).collect::<Vec<_>>().join("\n");
    let cores = list(logical.iter().map(|c| c.to_string()).collect());
    let tests = list(load.tests().iter().map(|t| format!("\"{t}\"")).collect());
    let memory: u64 = if logical.len() > 2 { 1024 } else { 256 } * 1024 * 1024;
    let content = format!(
        "{{\n    Action : \"StressTest\"\n    StressTest : {{\n        AllocateLocally : \"true\"\n        LogicalCores : [\n{cores}\n        ]\n        TotalMemory : {memory}\n        SecondsPerTest : {per_test}\n        SecondsTotal : {total}\n        StopOnError : \"true\"\n        Tests : [\n{tests}\n        ]\n    }}\n}}\n"
    );
    std::fs::write(path, content).map_err(|e| format!("写入 y-cruncher 配置失败: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn run_round(
    bins: &YCruncherBins,
    load: Load,
    logical: &[usize],
    per_test: u64,
    total: u64,
    since_ms: u64,
    stop: &AtomicBool,
    mhz: &mut Vec<u32>,
    on_tick: &mut dyn FnMut(f64, Option<u32>),
) -> Result<(), StepError> {
    let cfg = std::env::temp_dir().join(format!("dz_yc_{}.cfg", std::process::id()));
    write_config(&cfg, logical, load, per_test, total).map_err(StepError::Harness)?;
    let mut child = Command::new(load.exe(bins))
        .current_dir(&bins.dir)
        .args(["skip-warnings", "pause:0", "config", &cfg.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| StepError::Harness(format!("启动 y-cruncher 失败: {e}")))?;
    let mut pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let clock = logical.first().and_then(|&l| CoreClock::open(l));
    let started = Instant::now();
    let mut last_poll = Instant::now();
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Err(StepError::Stopped);
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(e) => break Err(StepError::Harness(format!("等待 y-cruncher 异常: {e}"))),
        }
        let elapsed = started.elapsed();
        if elapsed > Duration::from_secs(total + 60) {
            break Err(StepError::unstable("y-cruncher 超时未结束（疑似核心卡死）"));
        }
        if last_poll.elapsed() >= Duration::from_secs(1) {
            last_poll = Instant::now();
            let now = clock.as_ref().and_then(|c| c.sample_mhz());
            // 头 2 秒在分配内存，频率不算数
            if elapsed >= Duration::from_secs(3) && elapsed < Duration::from_secs(total) {
                mhz.extend(now);
            }
            on_tick((elapsed.as_secs_f64() / total as f64).min(1.0), now);
            if let Err(e) = check_whea(since_ms) {
                break Err(e);
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let output = reader.join().unwrap_or_default();
    let _ = std::fs::remove_file(&cfg);
    let status = result?;
    judge_output(&output, load.tests(), status.code())
}

/// 逐项核对 y-cruncher 输出：每个测试项都必须明确 Passed
fn judge_output(output: &str, tests: &[&str], exit: Option<i32>) -> Result<(), StepError> {
    let lower = strip_ansi(output).to_lowercase();
    if !lower.contains("iteration:") {
        return Err(StepError::Harness("y-cruncher 没有进入压测，本次不记为核心不稳".into()));
    }
    const MARKERS: [&str; 8] = [
        "error(s) encountered",
        "error encountered",
        "errors encountered",
        "coefficient is too large",
        "verification failed",
        "hardware error",
        "exception encountered",
        ": failed",
    ];
    if let Some(m) = MARKERS.iter().find(|m| lower.contains(**m)) {
        return Err(StepError::Unstable {
            reason: format!("y-cruncher 校验出错（{}）", m.trim_start_matches(": ")),
            logical: named_logical_cores(&lower),
        });
    }
    if exit != Some(0) {
        return Err(StepError::unstable(format!("y-cruncher 异常退出（code={}）", exit.unwrap_or(-1))));
    }
    for t in tests {
        if !lower.contains(&format!("running {}: passed", t.to_lowercase())) {
            return Err(StepError::Harness(format!("y-cruncher 没有给出 {t} 的通过记录，本次不计")));
        }
    }
    Ok(())
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        for c in chars.by_ref() {
            if c.is_ascii_alphabetic() {
                break;
            }
        }
    }
    out
}

/// 从报错行里取 "logical core 6" 形式的编号；没有点名时返回空
fn named_logical_cores(lower: &str) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for line in lower.lines().filter(|l| l.contains("error") || l.contains("fail")) {
        for part in line.split("logical core").skip(1) {
            let rest = part.trim_start_matches(|c: char| !c.is_ascii_digit() && c != '\n');
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = digits.parse() {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
    }
    out
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn whea_system_time(since_ms: u64) -> String {
    let secs = since_ms / 1000;
    let millis = since_ms % 1000;
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}0000Z",
        y,
        mo,
        d,
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60,
        millis
    )
}

fn whea_count_since(since_ms: u64) -> Result<u32, String> {
    type EvtHandle = isize;
    type EvtQueryFn = unsafe extern "system" fn(EvtHandle, PCWSTR, PCWSTR, u32) -> EvtHandle;
    type EvtNextFn =
        unsafe extern "system" fn(EvtHandle, u32, *mut EvtHandle, u32, u32, *mut u32) -> i32;
    type EvtCloseFn = unsafe extern "system" fn(EvtHandle) -> i32;
    const EVT_QUERY_CHANNEL_PATH: u32 = 0x1;

    let channel_w: Vec<u16> = OsStr::new("System")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let xpath = format!(
        "*[System[Provider[@Name='Microsoft-Windows-WHEA-Logger'] and (EventID=18 or EventID=19) and TimeCreated[@SystemTime >= '{}']]]",
        whea_system_time(since_ms)
    );
    let xpath_w: Vec<u16> = OsStr::new(&xpath)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let module: HMODULE = LoadLibraryA(s!("wevtapi.dll")).map_err(|e| format!("加载 wevtapi 失败: {e}"))?;
        let p_query = GetProcAddress(module, s!("EvtQuery")).ok_or_else(|| "找不到 EvtQuery".to_string())?;
        let p_next = GetProcAddress(module, s!("EvtNext")).ok_or_else(|| "找不到 EvtNext".to_string())?;
        let p_close = GetProcAddress(module, s!("EvtClose")).ok_or_else(|| "找不到 EvtClose".to_string())?;
        let evt_query: EvtQueryFn = std::mem::transmute(p_query);
        let evt_next: EvtNextFn = std::mem::transmute(p_next);
        let evt_close: EvtCloseFn = std::mem::transmute(p_close);

        let h_query = evt_query(
            0,
            PCWSTR(channel_w.as_ptr()),
            PCWSTR(xpath_w.as_ptr()),
            EVT_QUERY_CHANNEL_PATH,
        );
        if h_query == 0 {
            let _ = FreeLibrary(module);
            return Err("EvtQuery 失败".into());
        }

        let mut total = 0u32;
        let mut batch = [0isize; 16];
        let mut returned = 0u32;
        while evt_next(h_query, batch.len() as u32, batch.as_mut_ptr(), 500, 0, &mut returned) != 0
            && returned > 0
        {
            total += returned;
            for &h in &batch[..returned as usize] {
                let _ = evt_close(h);
            }
            if total > 1000 {
                break;
            }
        }
        let _ = evt_close(h_query);
        let _ = FreeLibrary(module);
        Ok(total)
    }
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = "Stop on Error: Enabled\nIteration: 0  Total Elapsed Time: 0.5 seconds\nRunning BBP: \u{1b}[1;32mPassed\u{1b}[0m  Test Speed\nRunning SFTv4: Passed\n";

    #[test]
    fn requires_every_test_to_pass() {
        assert!(judge_output(OK, &["BBP", "SFTv4"], Some(0)).is_ok());
        assert!(matches!(judge_output(OK, &["BBP", "VT3"], Some(0)), Err(StepError::Harness(_))));
        assert!(matches!(judge_output("Invalid Parameter", &["BBP"], Some(0)), Err(StepError::Harness(_))));
    }

    #[test]
    fn failure_is_instability_and_names_the_core() {
        let out = "Iteration: 0\nRunning VT3: Failed\nError(s) encountered on logical core 6.\n";
        match judge_output(out, &["VT3"], Some(1)) {
            Err(StepError::Unstable { logical, .. }) => assert_eq!(logical, vec![6]),
            other => panic!("{other:?}"),
        }
        assert!(matches!(judge_output(OK, &["BBP"], Some(-1073741795)), Err(StepError::Unstable { .. })));
    }

    #[test]
    fn schedule_fits_whole_rounds() {
        assert_eq!(schedule(1, 120), (20, 20, 6));
        assert_eq!(schedule(3, 60), (20, 60, 1));
        assert_eq!(schedule(2, 15), (7, 14, 1));
        assert_eq!(schedule(4, 180), (20, 80, 2));
    }

    #[test]
    fn whea_time_uses_unix_epoch() {
        assert_eq!(whea_system_time(1_798_027_200_000), "2026-12-23T12:00:00.0000000Z");
        assert_eq!(whea_system_time(1_709_251_198_000), "2024-02-29T23:59:58.0000000Z");
    }

    #[test]
    fn os_topology_maps_sixteen_physical_cores() {
        let pins = discover_core_pins();
        assert_eq!(pins.len(), 16);
        assert!(pins.iter().all(|p| !p.logical.is_empty()));
        let mut seen = std::collections::HashSet::new();
        for logical in pins.iter().flat_map(|p| &p.logical) {
            assert!(seen.insert(*logical), "logical processor {logical} mapped twice");
        }
    }

    #[test]
    fn whea_query_accepts_recent_window() {
        let since = now_unix_ms().saturating_sub(30 * 24 * 3600 * 1000);
        whea_count_since(since).expect("WHEA query should succeed");
        let future = now_unix_ms().saturating_add(60_000);
        assert_eq!(whea_count_since(future).expect("future window query"), 0);
    }

    /// 实跑一段 BKT，确认配置、输出解析和频率采样都通（不改电压）
    #[test]
    #[ignore]
    fn live_bkt() {
        let bins = find_ycruncher_bins().expect("y-cruncher");
        for load in [Load::Bkt, Load::Vt3Avx2, Load::Vt3Avx512, Load::FpuSse, Load::FpuAvx512, Load::MixedAvx512] {
            let mhz = run_load(&bins, load, &[0], 5, now_unix_ms(), &AtomicBool::new(false), &mut |_, _| {});
            println!("{load:?}: {mhz:?}");
            assert!(mhz.unwrap().is_some());
        }
    }
}
