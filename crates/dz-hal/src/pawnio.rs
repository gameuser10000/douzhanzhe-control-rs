//! PawnIO 驱动原生通信层（直接通过 Win32 `CreateFileW` + `DeviceIoControl`）。
//!
//! 协议布局与 `PawnIoDevice.cs` 完全对齐：
//! - DeviceType: `41394 << 16`
//! - IOCTL_LOAD_BINARY: `DeviceType | (0x821 << 2)`
//! - IOCTL_EXECUTE_FN: `DeviceType | (0x841 << 2)`
//! - 请求帧: 32 字节 ASCII 函数名（零填充） + `N * 8` 字节小端 `i64` 参数

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use thiserror::Error;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows::Win32::System::IO::DeviceIoControl;

const FUNCTION_NAME_BYTES: usize = 32;
const DEVICE_TYPE: u32 = 41394u32 << 16;
const IOCTL_LOAD_BINARY: u32 = DEVICE_TYPE | (0x821u32 << 2);
const IOCTL_EXECUTE_FN: u32 = DEVICE_TYPE | (0x841u32 << 2);

#[derive(Debug, Error)]
pub enum PawnIoError {
    #[error("PawnIO 模块文件未找到: {0}")]
    ModuleNotFound(PathBuf),
    #[error("读取模块文件失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("无法打开 PawnIO 驱动设备（请确认已安装 PawnIO 驱动且以管理员/SYSTEM 权限运行）")]
    DeviceUnavailable,
    #[error("PawnIO DeviceIoControl 加载模块失败 (Win32 error {0})")]
    LoadFailed(u32),
    #[error("PawnIO 执行函数 {func} 失败 (Win32 error {code})")]
    ExecFailed { func: String, code: u32 },
}

pub struct PawnIoDevice {
    handle: HANDLE,
}

// HANDLE 仅通过受 Mutex 保护的同步 IOCTL 使用，跨线程发送安全
unsafe impl Send for PawnIoDevice {}
unsafe impl Sync for PawnIoDevice {}

impl PawnIoDevice {
    /// 从磁盘 `.bin` 文件加载 PawnIO 内核模块
    pub fn load_module_from_file(path: &Path) -> Result<Self, PawnIoError> {
        if !path.exists() {
            return Err(PawnIoError::ModuleNotFound(path.to_path_buf()));
        }
        let bytes = std::fs::read(path)?;
        Self::load_module(&bytes)
    }

    /// 自动定位 `assets/PawnIO` 目录
    pub fn locate_bin_dir() -> Option<PathBuf> {
        let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let candidates = [
            exe_dir.join("assets").join("PawnIO"),
            exe_dir.join("..").join("assets").join("PawnIO"),
            exe_dir.join("..").join("..").join("assets").join("PawnIO"),
            PathBuf::from("assets").join("PawnIO"),
        ];
        candidates.into_iter().find(|p| p.is_dir())
    }

    fn load_module(module_bytes: &[u8]) -> Result<Self, PawnIoError> {
        let handle = open_device(r"\\?\GLOBALROOT\Device\PawnIO")
            .or_else(|_| open_device(r"\\.\PawnIO"))?;

        let mut bytes_returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_LOAD_BINARY,
                Some(module_bytes.as_ptr() as *const _),
                module_bytes.len() as u32,
                None,
                0,
                Some(&mut bytes_returned),
                None,
            )
        };

        if let Err(e) = ok {
            unsafe { let _ = CloseHandle(handle); }
            return Err(PawnIoError::LoadFailed(e.code().0 as u32));
        }

        tracing::info!("PawnIO 模块加载成功 ({} bytes)", module_bytes.len());
        Ok(Self { handle })
    }

    /// 执行 PawnIO 模块导出函数，返回 `Vec<i64>`
    pub fn execute(&self, func_name: &str, inputs: &[i64], out_len: usize) -> Result<Vec<i64>, PawnIoError> {
        let mut req = vec![0u8; FUNCTION_NAME_BYTES + inputs.len() * 8];
        let name_bytes = func_name.as_bytes();
        let copy_len = name_bytes.len().min(FUNCTION_NAME_BYTES - 1);
        req[..copy_len].copy_from_slice(&name_bytes[..copy_len]);

        for (i, &val) in inputs.iter().enumerate() {
            let offset = FUNCTION_NAME_BYTES + i * 8;
            req[offset..offset + 8].copy_from_slice(&val.to_le_bytes());
        }

        let mut resp = vec![0u8; out_len * 8];
        let mut bytes_returned = 0u32;

        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_EXECUTE_FN,
                Some(req.as_ptr() as *const _),
                req.len() as u32,
                if resp.is_empty() { None } else { Some(resp.as_mut_ptr() as *mut _) },
                resp.len() as u32,
                Some(&mut bytes_returned),
                None,
            )
        };

        if let Err(e) = ok {
            return Err(PawnIoError::ExecFailed {
                func: func_name.to_string(),
                code: e.code().0 as u32,
            });
        }

        let count = (bytes_returned as usize / 8).min(out_len);
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let off = i * 8;
            let mut chunk = [0u8; 8];
            chunk.copy_from_slice(&resp[off..off + 8]);
            out.push(i64::from_le_bytes(chunk));
        }
        Ok(out)
    }
}

impl Drop for PawnIoDevice {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

fn open_device(path: &str) -> Result<HANDLE, PawnIoError> {
    let wide: Vec<u16> = OsStr::new(path).encode_wide().chain(std::iter::once(0)).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    };
    match handle {
        Ok(h) if h != INVALID_HANDLE_VALUE && !h.is_invalid() => Ok(h),
        _ => Err(PawnIoError::DeviceUnavailable),
    }
}
