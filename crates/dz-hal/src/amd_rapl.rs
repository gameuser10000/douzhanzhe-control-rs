//! 原生 CPU 封装实时功耗采样（RAPL MSR 差分，通过 PawnIO `AMDFamily17.bin` / `IntelMSR.bin`）。
//!
//! - AMD Family 17h/19h (Zen 1~4, 含 8940HX):
//!   - `MSR_PWR_UNIT = 0xC001_0299` (bits [12:8] = energy unit exponent)
//!   - `MSR_PKG_ENERGY_STAT = 0xC001_029B` (32-bit wrapping energy counter)
//! - Intel:
//!   - `MSR_RAPL_POWER_UNIT = 0x606`
//!   - `MSR_PKG_ENERGY_STATUS = 0x611`

use crate::pawnio::PawnIoDevice;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

const AMD_MSR_PWR_UNIT: u32 = 0xC001_0299;
const AMD_MSR_PKG_ENERGY: u32 = 0xC001_029B;

const INTEL_MSR_PWR_UNIT: u32 = 0x606;
const INTEL_MSR_PKG_ENERGY: u32 = 0x611;

struct PrevSample {
    energy_raw: u32,
    at: Instant,
    last_watts: f32,
}

pub struct CpuRaplSampler {
    pawn_io: PawnIoDevice,
    energy_msr: u32,
    energy_unit_j: f64,
    prev: Mutex<Option<PrevSample>>,
}

impl CpuRaplSampler {
    pub fn open(bin_dir: &Path) -> Option<Self> {
        // 优先尝试 AMD Family 17h/19h (Ryzen / 8940HX)
        if let Ok(dev) = PawnIoDevice::load_module_from_file(&bin_dir.join("AMDFamily17.bin")) {
            if let Some(unit_raw) = read_msr(&dev, AMD_MSR_PWR_UNIT) {
                if let Some(energy_raw) = read_msr(&dev, AMD_MSR_PKG_ENERGY) {
                    let exp = ((unit_raw >> 8) & 0x1F) as u32;
                    let energy_unit_j = if exp > 0 && exp < 31 {
                        1.0 / ((1u64 << exp) as f64)
                    } else {
                        1.0 / 65536.0
                    };
                    tracing::info!(
                        "AMD RAPL 功耗采样器就绪 (exp={}, unit={:.8}J)",
                        exp,
                        energy_unit_j
                    );
                    return Some(Self {
                        pawn_io: dev,
                        energy_msr: AMD_MSR_PKG_ENERGY,
                        energy_unit_j,
                        prev: Mutex::new(Some(PrevSample {
                            energy_raw: energy_raw as u32,
                            at: Instant::now(),
                            last_watts: 0.0,
                        })),
                    });
                }
            }
        }

        // 回退尝试 Intel RAPL
        if let Ok(dev) = PawnIoDevice::load_module_from_file(&bin_dir.join("IntelMSR.bin")) {
            if let Some(unit_raw) = read_msr(&dev, INTEL_MSR_PWR_UNIT) {
                if let Some(energy_raw) = read_msr(&dev, INTEL_MSR_PKG_ENERGY) {
                    let exp = ((unit_raw >> 8) & 0x1F) as u32;
                    let energy_unit_j = if exp > 0 && exp < 31 {
                        1.0 / ((1u64 << exp) as f64)
                    } else {
                        1.0 / 16384.0
                    };
                    tracing::info!("Intel RAPL 功耗采样器就绪");
                    return Some(Self {
                        pawn_io: dev,
                        energy_msr: INTEL_MSR_PKG_ENERGY,
                        energy_unit_j,
                        prev: Mutex::new(Some(PrevSample {
                            energy_raw: energy_raw as u32,
                            at: Instant::now(),
                            last_watts: 0.0,
                        })),
                    });
                }
            }
        }

        None
    }

    pub fn sample_watts(&self) -> f32 {
        let Some(raw) = read_msr(&self.pawn_io, self.energy_msr) else {
            return 0.0;
        };
        let curr = raw as u32;
        let now = Instant::now();
        let mut guard = self.prev.lock().unwrap();

        let watts = match guard.as_ref() {
            Some(prev) => {
                let dt = now.duration_since(prev.at).as_secs_f64();
                if dt < 0.08 {
                    prev.last_watts
                } else {
                    let delta = curr.wrapping_sub(prev.energy_raw) as f64;
                    let w = (delta * self.energy_unit_j) / dt;
                    if w.is_finite() && (0.0..=300.0).contains(&w) {
                        ((w * 10.0).round() / 10.0) as f32
                    } else {
                        prev.last_watts
                    }
                }
            }
            None => 0.0,
        };

        if guard
            .as_ref()
            .map(|p| now.duration_since(p.at).as_secs_f64() >= 0.08)
            .unwrap_or(true)
        {
            *guard = Some(PrevSample {
                energy_raw: curr,
                at: now,
                last_watts: watts,
            });
        }
        watts
    }
}

fn read_msr(dev: &PawnIoDevice, addr: u32) -> Option<u64> {
    // AMDFamily17.bin 定义为 DEFINE_IOCTL_SIZED(ioctl_read_msr, 1, 1)，out_len 必须严格为 1
    if let Ok(out) = dev.execute("ioctl_read_msr", &[addr as i64], 1) {
        if let Some(&val) = out.first() {
            return Some(val as u64);
        }
    }
    // 回退兼容 IntelMSR.bin（out_len = 2，返回 [low32, high32]）
    let out = dev.execute("ioctl_read_msr", &[addr as i64], 2).ok()?;
    if out.len() >= 2 {
        Some((out[0] as u32 as u64) | ((out[1] as u32 as u64) << 32))
    } else {
        None
    }
}
