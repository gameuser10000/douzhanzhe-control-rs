//! Intel MSR 功耗控制器（基于 PawnIO `IntelMSR.bin`）。
//!
//! 修复了原 C# 实现中 `ioctl_write_msr` 遗漏 `msr_addr` 参数及 PL1/PL2 使能位偏差的问题。

use crate::pawnio::{PawnIoDevice, PawnIoError};
use dz_protocol::CpuPowerConfig;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const MSR_RAPL_POWER_UNIT: u32 = 0x606;
const MSR_PKG_POWER_LIMIT: u32 = 0x610;
const MSR_PKG_POWER_INFO: u32 = 0x614;

pub struct IntelMsrController {
    pawn_io: PawnIoDevice,
    msr_locked: AtomicBool,
}

impl IntelMsrController {
    pub fn open(bin_dir: &Path) -> Result<Self, PawnIoError> {
        let bin_path = bin_dir.join("IntelMSR.bin");
        let pawn_io = PawnIoDevice::load_module_from_file(&bin_path)?;
        Ok(Self {
            pawn_io,
            msr_locked: AtomicBool::new(false),
        })
    }

    fn read_msr(&self, addr: u32) -> Option<u64> {
        let res = self.pawn_io.execute("ioctl_read_msr", &[addr as i64], 2).ok()?;
        if res.len() < 2 {
            return None;
        }
        Some((res[0] as u32 as u64) | ((res[1] as u32 as u64) << 32))
    }

    fn write_msr(&self, addr: u32, val: u64) -> Result<(), String> {
        let low = (val & 0xFFFF_FFFF) as u32 as i64;
        let high = (val >> 32) as u32 as i64;
        self.pawn_io
            .execute("ioctl_write_msr", &[addr as i64, low, high], 0)
            .map(|_| ())
            .map_err(|e| format!("写入 Intel MSR 0x{addr:X} 失败: {e}"))
    }

    fn power_unit_watts(&self) -> f64 {
        let raw = self.read_msr(MSR_RAPL_POWER_UNIT).unwrap_or(3);
        let shift = (raw & 0xF) as u32;
        if shift > 0 && shift < 16 {
            1.0 / (1u32 << shift) as f64
        } else {
            0.125
        }
    }

    pub fn probe(&self) -> bool {
        self.read_msr(MSR_PKG_POWER_INFO).unwrap_or(0) != 0
    }

    pub fn apply_power(&self, cfg: &CpuPowerConfig) -> Result<(), String> {
        if self.msr_locked.load(Ordering::Relaxed) {
            return Err("Intel MSR_PKG_POWER_LIMIT 已被 BIOS 锁定 (bit 63)".into());
        }

        let Some(current) = self.read_msr(MSR_PKG_POWER_LIMIT) else {
            return Err("读取 MSR_PKG_POWER_LIMIT 失败".into());
        };
        if (current & (1u64 << 63)) != 0 {
            self.msr_locked.store(true, Ordering::Relaxed);
            return Err("Intel MSR_PKG_POWER_LIMIT 已被 BIOS 锁定".into());
        }

        let unit = self.power_unit_watts();
        let mut next = current;

        if let Some(pl1_mw) = cfg.slow_mw.or(cfg.stapm_mw) {
            let raw = ((pl1_mw as f64 / 1000.0) / unit).round().clamp(1.0, 0x7FFF as f64) as u64;
            // PL1: bits [14:0] = limit, bit 15 = enable, bit 16 = clamp
            next = (next & !0x0001_FFFFu64) | (raw & 0x7FFF) | (1u64 << 15) | (1u64 << 16);
        }

        if let Some(pl2_mw) = cfg.fast_mw {
            let raw = ((pl2_mw as f64 / 1000.0) / unit).round().clamp(1.0, 0x7FFF as f64) as u64;
            // PL2: bits [46:32] = limit, bit 47 = enable, bit 48 = clamp
            next = (next & !(0x0001_FFFFu64 << 32))
                | ((raw & 0x7FFF) << 32)
                | (1u64 << 47)
                | (1u64 << 48);
        }

        if next != current {
            self.write_msr(MSR_PKG_POWER_LIMIT, next)?;
        }
        Ok(())
    }
}
