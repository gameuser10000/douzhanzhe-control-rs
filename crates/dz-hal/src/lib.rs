//! `dz-hal` — 能力声明驱动（Capability-Driven）硬件抽象层。

pub mod amd_rapl;
pub mod display_color;
pub mod ec;
pub mod intel_msr;
pub mod inventory;
pub mod nvapi;
pub mod pawnio;
pub mod power;
pub mod ryzen_smu;
pub mod telemetry;
pub mod wmi;

use crate::amd_rapl::CpuRaplSampler;
use crate::ec::{EcController, FAN_LARGE_MAX_RPM, FAN_SMALL_MAX_RPM};
use crate::intel_msr::IntelMsrController;
use crate::nvapi::NvApiController;
use crate::pawnio::PawnIoDevice;
use crate::ryzen_smu::RyzenSmuController;
use crate::telemetry::NativeTelemetrySampler;
use crate::wmi::WmiAcpiController;
use dz_protocol::{
    CpuPowerConfig, CpuVendor, GpuMuxMode, GpuOcConfig, HardwareCapabilities, PerCoreCoEntry,
    FmaxStatus, PerCoreCoProbeResult, PerCoreCoResult, PerCoreCoTopology, PowerPlan, TelemetryFrame,
    ThermalMode,
};
use sha2::{Digest, Sha256};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct HalController {
    capabilities: HardwareCapabilities,
    ec: Option<EcController>,
    ryzen_smu: Option<RyzenSmuController>,
    intel_msr: Option<IntelMsrController>,
    rapl: Option<CpuRaplSampler>,
    wmi: WmiAcpiController,
    nvapi: NvApiController,
    sampler: NativeTelemetrySampler,
    /// 串行化风扇写入；值为 true 表示进程正在退出，拒绝再次接管风扇
    fan_shutdown: Mutex<bool>,
}

impl HalController {
    pub fn init() -> Self {
        let bin_dir = PawnIoDevice::locate_bin_dir();
        let ec = bin_dir.as_deref().and_then(|d| EcController::open(d).ok());
        let ryzen_smu = bin_dir.as_deref().and_then(|d| RyzenSmuController::open(d).ok());
        let intel_msr = if ryzen_smu.is_none() {
            bin_dir
                .as_deref()
                .and_then(|d| IntelMsrController::open(d).ok())
                .filter(|c| c.probe())
        } else {
            None
        };

        let wmi = WmiAcpiController::probe();
        let nvapi = NvApiController::load();
        let rapl = bin_dir.as_deref().and_then(CpuRaplSampler::open);
        let sampler = NativeTelemetrySampler::new();

        let (cpu_vendor, cpu_name) = detect_cpu_identity();
        let model_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "DOUZHANZHE-PC".into());
        let gpu_name = nvapi
            .gpu_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if nvapi.is_ready() {
                    "NVIDIA GeForce RTX (NVAPI)".to_string()
                } else {
                    "Integrated / Standard GPU".to_string()
                }
            });

        let hardware_signature = compute_hardware_signature(&model_name, &cpu_name, &gpu_name);

        let capabilities = HardwareCapabilities {
            cpu_vendor,
            cpu_name,
            gpu_name,
            model_name,
            hardware_signature,
            pawn_io_ready: ec.is_some() || ryzen_smu.is_some() || intel_msr.is_some(),
            wmi_ready: wmi.is_available(),
            nvapi_ready: nvapi.is_ready(),
            supports_stapm_limit: ryzen_smu.is_some() || intel_msr.is_some(),
            supports_fast_slow_limit: ryzen_smu.is_some() || intel_msr.is_some(),
            supports_temp_limit: ryzen_smu.is_some(),
            supports_curve_optimizer_all: ryzen_smu.is_some(),
            supports_curve_optimizer_per_core: ryzen_smu.is_some(),
            supports_fan_curve: wmi.is_available() && ec.is_some(),
            supports_manual_fan: wmi.is_available(),
            supports_mux_switch: wmi.is_available(),
            supports_ec_backlight: ec.is_some(),
            supports_keyboard_locks: wmi.is_available(),
            supports_gpu_oc: nvapi.is_ready(),
            per_core_topology: if ryzen_smu.is_some() {
                Some(PerCoreCoTopology::default())
            } else {
                None
            },
        };

        tracing::info!(
            "HAL 初始化完成: vendor={:?}, pawn_io={}, wmi={}, nvapi={}",
            capabilities.cpu_vendor,
            capabilities.pawn_io_ready,
            capabilities.wmi_ready,
            capabilities.nvapi_ready
        );

        Self {
            capabilities,
            ec,
            ryzen_smu,
            intel_msr,
            rapl,
            wmi,
            nvapi,
            sampler,
            fan_shutdown: Mutex::new(false),
        }
    }

    pub fn capabilities(&self) -> &HardwareCapabilities {
        &self.capabilities
    }

    pub fn sample_telemetry(&self) -> TelemetryFrame {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let cpu_usage_pct = self.sampler.sample_cpu_usage_pct();
        let cpu_freq_mhz = self.sampler.sample_cpu_freq_mhz();
        let cpu_power_w = self.rapl.as_ref().map(|r| r.sample_watts()).unwrap_or(0.0);
        let (mem_used_mb, mem_total_mb) = self.sampler.sample_memory_mb();
        let (disk_used_pct, disk_free_gb, disk_total_gb) = self.sampler.sample_system_disk_gb();
        let (ec_cpu, ec_gpu) = self.ec.as_ref().map(|e| e.read_temps()).unwrap_or((0, 0));
        let (fan_large_rpm, fan_small_rpm) = self.ec.as_ref().map(|e| e.read_fan_rpms()).unwrap_or((0, 0));
        let kb_backlight = self.ec.as_ref().map(|e| e.get_kb_backlight()).unwrap_or(0);
        let (thermal_mode, gpu_mode, fn_lock, touchpad_lock) = self.wmi.cached_snapshot();
        let power_plan = power::get_active_power_plan() as u8;
        let gpu_snap = self.nvapi.sample_telemetry().unwrap_or_default();

        TelemetryFrame {
            timestamp_ms: now_ms,
            cpu_temp_c: ec_cpu,
            cpu_usage_pct,
            cpu_power_w,
            cpu_freq_mhz,
            gpu_temp_c: if gpu_snap.temp_c > 0 { gpu_snap.temp_c } else { ec_gpu },
            gpu_usage_pct: gpu_snap.usage_pct,
            gpu_power_w: gpu_snap.power_w,
            gpu_freq_mhz: gpu_snap.freq_mhz,
            gpu_vram_used_mb: gpu_snap.vram_used_mb,
            gpu_vram_total_mb: gpu_snap.vram_total_mb,
            mem_used_mb,
            mem_total_mb,
            disk_used_pct,
            disk_free_gb,
            disk_total_gb,
            fan_large_rpm,
            fan_large_pct: ((fan_large_rpm as u32 * 100) / FAN_LARGE_MAX_RPM as u32).min(100) as u8,
            fan_small_rpm,
            fan_small_pct: ((fan_small_rpm as u32 * 100) / FAN_SMALL_MAX_RPM as u32).min(100) as u8,
            thermal_mode,
            gpu_mode,
            power_plan,
            kb_backlight,
            fn_lock,
            touchpad_lock,
            ec_cpu_temp_raw: ec_cpu,
            ec_gpu_temp_raw: ec_gpu,
        }
    }

    pub fn read_hotspot_temp(&self) -> (u8, u8, u8) {
        let (cpu, gpu) = self.ec.as_ref().map(|e| e.read_temps()).unwrap_or((0, 0));
        (cpu, gpu, cpu.max(gpu))
    }

    pub fn set_thermal_mode(&self, mode: ThermalMode) -> Result<(), String> {
        self.wmi.set_thermal_mode(mode.as_u8())
    }

    pub fn set_power_plan(&self, plan: PowerPlan) -> Result<(), String> {
        power::set_active_power_plan(plan)
    }

    pub fn list_power_schemes(&self) -> Vec<dz_protocol::PowerSchemeInfo> {
        power::list_power_schemes()
    }

    pub fn set_power_scheme_by_guid(&self, guid: &str) -> Result<(), String> {
        power::set_active_power_scheme_by_guid(guid)
    }

    pub fn sync_max_active_cores_pct(&self, pct: u32) -> Result<bool, String> {
        power::sync_max_active_cores_pct(pct)
    }

    pub fn apply_cpu_power(&self, cfg: &CpuPowerConfig) -> Result<(), String> {
        if let Some(pct) = cfg.max_cores_pct {
            power::set_max_active_cores_pct(pct)?;
        }
        let has_smu_fields = cfg.stapm_mw.is_some()
            || cfg.fast_mw.is_some()
            || cfg.slow_mw.is_some()
            || cfg.temp_limit_c.is_some()
            || cfg.co_all_mv.is_some()
            || cfg.turbo_disabled.is_some()
            || cfg.fmax_mhz.is_some();
        if !has_smu_fields {
            return Ok(());
        }
        if let Some(smu) = &self.ryzen_smu {
            smu.apply_power(cfg)
        } else if let Some(msr) = &self.intel_msr {
            msr.apply_power(cfg)
        } else {
            Err("当前环境未加载 AMD SMU 或 Intel MSR 控制器".into())
        }
    }

    pub fn apply_per_core_co(&self, entries: &[PerCoreCoEntry]) -> Result<Vec<PerCoreCoResult>, String> {
        let Some(smu) = &self.ryzen_smu else {
            return Err("仅 AMD SMU 平台支持逐核 Curve Optimizer".into());
        };
        Ok(smu.apply_per_core_co(entries))
    }

    /// 回读单核当前 CO 档位。固件不支持或命令失败时返回 None。
    pub fn read_per_core_co(&self, ccd: u8, core: u8) -> Option<i32> {
        self.ryzen_smu.as_ref()?.get_per_core_co(ccd, core)
    }

    pub fn probe_per_core_co(&self) -> PerCoreCoProbeResult {
        match &self.ryzen_smu {
            Some(smu) => smu.probe_per_core_co(),
            None => PerCoreCoProbeResult {
                ok: false,
                status: 0,
                mailbox: "none".to_string(),
                args: vec![],
                error: Some("仅 AMD SMU 平台支持逐核 CO 只读探测".to_string()),
            },
        }
    }

    /// 查询频率上限 FMax 与 PM Table 实时功耗/温度墙（供控制面板回显与后台保持使用）
    pub fn get_fmax_status(&self, last_applied_mhz: Option<u32>) -> FmaxStatus {
        match &self.ryzen_smu {
            Some(smu) => smu.get_fmax_status(last_applied_mhz),
            None => FmaxStatus {
                supported: false,
                current_fmax_mhz: None,
                last_applied_mhz,
                pm_stapm_w: None,
                pm_stapm_value_w: None,
                pm_fast_w: None,
                pm_slow_w: None,
                pm_tctl_limit_c: None,
                pm_tctl_value_c: None,
            },
        }
    }

    pub fn apply_gpu_oc(&self, cfg: &GpuOcConfig) -> Result<(), String> {
        self.nvapi.apply_oc(cfg)
    }

    pub fn read_fan_rpms(&self) -> Option<(u16, u16)> {
        self.ec.as_ref().map(|e| e.read_fan_rpms())
    }

    /// 进程退出前把两个风扇交还 BIOS，并阻止其他线程再次接管
    pub fn release_fans_for_shutdown(&self) -> Result<(), String> {
        let mut shutdown = self.fan_shutdown.lock().unwrap_or_else(PoisonError::into_inner);
        *shutdown = true;
        let large = self.wmi.set_fan_manual(0, false);
        let small = self.wmi.set_fan_manual(1, false);
        large.and(small)
    }

    pub fn set_fan_manual(&self, fan_type: u8, enable: bool, speed_rpm100: Option<u8>) -> Result<(), String> {
        let shutdown = self.fan_shutdown.lock().unwrap_or_else(PoisonError::into_inner);
        if *shutdown && enable {
            return Err("服务正在退出，拒绝接管风扇".into());
        }
        self.wmi.set_fan_manual(fan_type, enable)?;
        if enable {
            if let Some(spd) = speed_rpm100 {
                self.wmi.set_fan_speed(fan_type, spd)?;
            }
        }
        Ok(())
    }

    pub fn set_gpu_mux_mode(&self, mode: GpuMuxMode) -> Result<(), String> {
        self.wmi.set_gpu_mode(mode.as_u8())
    }

    pub fn set_kb_backlight(&self, level: u8) -> Result<(), String> {
        let Some(ec) = &self.ec else {
            return Err("EC 驱动未就绪".into());
        };
        ec.set_kb_backlight(level);
        Ok(())
    }

    pub fn set_fn_lock(&self, enabled: bool) -> Result<(), String> {
        self.wmi.set_fn_lock(enabled)
    }

    pub fn set_touchpad_lock(&self, locked: bool) -> Result<(), String> {
        self.wmi.set_touchpad_lock(locked)
    }

    pub fn get_itsm_mode(&self) -> u8 {
        self.ec.as_ref().map(|e| e.get_itsm_mode()).unwrap_or(0)
    }

    pub fn write_itsm_mode(&self, mode: u8) {
        if let Some(ec) = &self.ec {
            ec.set_itsm_mode(mode);
        }
    }
}

fn detect_cpu_identity() -> (CpuVendor, String) {
    let brand = read_cpu_brand_from_registry()
        .or_else(|| std::env::var("PROCESSOR_IDENTIFIER").ok())
        .unwrap_or_else(|| "Unknown CPU".to_string());
    let lower = brand.to_lowercase();
    let vendor = if lower.contains("amd") || lower.contains("ryzen") {
        CpuVendor::Amd
    } else if lower.contains("intel") {
        CpuVendor::Intel
    } else {
        CpuVendor::Unknown
    };
    (vendor, brand)
}

fn read_cpu_brand_from_registry() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if err.is_ok() && size >= 2 {
        let len = ((size as usize) / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..len])
            .trim_end_matches('\0')
            .trim()
            .to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

fn compute_hardware_signature(model: &str, cpu: &str, gpu: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(model.as_bytes());
    hasher.update(b"|");
    hasher.update(cpu.as_bytes());
    hasher.update(b"|");
    hasher.update(gpu.as_bytes());
    hex::encode(&hasher.finalize()[..16])
}
