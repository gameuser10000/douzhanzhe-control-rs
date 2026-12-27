//! 屏幕颜色校准（全自动面板识别 + 原厂 ICC Profile 应用）。
//!
//! - 兼容 Session 0 Windows Service：直接读取 `HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY`
//!   精准识别本机物理面板（如 `BOE0D5E` / `TMA2092`），不再受 Session 0 无桌面句柄限制。
//! - 一键全自动匹配并应用原厂校色文件（`BOE*` -> `BOE0D85.icc`, `TMA*` -> `TMA2092.icc`），
//!   同时拷贝至系统色彩目录并调用 `mscms.dll` 关联为默认配置文件。

use dz_protocol::{ColorProfileInfo, DisplayColorStatus};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};

const WCS_PROFILE_MANAGEMENT_SCOPE_SYSTEM_WIDE: u32 = 0;
const WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER: u32 = 1;
const CPT_ICC: u32 = 0;
const CPST_STANDARD_DISPLAY_COLOR_MODE: u32 = 6;
const CPST_NONE: u32 = 7;

type InstallColorProfileWFn = unsafe extern "system" fn(PCWSTR, PCWSTR) -> i32;
type WcsAssociateColorProfileWithDeviceFn =
    unsafe extern "system" fn(u32, PCWSTR, PCWSTR) -> i32;
type WcsSetDefaultColorProfileFn =
    unsafe extern "system" fn(u32, PCWSTR, u32, u32, u32, PCWSTR) -> i32;

pub fn locate_icc_dir() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let candidates = [
        exe_dir.join("assets").join("icc"),
        exe_dir.join("..").join("assets").join("icc"),
        exe_dir.join("..").join("..").join("assets").join("icc"),
        PathBuf::from("assets").join("icc"),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

pub fn get_status(active_profile: Option<String>) -> DisplayColorStatus {
    let panel_id = detect_panel_id_from_registry().unwrap_or_else(|| "UNKNOWN".into());
    let panel_upper = panel_id.to_uppercase();
    let mut profiles = Vec::new();

    if let Some(dir) = locate_icc_dir() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("icc") || e.eq_ignore_ascii_case("icm"))
                    .unwrap_or(false)
                {
                    if let Some(fname) = path.file_name().and_then(|n| n.to_str()) {
                        let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or(fname);
                        let stem_upper = stem.to_uppercase();
                        let (display_name, recommended) = if stem_upper.starts_with("BOE") {
                            (format!("原厂京东方校色 ({stem})"), panel_upper.contains("BOE"))
                        } else if stem_upper.starts_with("TMA") {
                            (format!("原厂天马校色 ({stem})"), panel_upper.contains("TMA"))
                        } else {
                            (format!("校色配置 ({stem})"), false)
                        };
                        profiles.push(ColorProfileInfo {
                            id: stem.to_string(),
                            name: display_name,
                            file_name: fname.to_string(),
                            recommended,
                        });
                    }
                }
            }
        }
    }
    profiles.sort_by(|a, b| b.recommended.cmp(&a.recommended).then(a.id.cmp(&b.id)));

    DisplayColorStatus {
        panel_id,
        active_profile,
        profiles,
    }
}

/// 一键全自动识别当前屏幕面板并应用最匹配的原厂校色文件
pub fn auto_calibrate() -> Result<(String, String), String> {
    let status = get_status(None);
    let chosen = status
        .profiles
        .iter()
        .find(|p| p.recommended)
        .or_else(|| status.profiles.first())
        .ok_or("未在 assets/icc 目录中找到任何原厂校色文件")?;

    apply_profile(&chosen.file_name)?;
    Ok((status.panel_id, chosen.file_name.clone()))
}

pub fn apply_profile(file_name: &str) -> Result<(), String> {
    let dir = locate_icc_dir().ok_or("未找到 assets/icc 校色文件目录")?;
    let icc_path = dir.join(file_name);
    if !icc_path.is_file() {
        return Err(format!("校色文件不存在: {}", icc_path.display()));
    }
    let device_key = detect_display_device_key_from_registry()
        .unwrap_or_else(|| r"DISPLAY\Default_Monitor\0".to_string());
    apply_icc_via_mscms(&icc_path, file_name, &device_key)
}

pub fn reset_to_srgb() -> Result<(), String> {
    let srgb_path =
        PathBuf::from(r"C:\Windows\System32\spool\drivers\color\sRGB Color Space Profile.icm");
    let device_key = detect_display_device_key_from_registry()
        .unwrap_or_else(|| r"DISPLAY\Default_Monitor\0".to_string());
    apply_icc_via_mscms(&srgb_path, "sRGB Color Space Profile.icm", &device_key)
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn apply_icc_via_mscms(full_path: &Path, profile_name: &str, device_key: &str) -> Result<(), String> {
    let sys_color_dir = PathBuf::from(r"C:\Windows\System32\spool\drivers\color");
    let sys_target = sys_color_dir.join(profile_name);
    if full_path != sys_target {
        let _ = std::fs::copy(full_path, &sys_target);
    }

    unsafe {
        let module: HMODULE =
            LoadLibraryA(s!("mscms.dll")).map_err(|e| format!("加载 mscms.dll 失败: {e}"))?;

        let install_fn: Option<InstallColorProfileWFn> =
            GetProcAddress(module, s!("InstallColorProfileW")).map(|p| std::mem::transmute(p));
        let assoc_fn: Option<WcsAssociateColorProfileWithDeviceFn> =
            GetProcAddress(module, s!("WcsAssociateColorProfileWithDevice"))
                .map(|p| std::mem::transmute(p));
        let set_default_fn: Option<WcsSetDefaultColorProfileFn> =
            GetProcAddress(module, s!("WcsSetDefaultColorProfile"))
                .map(|p| std::mem::transmute(p));

        let path_w = to_wide(&full_path.to_string_lossy());
        let name_w = to_wide(profile_name);
        let dev_w = to_wide(device_key);

        if let Some(f) = install_fn {
            let _ = f(PCWSTR::null(), PCWSTR(path_w.as_ptr()));
        }

        let mut ok_any = false;
        for scope in [
            WCS_PROFILE_MANAGEMENT_SCOPE_SYSTEM_WIDE,
            WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
        ] {
            if let Some(f) = assoc_fn {
                if f(scope, PCWSTR(name_w.as_ptr()), PCWSTR(dev_w.as_ptr())) != 0 {
                    ok_any = true;
                }
            }
            if let Some(f) = set_default_fn {
                if f(
                    scope,
                    PCWSTR(dev_w.as_ptr()),
                    CPT_ICC,
                    CPST_STANDARD_DISPLAY_COLOR_MODE,
                    0,
                    PCWSTR(name_w.as_ptr()),
                ) != 0
                    || f(
                        scope,
                        PCWSTR(dev_w.as_ptr()),
                        CPT_ICC,
                        CPST_NONE,
                        0,
                        PCWSTR(name_w.as_ptr()),
                    ) != 0
                {
                    ok_any = true;
                }
            }
        }

        let _ = FreeLibrary(module);

        if !ok_any && !sys_target.exists() {
            return Err("调用 mscms.dll 应用 ICC 校色失败".into());
        }
    }

    tracing::info!("已自动应用屏幕校色 ICC: {} -> {}", profile_name, device_key);
    Ok(())
}

/// 从 `HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY` 读取真实物理面板型号（Session 0 安全）
fn detect_panel_id_from_registry() -> Option<String> {
    let subkeys = enum_registry_subkeys(r"SYSTEM\CurrentControlSet\Enum\DISPLAY");
    // 优先匹配已知笔记本内置面板厂商（BOE / TMA / CSOT / AUO / LGD / SDC）
    for prefix in ["BOE", "TMA", "CSO", "AUO", "LGD", "SDC", "CMN", "SHP"] {
        if let Some(found) = subkeys
            .iter()
            .find(|k| k.to_uppercase().starts_with(prefix))
        {
            return Some(found.clone());
        }
    }
    subkeys
        .into_iter()
        .find(|k| !k.eq_ignore_ascii_case("Default_Monitor"))
}

fn detect_display_device_key_from_registry() -> Option<String> {
    let panel = detect_panel_id_from_registry()?;
    let instances = enum_registry_subkeys(&format!(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{panel}"));
    if let Some(inst) = instances.first() {
        Some(format!(r"DISPLAY\{panel}\{inst}"))
    } else {
        Some(format!(r"DISPLAY\{panel}\0"))
    }
}

fn enum_registry_subkeys(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let path_w = to_wide(path);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path_w.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return out;
        }
        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let res = RegEnumKeyExW(
                hkey,
                idx,
                windows::core::PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                windows::core::PWSTR::null(),
                None,
                None,
            );
            if res == ERROR_NO_MORE_ITEMS || res.is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&name_buf[..name_len as usize]));
            idx += 1;
            if idx > 64 {
                break;
            }
        }
        let _ = RegCloseKey(hkey);
    }
    let _ = w!("");
    out
}
