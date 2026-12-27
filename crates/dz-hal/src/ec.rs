//! EC（嵌入式控制器）直读/直写模块，通过 PawnIO `LpcACPIEC.bin` 操作 0x66/0x62 IO 端口。

use crate::pawnio::{PawnIoDevice, PawnIoError};
use std::path::Path;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// 斗战者战7000 DSDT 验证通过的 EC 寄存器映射
pub mod ec_reg {
    pub const KB_BACKLIGHT: u8 = 0x9A; // 键盘背光等级 0-3
    pub const FN_LOCK: u8 = 0x20;      // bit3: Fn 锁
    pub const KEY_LOCKS: u8 = 0x25;    // bit1: CapsLock, bit2: NumLock
    pub const ITSM_MODE: u8 = 0xE4;    // 智能散热模式 (0=均衡, 1=野兽, 2=安静, 3=斗战)
    pub const GPU_TEMP: u8 = 0x0D;     // EC IO 端口 GPU 温度寄存器
    pub const CPU_TEMP: u8 = 0x1C;     // EC IO 端口 CPU 温度寄存器
    pub const FAN_LARGE_HI: u8 = 0x9B; // 大风扇 RPM 高字节
    pub const FAN_LARGE_LO: u8 = 0x9C; // 大风扇 RPM 低字节
    pub const FAN_SMALL_HI: u8 = 0x96; // 小风扇 RPM 高字节
    pub const FAN_SMALL_LO: u8 = 0x97; // 小风扇 RPM 低字节
    pub const FAN_LARGE_TARGET: u8 = 0x5E;
    pub const FAN_SMALL_TARGET: u8 = 0x5A;
}

pub const FAN_LARGE_MAX_RPM: u16 = 4400;
pub const FAN_SMALL_MAX_RPM: u16 = 8200;

pub struct EcController {
    pawn_io: PawnIoDevice,
    lock: Mutex<()>,
}

impl EcController {
    pub fn open(bin_dir: &Path) -> Result<Self, PawnIoError> {
        let bin_path = bin_dir.join("LpcACPIEC.bin");
        let pawn_io = PawnIoDevice::load_module_from_file(&bin_path)?;
        // 探针测试读 0x66 状态端口
        let test = pawn_io.execute("ioctl_pio_read", &[0x66], 1)?;
        if test.is_empty() {
            return Err(PawnIoError::DeviceUnavailable);
        }
        Ok(Self {
            pawn_io,
            lock: Mutex::new(()),
        })
    }

    pub fn read_byte(&self, reg: u8) -> u8 {
        let _guard = self.lock.lock().unwrap();
        let _ = self.pawn_io.execute("ioctl_pio_write", &[0x66, 0x80], 0);
        thread::sleep(Duration::from_millis(2));
        let _ = self.pawn_io.execute("ioctl_pio_write", &[0x62, reg as i64], 0);
        thread::sleep(Duration::from_millis(5));
        self.pawn_io
            .execute("ioctl_pio_read", &[0x62], 1)
            .ok()
            .and_then(|r| r.first().copied())
            .map(|v| v as u8)
            .unwrap_or(0)
    }

    pub fn write_byte(&self, reg: u8, val: u8) {
        let _guard = self.lock.lock().unwrap();
        let _ = self.pawn_io.execute("ioctl_pio_write", &[0x66, 0x81], 0);
        thread::sleep(Duration::from_millis(5));
        let _ = self.pawn_io.execute("ioctl_pio_write", &[0x62, reg as i64], 0);
        thread::sleep(Duration::from_millis(5));
        let _ = self.pawn_io.execute("ioctl_pio_write", &[0x62, val as i64], 0);
        thread::sleep(Duration::from_millis(10));
    }

    pub fn read_fan_rpms(&self) -> (u16, u16) {
        let l_hi = self.read_byte(ec_reg::FAN_LARGE_HI) as u16;
        let l_lo = self.read_byte(ec_reg::FAN_LARGE_LO) as u16;
        let s_hi = self.read_byte(ec_reg::FAN_SMALL_HI) as u16;
        let s_lo = self.read_byte(ec_reg::FAN_SMALL_LO) as u16;
        let large = (l_hi << 8) | l_lo;
        let small = (s_hi << 8) | s_lo;
        (large, small)
    }

    pub fn read_temps(&self) -> (u8, u8) {
        (
            self.read_byte(ec_reg::CPU_TEMP),
            self.read_byte(ec_reg::GPU_TEMP),
        )
    }

    pub fn set_kb_backlight(&self, level: u8) {
        self.write_byte(ec_reg::KB_BACKLIGHT, level.min(3));
    }

    pub fn get_kb_backlight(&self) -> u8 {
        self.read_byte(ec_reg::KB_BACKLIGHT).min(3)
    }

    pub fn get_itsm_mode(&self) -> u8 {
        self.read_byte(ec_reg::ITSM_MODE)
    }

    pub fn set_itsm_mode(&self, mode: u8) {
        self.write_byte(ec_reg::ITSM_MODE, mode);
    }
}
