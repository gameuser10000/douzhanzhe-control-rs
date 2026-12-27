//! 原生 Win32 遥测采样（`GetSystemTimes` / `GlobalMemoryStatusEx` / `GetDiskFreeSpaceExW` / `pdh.dll`），
//! 彻底零子进程、零 PowerShell/CIM 开销。
//!
//! CPU 真实睿频频率与任务管理器完全同源：
//! `base_mhz (CallNtPowerInformation.max_mhz) × (% Processor Performance / 100.0)`（via `pdh.dll`）。

use std::ffi::c_void;
use std::sync::Mutex;
use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::{FILETIME, FreeLibrary, HMODULE};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
use windows::Win32::System::Power::{CallNtPowerInformation, ProcessorInformation};
use windows::Win32::System::SystemInformation::{
    GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::Win32::System::Threading::GetSystemTimes;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ProcessorPowerInformation {
    number: u32,
    max_mhz: u32,
    current_mhz: u32,
    mhz_limit: u32,
    max_idle_state: u32,
    current_idle_state: u32,
}

// PDH 原生 C ABI（直接动态加载系统自带 pdh.dll）
type PdhHQuery = *mut c_void;
type PdhHCounter = *mut c_void;
const PDH_FMT_DOUBLE: u32 = 0x0000_0200;

#[repr(C)]
union PdhFmtValueUnion {
    long_value: i32,
    double_value: f64,
}

#[repr(C)]
struct PdhFmtCounterValue {
    c_status: u32,
    value: PdhFmtValueUnion,
}

type PdhOpenQueryWFn = unsafe extern "system" fn(PCWSTR, usize, *mut PdhHQuery) -> i32;
type PdhAddEnglishCounterWFn =
    unsafe extern "system" fn(PdhHQuery, PCWSTR, usize, *mut PdhHCounter) -> i32;
type PdhCollectQueryDataFn = unsafe extern "system" fn(PdhHQuery) -> i32;
type PdhGetFormattedCounterValueFn =
    unsafe extern "system" fn(PdhHCounter, u32, *mut u32, *mut PdhFmtCounterValue) -> i32;
type PdhCloseQueryFn = unsafe extern "system" fn(PdhHQuery) -> i32;

struct PdhBoostSampler {
    module: HMODULE,
    query: PdhHQuery,
    counter: PdhHCounter,
    collect: PdhCollectQueryDataFn,
    get_val: PdhGetFormattedCounterValueFn,
    close: Option<PdhCloseQueryFn>,
    base_mhz: u32,
}

unsafe impl Send for PdhBoostSampler {}
unsafe impl Sync for PdhBoostSampler {}

impl PdhBoostSampler {
    fn open(base_mhz: u32, instance: &str) -> Option<Self> {
        unsafe {
            let module = LoadLibraryA(s!("pdh.dll")).ok()?;
            let open_query: PdhOpenQueryWFn =
                std::mem::transmute(GetProcAddress(module, s!("PdhOpenQueryW"))?);
            let add_counter: PdhAddEnglishCounterWFn =
                std::mem::transmute(GetProcAddress(module, s!("PdhAddEnglishCounterW"))?);
            let collect: PdhCollectQueryDataFn =
                std::mem::transmute(GetProcAddress(module, s!("PdhCollectQueryData"))?);
            let get_val: PdhGetFormattedCounterValueFn =
                std::mem::transmute(GetProcAddress(module, s!("PdhGetFormattedCounterValue"))?);
            let close = GetProcAddress(module, s!("PdhCloseQuery"))
                .map(|p| std::mem::transmute::<_, PdhCloseQueryFn>(p));

            let mut query: PdhHQuery = std::ptr::null_mut();
            if open_query(PCWSTR::null(), 0, &mut query) != 0 || query.is_null() {
                let _ = FreeLibrary(module);
                return None;
            }

            let mut counter: PdhHCounter = std::ptr::null_mut();
            let path = windows::core::HSTRING::from(format!(
                r"\Processor Information({instance})\% Processor Performance"
            ));
            if add_counter(query, PCWSTR(path.as_ptr()), 0, &mut counter) != 0 || counter.is_null() {
                if let Some(c) = close {
                    let _ = c(query);
                }
                let _ = FreeLibrary(module);
                return None;
            }

            // 预热第一帧，使后续采集立即有差分值
            let _ = collect(query);

            Some(Self {
                module,
                query,
                counter,
                collect,
                get_val,
                close,
                base_mhz,
            })
        }
    }

    fn sample_mhz(&self) -> Option<u32> {
        unsafe {
            if (self.collect)(self.query) != 0 {
                return None;
            }
            let mut val = PdhFmtCounterValue {
                c_status: 0,
                value: PdhFmtValueUnion { double_value: 0.0 },
            };
            if (self.get_val)(self.counter, PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut val) != 0 {
                return None;
            }
            let pct = val.value.double_value;
            if pct.is_finite() && pct > 1.0 && pct < 500.0 {
                Some(((self.base_mhz as f64) * (pct / 100.0)).round() as u32)
            } else {
                None
            }
        }
    }
}

impl Drop for PdhBoostSampler {
    fn drop(&mut self) {
        unsafe {
            if let Some(c) = self.close {
                let _ = c(self.query);
            }
            let _ = FreeLibrary(self.module);
        }
    }
}

/// 单个逻辑处理器的实际频率采样（取两次采样之间的平均值）
pub struct CoreClock(PdhBoostSampler);

impl CoreClock {
    pub fn open(logical: usize) -> Option<Self> {
        let instance = format!("{},{}", logical / 64, logical % 64);
        PdhBoostSampler::open(query_base_mhz().max(1000), &instance).map(Self)
    }

    pub fn sample_mhz(&self) -> Option<u32> {
        self.0.sample_mhz()
    }
}

#[derive(Default)]
struct CpuTimesPrev {
    idle: u64,
    kernel: u64,
    user: u64,
    initialized: bool,
}

pub struct NativeTelemetrySampler {
    prev_cpu: Mutex<CpuTimesPrev>,
    pdh: Mutex<Option<PdhBoostSampler>>,
}

impl NativeTelemetrySampler {
    pub fn new() -> Self {
        let base_mhz = query_base_mhz().max(1000);
        let pdh = PdhBoostSampler::open(base_mhz, "_Total");
        Self {
            prev_cpu: Mutex::new(CpuTimesPrev::default()),
            pdh: Mutex::new(pdh),
        }
    }

    pub fn sample_cpu_usage_pct(&self) -> u8 {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();

        unsafe {
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_err() {
                return 0;
            }
        }

        let i = ft_to_u64(idle);
        let k = ft_to_u64(kernel);
        let u = ft_to_u64(user);

        let mut prev = self.prev_cpu.lock().unwrap();
        if !prev.initialized {
            *prev = CpuTimesPrev { idle: i, kernel: k, user: u, initialized: true };
            return 0;
        }

        let di = i.saturating_sub(prev.idle);
        let dk = k.saturating_sub(prev.kernel);
        let du = u.saturating_sub(prev.user);
        *prev = CpuTimesPrev { idle: i, kernel: k, user: u, initialized: true };

        let total = dk.saturating_add(du);
        if total == 0 {
            return 0;
        }
        let busy = total.saturating_sub(di);
        ((busy * 100) / total).min(100) as u8
    }

    pub fn sample_memory_mb(&self) -> (u32, u32) {
        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe {
            if GlobalMemoryStatusEx(&mut mem).is_ok() {
                let total_mb = (mem.ullTotalPhys / (1024 * 1024)) as u32;
                let avail_mb = (mem.ullAvailPhys / (1024 * 1024)) as u32;
                return (total_mb.saturating_sub(avail_mb), total_mb);
            }
        }
        (0, 0)
    }

    pub fn sample_system_disk_gb(&self) -> (u8, u32, u32) {
        let mut free_avail = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        unsafe {
            if GetDiskFreeSpaceExW(
                w!("C:\\"),
                Some(&mut free_avail),
                Some(&mut total),
                Some(&mut total_free),
            )
            .is_ok()
                && total > 0
            {
                let total_gb = (total / (1024 * 1024 * 1024)) as u32;
                let free_gb = (total_free / (1024 * 1024 * 1024)) as u32;
                let used_pct = (((total.saturating_sub(total_free)) * 100) / total).min(100) as u8;
                return (used_pct, free_gb, total_gb);
            }
        }
        (0, 0, 0)
    }

    pub fn sample_cpu_freq_mhz(&self) -> u32 {
        if let Some(pdh) = self.pdh.lock().unwrap().as_ref() {
            if let Some(mhz) = pdh.sample_mhz() {
                return mhz;
            }
        }
        query_base_mhz()
    }
}

impl Default for NativeTelemetrySampler {
    fn default() -> Self {
        Self::new()
    }
}

fn query_base_mhz() -> u32 {
    unsafe {
        let mut si = SYSTEM_INFO::default();
        GetSystemInfo(&mut si);
        let n = (si.dwNumberOfProcessors as usize).clamp(1, 128);
        let mut buf = vec![ProcessorPowerInformation::default(); n];
        let status = CallNtPowerInformation(
            ProcessorInformation,
            None,
            0,
            Some(buf.as_mut_ptr() as *mut _),
            (buf.len() * std::mem::size_of::<ProcessorPowerInformation>()) as u32,
        );
        if status.0 == 0 {
            return buf.first().map(|x| x.max_mhz).unwrap_or(0);
        }
    }
    0
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}
