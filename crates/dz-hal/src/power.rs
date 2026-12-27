//! 原生 Windows 微软官方电源计划管理（`powrprof.dll`）。
//! 按官方 GUID + FriendlyName 识别微软标准电源方案（节能 / 平衡 / 高性能 / 卓越性能），
//! 既兼容原生 GUID，也兼容 `powercfg -duplicatescheme` 生成的新 GUID，同时过滤第三方自定义计划。

use dz_protocol::{PowerPlan, PowerSchemeInfo};
use windows::core::GUID;
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, HLOCAL, LocalFree};
use windows::Win32::System::Power::{
    PowerEnumerate, PowerGetActiveScheme, PowerReadACValueIndex, PowerReadFriendlyName, PowerSetActiveScheme,
    PowerWriteACValueIndex, PowerWriteDCValueIndex, ACCESS_SCHEME,
};

const GUID_POWER_SAVER: GUID = GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a);
const GUID_BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const GUID_HIGH_PERF: GUID = GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c);
const GUID_ULTIMATE_PERF: GUID = GUID::from_u128(0xe9a42b02_d5df_448d_aa00_03f14749eb61);

// 处理器电源管理子组 & 核心停用最大核心数 (CPMAXCORES)
const GUID_PROCESSOR_SUBGROUP: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
const GUID_CPMAXCORES: GUID = GUID::from_u128(0xea062031_0e34_4ff1_9b6d_eb1059334028);

fn classify_ms_scheme(guid: GUID, raw_name: &str) -> Option<(u8, &'static str)> {
    let lower = raw_name.trim().to_lowercase();
    if guid == GUID_POWER_SAVER || lower == "节能" || lower == "power saver" {
        return Some((0, "节能"));
    }
    if guid == GUID_BALANCED || lower == "平衡" || lower == "balanced" {
        return Some((1, "平衡"));
    }
    if guid == GUID_HIGH_PERF || lower == "高性能" || lower == "high performance" {
        return Some((2, "高性能"));
    }
    if guid == GUID_ULTIMATE_PERF || lower == "卓越性能" || lower == "ultimate performance" {
        return Some((3, "卓越性能"));
    }
    None
}

fn get_active_guid() -> Option<GUID> {
    unsafe {
        let mut ptr: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut ptr).is_ok() && !ptr.is_null() {
            let active = *ptr;
            let _ = LocalFree(HLOCAL(ptr as _));
            return Some(active);
        }
    }
    None
}

pub fn get_active_power_plan() -> PowerPlan {
    if let Some(active) = get_active_guid() {
        let name = read_friendly_name(&active).unwrap_or_default();
        if let Some((rank, _)) = classify_ms_scheme(active, &name) {
            return match rank {
                0 => PowerPlan::PowerSaver,
                2 | 3 => PowerPlan::HighPerformance,
                _ => PowerPlan::Balanced,
            };
        }
    }
    PowerPlan::Balanced
}

pub fn set_active_power_plan(plan: PowerPlan) -> Result<(), String> {
    let guid = match plan {
        PowerPlan::Balanced => GUID_BALANCED,
        PowerPlan::HighPerformance => GUID_HIGH_PERF,
        PowerPlan::PowerSaver => GUID_POWER_SAVER,
    };
    set_active_guid(guid)
}

pub fn set_active_power_scheme_by_guid(guid_str: &str) -> Result<(), String> {
    let guid = parse_guid(guid_str).ok_or_else(|| format!("无效电源方案 GUID: {guid_str}"))?;
    set_active_guid(guid)
}

fn set_active_guid(guid: GUID) -> Result<(), String> {
    unsafe {
        PowerSetActiveScheme(None, Some(&guid))
            .ok()
            .map_err(|e| format!("PowerSetActiveScheme 失败: {e}"))
    }
}

/// 读取当前电源方案（插电）的 CPMAXCORES
fn get_max_active_cores_pct() -> Option<u32> {
    let active = get_active_guid()?;
    let mut value = 0u32;
    unsafe {
        PowerReadACValueIndex(
            None,
            Some(&active),
            Some(&GUID_PROCESSOR_SUBGROUP),
            Some(&GUID_CPMAXCORES),
            &mut value,
        )
        .is_ok()
        .then_some(value)
    }
}

/// CPMAXCORES 按电源方案分别保存，切换方案后需要同步；已一致时不写入。返回是否发生写入
pub fn sync_max_active_cores_pct(pct: u32) -> Result<bool, String> {
    if get_max_active_cores_pct() == Some(pct.clamp(5, 100)) {
        return Ok(false);
    }
    set_max_active_cores_pct(pct).map(|()| true)
}

/// 通过原生 powrprof.dll 写入当前电源方案的 CPMAXCORES（1..=100%），实时限制最大活跃核心数
pub fn set_max_active_cores_pct(pct: u32) -> Result<(), String> {
    let clamped = pct.clamp(5, 100);
    let active = get_active_guid().ok_or("无法获取当前激活的电源方案")?;
    unsafe {
        PowerWriteACValueIndex(
            None,
            &active,
            Some(&GUID_PROCESSOR_SUBGROUP),
            Some(&GUID_CPMAXCORES),
            clamped,
        )
        .ok()
        .map_err(|e| format!("写入 AC 最大核心数失败: {e}"))?;

        let _ = PowerWriteDCValueIndex(
            None,
            &active,
            Some(&GUID_PROCESSOR_SUBGROUP),
            Some(&GUID_CPMAXCORES),
            clamped,
        );

        PowerSetActiveScheme(None, Some(&active))
            .ok()
            .map_err(|e| format!("刷新电源方案失败: {e}"))?;
    }
    tracing::info!("已通过 powrprof 限制最大活跃核心数百分比: {}%", clamped);
    Ok(())
}

/// 枚举系统中所有微软官方标准电源方案（按 节能 → 平衡 → 高性能 → 卓越性能 排序并按名称去重）
pub fn list_power_schemes() -> Vec<PowerSchemeInfo> {
    let active = get_active_guid();
    let mut matched: Vec<(u8, PowerSchemeInfo)> = Vec::new();
    let mut idx = 0u32;

    loop {
        let mut guid = GUID::zeroed();
        let mut size = std::mem::size_of::<GUID>() as u32;
        let err = unsafe {
            PowerEnumerate(
                None,
                None,
                None,
                ACCESS_SCHEME,
                idx,
                Some(&mut guid as *mut GUID as *mut u8),
                &mut size,
            )
        };
        if err == ERROR_NO_MORE_ITEMS || err.is_err() {
            break;
        }

        let raw_name = read_friendly_name(&guid).unwrap_or_default();
        if let Some((rank, label)) = classify_ms_scheme(guid, &raw_name) {
            let is_active = active == Some(guid);
            if let Some(pos) = matched.iter().position(|(r, _)| *r == rank) {
                // 若存在同名重复项，优先保留当前激活的那个
                if is_active {
                    matched[pos] = (
                        rank,
                        PowerSchemeInfo {
                            guid: format_guid(&guid),
                            name: label.to_string(),
                            active: true,
                        },
                    );
                }
            } else {
                matched.push((
                    rank,
                    PowerSchemeInfo {
                        guid: format_guid(&guid),
                        name: label.to_string(),
                        active: is_active,
                    },
                ));
            }
        }

        idx += 1;
        if idx > 64 {
            break;
        }
    }

    matched.sort_by_key(|(rank, _)| *rank);
    matched.into_iter().map(|(_, info)| info).collect()
}

fn read_friendly_name(guid: &GUID) -> Option<String> {
    unsafe {
        let mut size = 0u32;
        let _ = PowerReadFriendlyName(None, Some(guid), None, None, None, &mut size);
        if size < 2 || size > 4096 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if PowerReadFriendlyName(None, Some(guid), None, None, Some(buf.as_mut_ptr()), &mut size)
            .is_err()
        {
            return None;
        }
        let u16s: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        Some(String::from_utf16_lossy(&u16s))
    }
}

fn format_guid(g: &GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7],
    )
}

fn parse_guid(s: &str) -> Option<GUID> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return None;
    }
    let v = u128::from_str_radix(&hex, 16).ok()?;
    Some(GUID::from_u128(v))
}
