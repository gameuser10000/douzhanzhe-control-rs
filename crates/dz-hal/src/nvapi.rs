//! 原生 NVIDIA NVAPI (`nvapi64.dll`) + NVML (`nvml.dll`) 双引擎控制层，
//! 彻底零 `nvidia-smi.exe` 子进程，RTX 5060 Laptop (Blackwell) 全 4 项实机校准：
//! - 实时遥测（温度/占用/功耗/频率/显存/型号）：`nvml.dll`
//! - 核心锁频 & 显存锁频：`nvmlDeviceSetGpuLockedClocks` / `nvmlDeviceSetMemoryLockedClocks`
//! - 核心频率偏移 (`-300 ~ +300 MHz`)：`nvapi64.dll` `GPU_SetPStates20` (V1 / 7316 bytes)
//! - GPU 温度上限 (`65 ~ 95 °C`)：`nvapi64.dll` `GPU_SetThermalPoliciesStatus` (V1 / 40 bytes)

use dz_protocol::GpuOcConfig;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use windows::core::s;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};

// ============================================================================
// NVAPI 原生 C ABI (Blackwell 校准版)
// ============================================================================

const NVAPI_INITIALIZE: u32 = 0x0150E828;
const NVAPI_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC921F;
const NVAPI_GPU_SET_PSTATES20: u32 = 0x0F4DAE6B;
const NVAPI_GPU_GET_THERMAL_STATUS: u32 = 0xE9C425A1;
const NVAPI_GPU_SET_THERMAL_STATUS: u32 = 0x34C0B13D;

type NvApiQueryInterfaceFn = unsafe extern "C" fn(u32) -> *const c_void;
type NvApiInitFn = unsafe extern "C" fn() -> c_int;
type NvApiEnumPhysicalGpusFn = unsafe extern "C" fn(*mut *mut c_void, *mut c_int) -> c_int;
type NvApiSetPStates20Fn = unsafe extern "C" fn(*mut c_void, *const u8) -> c_int;
type NvApiThermalStatusFn = unsafe extern "C" fn(*mut c_void, *mut NvGpuThermalStatus) -> c_int;

#[repr(C)]
struct NvGpuThermalStatus {
    version: u32,
    count: u32,
    raw: [u32; 8], // 总大小 40 bytes
}

impl NvGpuThermalStatus {
    fn new() -> Self {
        Self {
            version: (1u32 << 16) | 40u32,
            count: 0,
            raw: [0; 8],
        }
    }
}

struct NvApiSession {
    module: HMODULE,
    gpu_handle: *mut c_void,
    set_pstates20: Option<NvApiSetPStates20Fn>,
    get_thermal_status: Option<NvApiThermalStatusFn>,
    set_thermal_status: Option<NvApiThermalStatusFn>,
}

unsafe impl Send for NvApiSession {}
unsafe impl Sync for NvApiSession {}

impl NvApiSession {
    fn load() -> Option<Self> {
        unsafe {
            let module = LoadLibraryA(s!("nvapi64.dll")).ok()?;
            let qi: NvApiQueryInterfaceFn =
                std::mem::transmute(GetProcAddress(module, s!("nvapi_QueryInterface"))?);

            let init_ptr = qi(NVAPI_INITIALIZE);
            let enum_ptr = qi(NVAPI_ENUM_PHYSICAL_GPUS);
            if init_ptr.is_null() || enum_ptr.is_null() {
                let _ = FreeLibrary(module);
                return None;
            }

            let init_fn: NvApiInitFn = std::mem::transmute(init_ptr);
            if init_fn() != 0 {
                let _ = FreeLibrary(module);
                return None;
            }

            let enum_fn: NvApiEnumPhysicalGpusFn = std::mem::transmute(enum_ptr);
            let mut handles: [*mut c_void; 64] = [std::ptr::null_mut(); 64];
            let mut count: c_int = 0;
            if enum_fn(handles.as_mut_ptr(), &mut count) != 0 || count <= 0 || handles[0].is_null() {
                let _ = FreeLibrary(module);
                return None;
            }

            let set_pstates20 = {
                let p = qi(NVAPI_GPU_SET_PSTATES20);
                if p.is_null() { None } else { Some(std::mem::transmute::<_, NvApiSetPStates20Fn>(p)) }
            };
            let get_thermal_status = {
                let p = qi(NVAPI_GPU_GET_THERMAL_STATUS);
                if p.is_null() { None } else { Some(std::mem::transmute::<_, NvApiThermalStatusFn>(p)) }
            };
            let set_thermal_status = {
                let p = qi(NVAPI_GPU_SET_THERMAL_STATUS);
                if p.is_null() { None } else { Some(std::mem::transmute::<_, NvApiThermalStatusFn>(p)) }
            };

            tracing::info!("NVAPI (nvapi64.dll) 初始化成功: gpu_count={}", count);
            Some(Self {
                module,
                gpu_handle: handles[0],
                set_pstates20,
                get_thermal_status,
                set_thermal_status,
            })
        }
    }

    /// 通过 NVAPI `GPU_SetPStates20` (V1 / 7316 bytes) 设置 P0 核心/显存频率偏移 (MHz)
    fn set_p0_offset(&self, core_mhz: i32, mem_mhz: i32) -> Result<(), String> {
        let Some(set_ps) = self.set_pstates20 else {
            return Err("NVAPI GPU_SetPStates20 不可用".into());
        };
        const STRUCT_SIZE: usize = 7316;
        const CLK_ENTRY: usize = 44;
        let mut buf = vec![0u8; STRUCT_SIZE];

        let put_u32 = |b: &mut [u8], off: usize, v: u32| {
            b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        let put_i32 = |b: &mut [u8], off: usize, v: i32| {
            b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };

        // Header (20 bytes)
        put_u32(&mut buf, 0, (1u32 << 16) | (STRUCT_SIZE as u32));
        put_u32(&mut buf, 4, 0); // flags
        put_u32(&mut buf, 8, 1); // state_count = 1
        put_u32(&mut buf, 12, 2); // clock_count = 2
        put_u32(&mut buf, 16, 0); // voltage_count = 0

        // P0 State (offset 20)
        put_u32(&mut buf, 20, 0); // state_id = P0
        put_u32(&mut buf, 24, 0); // flags

        // Clock[0]: Graphics (domain=0, offset 28)
        let clk0 = 28;
        put_u32(&mut buf, clk0, 0);
        put_i32(&mut buf, clk0 + 12, core_mhz * 1000);

        // Clock[1]: Memory (domain=4, offset 28 + 44)
        let clk1 = 28 + CLK_ENTRY;
        put_u32(&mut buf, clk1, 4);
        put_i32(&mut buf, clk1 + 12, mem_mhz * 1000);

        let rc = unsafe { set_ps(self.gpu_handle, buf.as_ptr()) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("NVAPI SetPStates20 ({core_mhz:+}MHz) 失败 (rc={rc})"))
        }
    }

    /// 通过 NVAPI `GPU_SetThermalPoliciesStatus` (V1 / 40 bytes) 设置 GPU 温度上限 (°C)
    fn set_thermal_limit(&self, temp_c: u32) -> Result<(), String> {
        let (Some(get_fn), Some(set_fn)) = (self.get_thermal_status, self.set_thermal_status) else {
            return Err("NVAPI ThermalPoliciesStatus 不可用".into());
        };
        let mut st = NvGpuThermalStatus::new();
        let rc_get = unsafe { get_fn(self.gpu_handle, &mut st) };
        if rc_get != 0 {
            return Err(format!("读取 GPU 温度墙失败 (nvapi rc={rc_get})"));
        }
        st.count = 1;
        st.raw[1] = temp_c.clamp(65, 95) * 256;
        let rc_set = unsafe { set_fn(self.gpu_handle, &mut st) };
        if rc_set == 0 {
            Ok(())
        } else {
            Err(format!("设置 GPU 温度限制 {temp_c}°C 失败 (nvapi rc={rc_set})"))
        }
    }
}

impl Drop for NvApiSession {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

// ============================================================================
// NVML 原生 C ABI (`nvml.dll`)
// ============================================================================

type NvmlReturn = c_uint;
type NvmlDevice = *mut c_void;
const NVML_SUCCESS: NvmlReturn = 0;

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
#[derive(Default)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

type NvmlInitV2Fn = unsafe extern "C" fn() -> NvmlReturn;
type NvmlShutdownFn = unsafe extern "C" fn() -> NvmlReturn;
type NvmlDeviceGetHandleByIndexV2Fn = unsafe extern "C" fn(c_uint, *mut NvmlDevice) -> NvmlReturn;
type NvmlDeviceGetNameFn = unsafe extern "C" fn(NvmlDevice, *mut c_char, c_uint) -> NvmlReturn;
type NvmlDeviceGetTemperatureFn = unsafe extern "C" fn(NvmlDevice, c_uint, *mut c_uint) -> NvmlReturn;
type NvmlDeviceGetUtilizationRatesFn =
    unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> NvmlReturn;
type NvmlDeviceGetPowerUsageFn = unsafe extern "C" fn(NvmlDevice, *mut c_uint) -> NvmlReturn;
type NvmlDeviceGetClockInfoFn = unsafe extern "C" fn(NvmlDevice, c_uint, *mut c_uint) -> NvmlReturn;
type NvmlDeviceGetMemoryInfoFn = unsafe extern "C" fn(NvmlDevice, *mut NvmlMemory) -> NvmlReturn;
type NvmlDeviceSetGpuLockedClocksFn = unsafe extern "C" fn(NvmlDevice, c_uint, c_uint) -> NvmlReturn;
type NvmlDeviceResetGpuLockedClocksFn = unsafe extern "C" fn(NvmlDevice) -> NvmlReturn;
type NvmlDeviceSetMemoryLockedClocksFn = unsafe extern "C" fn(NvmlDevice, c_uint, c_uint) -> NvmlReturn;
type NvmlDeviceResetMemoryLockedClocksFn = unsafe extern "C" fn(NvmlDevice) -> NvmlReturn;

#[derive(Debug, Default, Clone)]
pub struct GpuTelemetrySnapshot {
    pub temp_c: u8,
    pub usage_pct: u8,
    pub power_w: f32,
    pub freq_mhz: u32,
    pub vram_used_mb: u32,
    pub vram_total_mb: u32,
}

struct NvmlSession {
    module: HMODULE,
    device: NvmlDevice,
    name: String,
    shutdown: Option<NvmlShutdownFn>,
    get_temp: Option<NvmlDeviceGetTemperatureFn>,
    get_util: Option<NvmlDeviceGetUtilizationRatesFn>,
    get_power: Option<NvmlDeviceGetPowerUsageFn>,
    get_clock: Option<NvmlDeviceGetClockInfoFn>,
    get_mem: Option<NvmlDeviceGetMemoryInfoFn>,
    set_gpu_locked_clocks: Option<NvmlDeviceSetGpuLockedClocksFn>,
    reset_gpu_locked_clocks: Option<NvmlDeviceResetGpuLockedClocksFn>,
    set_mem_locked_clocks: Option<NvmlDeviceSetMemoryLockedClocksFn>,
    reset_mem_locked_clocks: Option<NvmlDeviceResetMemoryLockedClocksFn>,
}

unsafe impl Send for NvmlSession {}
unsafe impl Sync for NvmlSession {}

impl NvmlSession {
    fn load() -> Option<Self> {
        unsafe {
            let module = LoadLibraryA(s!("nvml.dll")).ok()?;
            let init_fn: NvmlInitV2Fn =
                std::mem::transmute(GetProcAddress(module, s!("nvmlInit_v2"))?);
            if init_fn() != NVML_SUCCESS {
                let _ = FreeLibrary(module);
                return None;
            }

            let get_handle: NvmlDeviceGetHandleByIndexV2Fn = std::mem::transmute(
                GetProcAddress(module, s!("nvmlDeviceGetHandleByIndex_v2"))?,
            );
            let mut device: NvmlDevice = std::ptr::null_mut();
            if get_handle(0, &mut device) != NVML_SUCCESS || device.is_null() {
                let _ = FreeLibrary(module);
                return None;
            }

            let mut name = "NVIDIA GeForce GPU".to_string();
            if let Some(p) = GetProcAddress(module, s!("nvmlDeviceGetName")) {
                let get_name: NvmlDeviceGetNameFn = std::mem::transmute(p);
                let mut buf = [0u8; 96];
                if get_name(device, buf.as_mut_ptr() as *mut c_char, buf.len() as c_uint)
                    == NVML_SUCCESS
                {
                    if let Ok(s) = CStr::from_ptr(buf.as_ptr() as *const c_char).to_str() {
                        if !s.is_empty() {
                            name = s.to_string();
                        }
                    }
                }
            }

            let shutdown = GetProcAddress(module, s!("nvmlShutdown"))
                .map(|p| std::mem::transmute::<_, NvmlShutdownFn>(p));
            let get_temp = GetProcAddress(module, s!("nvmlDeviceGetTemperature"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceGetTemperatureFn>(p));
            let get_util = GetProcAddress(module, s!("nvmlDeviceGetUtilizationRates"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceGetUtilizationRatesFn>(p));
            let get_power = GetProcAddress(module, s!("nvmlDeviceGetPowerUsage"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceGetPowerUsageFn>(p));
            let get_clock = GetProcAddress(module, s!("nvmlDeviceGetClockInfo"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceGetClockInfoFn>(p));
            let get_mem = GetProcAddress(module, s!("nvmlDeviceGetMemoryInfo"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceGetMemoryInfoFn>(p));
            let set_gpu_locked_clocks = GetProcAddress(module, s!("nvmlDeviceSetGpuLockedClocks"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceSetGpuLockedClocksFn>(p));
            let reset_gpu_locked_clocks = GetProcAddress(module, s!("nvmlDeviceResetGpuLockedClocks"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceResetGpuLockedClocksFn>(p));
            let set_mem_locked_clocks = GetProcAddress(module, s!("nvmlDeviceSetMemoryLockedClocks"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceSetMemoryLockedClocksFn>(p));
            let reset_mem_locked_clocks = GetProcAddress(module, s!("nvmlDeviceResetMemoryLockedClocks"))
                .map(|p| std::mem::transmute::<_, NvmlDeviceResetMemoryLockedClocksFn>(p));

            tracing::info!("NVML 加载成功: {}", name);
            Some(Self {
                module,
                device,
                name,
                shutdown,
                get_temp,
                get_util,
                get_power,
                get_clock,
                get_mem,
                set_gpu_locked_clocks,
                reset_gpu_locked_clocks,
                set_mem_locked_clocks,
                reset_mem_locked_clocks,
            })
        }
    }

    fn sample(&self) -> GpuTelemetrySnapshot {
        let mut snap = GpuTelemetrySnapshot::default();
        unsafe {
            if let Some(f) = self.get_temp {
                let mut t = 0u32;
                if f(self.device, 0, &mut t) == NVML_SUCCESS {
                    snap.temp_c = t.min(255) as u8;
                }
            }
            if let Some(f) = self.get_util {
                let mut u = NvmlUtilization::default();
                if f(self.device, &mut u) == NVML_SUCCESS {
                    snap.usage_pct = u.gpu.min(100) as u8;
                }
            }
            if let Some(f) = self.get_power {
                let mut mw = 0u32;
                if f(self.device, &mut mw) == NVML_SUCCESS {
                    snap.power_w = ((mw as f32) / 100.0).round() / 10.0;
                }
            }
            if let Some(f) = self.get_clock {
                let mut mhz = 0u32;
                if f(self.device, 0, &mut mhz) == NVML_SUCCESS {
                    snap.freq_mhz = mhz;
                }
            }
            if let Some(f) = self.get_mem {
                let mut m = NvmlMemory::default();
                if f(self.device, &mut m) == NVML_SUCCESS {
                    snap.vram_used_mb = (m.used / (1024 * 1024)) as u32;
                    snap.vram_total_mb = (m.total / (1024 * 1024)) as u32;
                }
            }
        }
        snap
    }
}

impl Drop for NvmlSession {
    fn drop(&mut self) {
        unsafe {
            if let Some(f) = self.shutdown {
                let _ = f();
            }
            let _ = FreeLibrary(self.module);
        }
    }
}

// ============================================================================
// 统一控制器出口
// ============================================================================

pub struct NvApiController {
    nvapi: Option<NvApiSession>,
    nvml: Option<NvmlSession>,
}

impl NvApiController {
    pub fn load() -> Self {
        let nvml = NvmlSession::load();
        let nvapi = NvApiSession::load();
        Self { nvapi, nvml }
    }

    pub fn is_ready(&self) -> bool {
        self.nvapi.is_some() || self.nvml.is_some()
    }

    pub fn gpu_name(&self) -> Option<&str> {
        self.nvml.as_ref().map(|n| n.name.as_str())
    }

    pub fn sample_telemetry(&self) -> Option<GpuTelemetrySnapshot> {
        self.nvml.as_ref().map(|n| n.sample())
    }

    pub fn apply_oc(&self, cfg: &GpuOcConfig) -> Result<(), String> {
        if !self.is_ready() {
            return Err("NVAPI / NVML 均不可用".into());
        }

        let mut errs = Vec::new();

        // 1. 核心锁频 (NVML)
        if let (Some(lock_mhz), Some(nvml)) = (cfg.core_lock_mhz, &self.nvml) {
            unsafe {
                if lock_mhz == 0 {
                    if let Some(f) = nvml.reset_gpu_locked_clocks {
                        let rc = f(nvml.device);
                        if rc != NVML_SUCCESS {
                            errs.push(format!("解除 GPU 锁频失败 (nvml rc={rc})"));
                        }
                    }
                } else if let Some(f) = nvml.set_gpu_locked_clocks {
                    let rc = f(nvml.device, 0, lock_mhz);
                    if rc != NVML_SUCCESS {
                        errs.push(format!("锁定 GPU 核心频率 {lock_mhz}MHz 失败 (nvml rc={rc})"));
                    }
                }
            }
        }

        // 2. 核心频率偏移 (NVAPI SetPStates20 V1/7316 — RTX 5060 Blackwell 原生支持)
        if let Some(offset) = cfg.core_offset_mhz {
            if let Some(nvapi) = &self.nvapi {
                if let Err(e) = nvapi.set_p0_offset(offset, 0) {
                    if offset != 0 {
                        errs.push(e);
                    }
                }
            }
        }

        // 3. 显存频率锁定 (NVML)
        if let (Some(mem_mhz), Some(nvml)) = (cfg.mem_offset_mhz, &self.nvml) {
            unsafe {
                if mem_mhz == 0 {
                    if let Some(f) = nvml.reset_mem_locked_clocks {
                        let _ = f(nvml.device);
                    }
                } else if let Some(f) = nvml.set_mem_locked_clocks {
                    let rc = f(nvml.device, 0, mem_mhz as c_uint);
                    if rc != NVML_SUCCESS {
                        errs.push(format!("锁定显存频率 {mem_mhz}MHz 失败 (nvml rc={rc})"));
                    }
                }
            }
        }

        // 4. GPU 温度限制 (NVAPI ThermalPoliciesStatus V1/40)
        if let Some(temp_c) = cfg.temp_limit_c {
            if let Some(nvapi) = &self.nvapi {
                if let Err(e) = nvapi.set_thermal_limit(temp_c) {
                    errs.push(e);
                }
            }
        }

        tracing::info!(
            "GPU 控制参数写入完成: lock={:?}MHz core_offset={:?}MHz mem={:?}MHz temp_limit={:?}°C",
            cfg.core_lock_mhz,
            cfg.core_offset_mhz,
            cfg.mem_offset_mhz,
            cfg.temp_limit_c
        );

        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("；"))
        }
    }
}
