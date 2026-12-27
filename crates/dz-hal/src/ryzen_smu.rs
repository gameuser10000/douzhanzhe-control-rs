//! AMD Ryzen SMU 邮箱协议引擎（支持 AM5_V1 / 8940HX Dragon Range）。
//!
//! 通过 `PawnIoDevice` 加载 `RyzenSMU.bin` 直接读写 SMU 邮箱寄存器，
//! 并使用与 HWiNFO / UXTU 兼容的 `Global\Access_PCI` 全局互斥体保护并发访问。

use crate::pawnio::{PawnIoDevice, PawnIoError};
use dz_protocol::{CpuPowerConfig, FmaxStatus, PerCoreCoEntry, PerCoreCoProbeResult, PerCoreCoResult};
use std::ffi::OsStr;
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

const POLL_LIMIT: usize = 8192;

/// 与 HWiNFO / UXTU 兼容的 PCI/SMU 邮箱全局互斥体，避免并发读写邮箱寄存器导致丢包或参数串扰
struct PciBusMutex(HANDLE);

unsafe impl Send for PciBusMutex {}
unsafe impl Sync for PciBusMutex {}

impl PciBusMutex {
    fn open() -> Option<Self> {
        let name: Vec<u16> = OsStr::new("Global\\Access_PCI").encode_wide().chain(once(0)).collect();
        unsafe {
            let h = CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok()?;
            Some(Self(h))
        }
    }

    fn acquire(&self, timeout_ms: u32) -> bool {
        if self.0.is_invalid() {
            return true;
        }
        let r = unsafe { WaitForSingleObject(self.0, timeout_ms) };
        r.0 == 0 || r.0 == 0x80 // WAIT_OBJECT_0 or WAIT_ABANDONED
    }

    fn release(&self) {
        if !self.0.is_invalid() {
            unsafe { let _ = ReleaseMutex(self.0); }
        }
    }
}

impl Drop for PciBusMutex {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe { let _ = CloseHandle(self.0); }
        }
    }
}

// AM5_V1 (Dragon Range / Zen 4) 邮箱地址表
const AM5_V1_MP1_MSG: u32 = 0x3B10530;
const AM5_V1_MP1_RSP: u32 = 0x3B1057C;
const AM5_V1_MP1_ARG: u32 = 0x3B109C4;
const AM5_V1_RSMU_MSG: u32 = 0x03B10524;
const AM5_V1_RSMU_RSP: u32 = 0x03B10570;
const AM5_V1_RSMU_ARG: u32 = 0x03B10A40;

// SMU 命令常量
pub mod smu_cmd {
    pub const STAPM_LIMIT: u32 = 0x4F;
    pub const FAST_LIMIT: u32 = 0x3E;
    pub const SLOW_LIMIT: u32 = 0x5F;
    pub const TCTL_TEMP: u32 = 0x3F;
    pub const SET_CO_ALL_MP1: u32 = 0x36;
    pub const SET_CO_ALL_RSMU: u32 = 0x07;
    pub const SET_CO_PER_CORE_MP1: u32 = 0x35;
    pub const SET_CO_PER_CORE_RSMU: u32 = 0x06;
    pub const GET_CO_PER_CORE_RSMU: u32 = 0xD5;
    pub const POWER_SAVING: u32 = 0x19;
    pub const MAX_PERFORMANCE: u32 = 0x1A;
    /// Dragon Range / Zen 4 RSMU Fast Limit（PPT Fast），单位 mW
    pub const FAST_LIMIT_RSMU: u32 = 0x56;
    /// Dragon Range / Zen 4 RSMU Slow Limit（PPT Slow），单位 mW
    pub const SLOW_LIMIT_RSMU: u32 = 0xCB;
    /// Dragon Range / Zen 4 RSMU Tctl 温度墙，单位 °C
    pub const TCTL_TEMP_RSMU: u32 = 0x59;
    /// 读当前全核 Boost 频率上限 FMax（RSMU 邮箱），返回 MHz
    pub const GET_FMAX_RSMU: u32 = 0x6E;
    /// 写全核 Boost 频率上限 FMax（RSMU 邮箱），入参 MHz
    pub const SET_FMAX_RSMU: u32 = 0x70;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SmuStatus {
    Ok = 0x01,
    Busy = 0xFC,
    RejectedPrereq = 0xFD,
    UnknownCmd = 0xFE,
    Failed = 0xFF,
}

impl From<u8> for SmuStatus {
    fn from(v: u8) -> Self {
        match v {
            0x01 => Self::Ok,
            0xFC => Self::Busy,
            0xFD => Self::RejectedPrereq,
            0xFE => Self::UnknownCmd,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Mailbox {
    msg_addr: u32,
    rsp_addr: u32,
    arg_addr: u32,
    max_args: usize,
}

pub struct RyzenSmuController {
    pawn_io: PawnIoDevice,
    lock: Mutex<()>,
    pci_mutex: Option<PciBusMutex>,
    mp1: Mailbox,
    rsmu: Mailbox,
}

/// PM Table (版本 0x00540208，Dragon Range) 中解出的实时功耗与温度墙
#[derive(Debug, Clone, Copy, Default)]
pub struct PmPowerSnapshot {
    pub stapm_limit_w: f32,
    pub stapm_value_w: f32,
    pub fast_limit_w: f32,
    pub slow_limit_w: f32,
    pub tctl_limit_c: f32,
    pub tctl_value_c: f32,
}

impl RyzenSmuController {
    pub fn open(bin_dir: &Path) -> Result<Self, PawnIoError> {
        let bin_path = bin_dir.join("RyzenSMU.bin");
        let pawn_io = PawnIoDevice::load_module_from_file(&bin_path)?;
        Ok(Self {
            pawn_io,
            lock: Mutex::new(()),
            pci_mutex: PciBusMutex::open(),
            mp1: Mailbox {
                msg_addr: AM5_V1_MP1_MSG,
                rsp_addr: AM5_V1_MP1_RSP,
                arg_addr: AM5_V1_MP1_ARG,
                max_args: 6,
            },
            rsmu: Mailbox {
                msg_addr: AM5_V1_RSMU_MSG,
                rsp_addr: AM5_V1_RSMU_RSP,
                arg_addr: AM5_V1_RSMU_ARG,
                max_args: 6,
            },
        })
    }

    fn read32(&self, addr: u32) -> u32 {
        self.pawn_io
            .execute("ioctl_read_smu_register", &[addr as i64], 1)
            .ok()
            .and_then(|v| v.first().copied())
            .map(|v| v as u32)
            .unwrap_or(0)
    }

    fn write32(&self, addr: u32, val: u32) {
        let _ = self
            .pawn_io
            .execute("ioctl_write_smu_register", &[addr as i64, val as i64], 0);
    }

    fn wait_response(&self, rsp_addr: u32) -> bool {
        for _ in 0..POLL_LIMIT {
            if self.read32(rsp_addr) != 0 {
                return true;
            }
            std::hint::spin_loop();
        }
        false
    }

    fn send_command(&self, mb: Mailbox, msg: u32, args: &mut [u32]) -> SmuStatus {
        let _guard = self.lock.lock().unwrap();
        let pci_locked = self.pci_mutex.as_ref().map(|m| m.acquire(500)).unwrap_or(false);
        let status = self.send_command_inner(mb, msg, args);
        if pci_locked {
            if let Some(m) = &self.pci_mutex {
                m.release();
            }
        }
        status
    }

    fn send_command_inner(&self, mb: Mailbox, msg: u32, args: &mut [u32]) -> SmuStatus {
        if !self.wait_response(mb.rsp_addr) {
            return SmuStatus::Failed;
        }
        self.write32(mb.rsp_addr, 0);

        for i in 0..mb.max_args {
            let val = args.get(i).copied().unwrap_or(0);
            self.write32(mb.arg_addr + (i as u32) * 4, val);
        }

        self.write32(mb.msg_addr, msg);
        if !self.wait_response(mb.rsp_addr) {
            return SmuStatus::Failed;
        }

        let status = SmuStatus::from((self.read32(mb.rsp_addr) & 0xFF) as u8);
        if status == SmuStatus::Ok {
            let count = args.len().min(mb.max_args);
            for (i, slot) in args.iter_mut().take(count).enumerate() {
                *slot = self.read32(mb.arg_addr + (i as u32) * 4);
            }
        }
        status
    }

    pub fn apply_power(&self, cfg: &CpuPowerConfig) -> Result<(), String> {
        if let Some(stapm) = cfg.stapm_mw {
            let mut args = [stapm];
            if self.send_command(self.mp1, smu_cmd::STAPM_LIMIT, &mut args) != SmuStatus::Ok {
                return Err("SMU 设置 STAPM 功耗墙失败".into());
            }
        }
        if let Some(fast) = cfg.fast_mw {
            let mut args = [fast];
            if self.send_command(self.mp1, smu_cmd::FAST_LIMIT, &mut args) != SmuStatus::Ok {
                let mut rargs = [fast];
                if self.send_command(self.rsmu, smu_cmd::FAST_LIMIT_RSMU, &mut rargs) != SmuStatus::Ok {
                    return Err("SMU 设置 PPT Fast 功耗墙失败".into());
                }
            }
        }
        if let Some(slow) = cfg.slow_mw {
            let mut args = [slow];
            if self.send_command(self.mp1, smu_cmd::SLOW_LIMIT, &mut args) != SmuStatus::Ok {
                let mut rargs = [slow];
                if self.send_command(self.rsmu, smu_cmd::SLOW_LIMIT_RSMU, &mut rargs) != SmuStatus::Ok {
                    return Err("SMU 设置 PPT Slow 功耗墙失败".into());
                }
            }
        }
        if let Some(temp) = cfg.temp_limit_c {
            let mut args = [temp];
            if self.send_command(self.mp1, smu_cmd::TCTL_TEMP, &mut args) != SmuStatus::Ok {
                let mut rargs = [temp];
                if self.send_command(self.rsmu, smu_cmd::TCTL_TEMP_RSMU, &mut rargs) != SmuStatus::Ok {
                    return Err("SMU 设置 Tctl 温度墙失败".into());
                }
            }
        }
        if let Some(co_mv) = cfg.co_all_mv {
            let encoded = encode_co_offset(co_mv);
            let mut args = [encoded];
            let status = self.send_command(self.mp1, smu_cmd::SET_CO_ALL_MP1, &mut args);
            if status != SmuStatus::Ok {
                let mut rsmu_args = [encoded];
                if self.send_command(self.rsmu, smu_cmd::SET_CO_ALL_RSMU, &mut rsmu_args) != SmuStatus::Ok {
                    return Err("SMU 设置全核 Curve Optimizer 失败".into());
                }
            }
        }
        if let Some(turbo_off) = cfg.turbo_disabled {
            let cmd = if turbo_off { smu_cmd::POWER_SAVING } else { smu_cmd::MAX_PERFORMANCE };
            let mut args: [u32; 0] = [];
            let _ = self.send_command(self.mp1, cmd, &mut args);
        }
        if let Some(mhz) = cfg.fmax_mhz {
            self.set_fmax_mhz(mhz)?;
        }
        Ok(())
    }

    /// 回读当前硬件生效的 FMax 频率上限（MHz），走 RSMU 0x6E。
    /// 注意：实测本机 MP1 0x2B 会返回 OK 但不改变硬件 FMax，因此只采用 RSMU 0x70 + 0x6E 回读校验。
    pub fn get_fmax_mhz(&self) -> Option<u32> {
        let mut args = [0u32; 6];
        if self.send_command(self.rsmu, smu_cmd::GET_FMAX_RSMU, &mut args) == SmuStatus::Ok
            && (1000..=6000).contains(&args[0])
        {
            Some(args[0])
        } else {
            None
        }
    }

    /// 设置全核频率上限 FMax（MHz），写入后用 RSMU 0x6E 回读校验，返回实际生效值。
    pub fn set_fmax_mhz(&self, mhz: u32) -> Result<u32, String> {
        let target = mhz.clamp(2000, 5600) & 0xFFFF_FFFF;
        let mut args = [target, 0, 0, 0, 0, 0];
        let status = self.send_command(self.rsmu, smu_cmd::SET_FMAX_RSMU, &mut args);
        if status != SmuStatus::Ok {
            return Err(format!("SMU 设置频率上限 {} MHz 被拒绝 (RSMU 0x70 status=0x{:02X})", target, status as u8));
        }
        std::thread::sleep(Duration::from_millis(80));
        match self.get_fmax_mhz() {
            Some(actual) if actual.abs_diff(target) <= 50 => Ok(actual),
            Some(actual) => Err(format!(
                "频率上限回读不一致：目标 {} MHz，硬件回读 {} MHz",
                target, actual
            )),
            None => Err(format!("频率上限已下发 {} MHz，但回读命令 0x6E 未返回有效值", target)),
        }
    }

    pub fn get_fmax_status(&self, last_applied_mhz: Option<u32>) -> FmaxStatus {
        let current = self.get_fmax_mhz();
        let pm = self.read_pm_snapshot();
        FmaxStatus {
            supported: current.is_some(),
            current_fmax_mhz: current,
            last_applied_mhz,
            pm_stapm_w: pm.map(|p| p.stapm_limit_w),
            pm_stapm_value_w: pm.map(|p| p.stapm_value_w),
            pm_fast_w: pm.map(|p| p.fast_limit_w),
            pm_slow_w: pm.map(|p| p.slow_limit_w),
            pm_tctl_limit_c: pm.map(|p| p.tctl_limit_c),
            pm_tctl_value_c: pm.map(|p| p.tctl_value_c),
        }
    }

    /// 读取 Dragon Range PM Table (0x00540208) 中的功耗/温度墙与实时功耗温度。
    pub fn read_pm_snapshot(&self) -> Option<PmPowerSnapshot> {
        let _guard = self.lock.lock().unwrap();
        let pci_locked = self.pci_mutex.as_ref().map(|m| m.acquire(500)).unwrap_or(false);
        let out = self.read_pm_snapshot_inner();
        if pci_locked {
            if let Some(m) = &self.pci_mutex {
                m.release();
            }
        }
        out
    }

    fn read_pm_snapshot_inner(&self) -> Option<PmPowerSnapshot> {
        let resolve = self.pawn_io.execute("ioctl_resolve_pm_table", &[], 2).ok()?;
        let _base = *resolve.get(1)?;
        self.pawn_io.execute("ioctl_update_pm_table", &[], 0).ok()?;
        std::thread::sleep(Duration::from_millis(20));
        let tbl = self.pawn_io.execute("ioctl_read_pm_table", &[], 16).ok()?;
        if tbl.len() < 8 {
            return None;
        }
        let f = |idx: usize| -> f32 {
            let raw = tbl.get(idx / 2).copied().unwrap_or(0) as u64;
            let bits = if idx % 2 == 0 { raw & 0xFFFF_FFFF } else { raw >> 32 };
            f32::from_bits(bits as u32)
        };
        let snap = PmPowerSnapshot {
            stapm_limit_w: f(0),
            stapm_value_w: f(1),
            fast_limit_w: f(2),
            slow_limit_w: f(4),
            tctl_limit_c: f(10),
            tctl_value_c: f(11),
        };
        if (5.0..=200.0).contains(&snap.stapm_limit_w)
            && (5.0..=250.0).contains(&snap.fast_limit_w)
            && (50.0..=115.0).contains(&snap.tctl_limit_c)
        {
            Some(snap)
        } else {
            None
        }
    }

    pub fn apply_per_core_co(&self, entries: &[PerCoreCoEntry]) -> Vec<PerCoreCoResult> {
        entries
            .iter()
            .map(|e| {
                let arg = encode_per_core_co(e.ccd, e.core, e.mv);
                let mut args = [arg];
                let mut status = self.send_command(self.rsmu, smu_cmd::SET_CO_PER_CORE_RSMU, &mut args);
                let mut mailbox = "rsmu";

                if status != SmuStatus::Ok {
                    let mut mp1_args = [arg];
                    let legacy = self.send_command(self.mp1, smu_cmd::SET_CO_PER_CORE_MP1, &mut mp1_args);
                    if legacy == SmuStatus::Ok
                        || matches!(status, SmuStatus::UnknownCmd | SmuStatus::Failed | SmuStatus::Busy)
                    {
                        status = legacy;
                        mailbox = "mp1";
                    }
                }

                // 写入后回读校验（RSMU 0xD5）：只在回读命令本身成功时给出 Some
                let readback = if status == SmuStatus::Ok {
                    self.get_per_core_co(e.ccd, e.core)
                } else {
                    None
                };

                PerCoreCoResult {
                    ccd: e.ccd,
                    core: e.core,
                    mv: e.mv,
                    status: status as u8,
                    mailbox: mailbox.to_string(),
                    arg,
                    readback,
                }
            })
            .collect()
    }

    /// 回读指定核心当前生效的逐核 CO 偏移（RSMU GetDldoPsmMargin 0xD5）。
    /// 返回 None 表示当前固件不支持回读或命令被拒绝（不影响写入路径）。
    pub fn get_per_core_co(&self, ccd: u8, core: u8) -> Option<i32> {
        let mask = encode_core_mask(ccd, core);
        let mut args = [mask];
        if self.send_command(self.rsmu, smu_cmd::GET_CO_PER_CORE_RSMU, &mut args) == SmuStatus::Ok {
            // 低 16 位为有符号 CO 档位（16 位二补码），兼容返回 32 位符号扩展或仅低 16 位两种固件行为
            Some(((args[0] & 0xFFFF) as u16) as i16 as i32)
        } else {
            None
        }
    }

    /// 只读探针：向 SMU 发送 TEST_MESSAGE (0x01) 检测 RSMU / MP1 邮箱连通性，不写入任何电压偏移
    pub fn probe_per_core_co(&self) -> PerCoreCoProbeResult {
        let mut rsmu_args = [0x1234u32];
        let rsmu_status = self.send_command(self.rsmu, 0x01, &mut rsmu_args);
        if rsmu_status == SmuStatus::Ok {
            return PerCoreCoProbeResult {
                ok: true,
                status: rsmu_status as u8,
                mailbox: "rsmu".to_string(),
                args: rsmu_args.to_vec(),
                error: None,
            };
        }

        let mut mp1_args = [0x1234u32];
        let mp1_status = self.send_command(self.mp1, 0x01, &mut mp1_args);
        PerCoreCoProbeResult {
            ok: mp1_status == SmuStatus::Ok,
            status: mp1_status as u8,
            mailbox: "mp1".to_string(),
            args: mp1_args.to_vec(),
            error: if mp1_status == SmuStatus::Ok {
                None
            } else {
                Some(format!(
                    "RSMU=0x{:02X}, MP1=0x{:02X}",
                    rsmu_status as u8, mp1_status as u8
                ))
            },
        }
    }
}

/// 编码 Curve Optimizer 偏移（16 位二补码，对应 SMU 参数低 16 位）：
/// 负值 = `0x10000 - abs`（如 -30 → 0xFFE2），正值 = 原值。
/// 这里只负责编码，不代表硬件接受该档位；可用范围由上层限制在 -30..0。
pub fn encode_co_offset(mv: i32) -> u32 {
    if mv < 0 {
        ((0x10000 - mv.unsigned_abs().min(0x8000) as i32) & 0xFFFF) as u32
    } else {
        (mv.min(0x7FFF)) as u32
    }
}

/// 核心掩码：`31:28 CCD | 23:20 CCD 内核心号`（Zen 3/Zen 4，MakeCoreMask 同款布局）
pub fn encode_core_mask(ccd: u8, core: u8) -> u32 {
    ((ccd as u32 & 0xF) << 28) | ((core as u32 & 0x7) << 20)
}

/// 编码逐核 CO 32 位参数：`31:28 CCD | 23:20 CCD 内核心号 | 15:0 有符号偏移`
pub fn encode_per_core_co(ccd: u8, core: u8, mv: i32) -> u32 {
    encode_core_mask(ccd, core) | encode_co_offset(mv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_co_encoding() {
        assert_eq!(encode_co_offset(0), 0);
        assert_eq!(encode_co_offset(-15), 0xFFF1);
        assert_eq!(encode_co_offset(-30), 0xFFE2);
        assert_eq!(encode_co_offset(-50), 0xFFCE);
        assert_eq!(encode_per_core_co(1, 3, -20), (1 << 28) | (3 << 20) | 0xFFEC);
        assert_eq!(encode_per_core_co(0, 7, -50), (7 << 20) | 0xFFCE);
    }
}
