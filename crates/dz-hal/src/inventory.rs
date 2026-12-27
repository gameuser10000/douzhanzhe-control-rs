//! 整机硬件清单：通过原生 COM WMI 只读查询，普通用户权限即可，零子进程。
//! 这里只返回原始字段，展示格式由前端 `lib/inventory.ts` 负责。

use serde_json::{Map, Value};
use windows::core::{BSTR, HSTRING, VARIANT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOLE_AUTHENTICATION_CAPABILITIES, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE, SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Wmi::{
    IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
};

struct Query {
    key: &'static str,
    namespace: &'static str,
    class: &'static str,
    props: &'static [&'static str],
    filter: &'static str,
}

const CIMV2: &str = r"root\cimv2";
const WMI: &str = r"root\wmi";
const STORAGE: &str = r"root\Microsoft\Windows\Storage";
const NEXT_TIMEOUT_MS: i32 = 10_000;

const QUERIES: &[Query] = &[
    Query { key: "system", namespace: CIMV2, class: "Win32_ComputerSystem", props: &["Manufacturer", "Model"], filter: "" },
    Query { key: "board", namespace: CIMV2, class: "Win32_BaseBoard", props: &["Manufacturer", "Product"], filter: "" },
    Query { key: "bios", namespace: CIMV2, class: "Win32_BIOS", props: &["Manufacturer", "SMBIOSBIOSVersion", "ReleaseDate"], filter: "" },
    Query { key: "os", namespace: CIMV2, class: "Win32_OperatingSystem", props: &["Caption", "Version", "OSArchitecture"], filter: "" },
    Query { key: "cpu", namespace: CIMV2, class: "Win32_Processor", props: &["Name", "NumberOfCores", "NumberOfLogicalProcessors", "MaxClockSpeed", "L2CacheSize", "L3CacheSize", "SocketDesignation"], filter: "" },
    Query { key: "memory", namespace: CIMV2, class: "Win32_PhysicalMemory", props: &["Manufacturer", "PartNumber", "Capacity", "Speed", "ConfiguredClockSpeed", "SMBIOSMemoryType", "FormFactor", "DeviceLocator", "BankLabel"], filter: "" },
    Query { key: "gpu", namespace: CIMV2, class: "Win32_VideoController", props: &["Name", "DriverVersion", "AdapterRAM", "PNPDeviceID", "CurrentHorizontalResolution", "CurrentVerticalResolution", "CurrentRefreshRate"], filter: "" },
    Query { key: "disk", namespace: STORAGE, class: "MSFT_PhysicalDisk", props: &["FriendlyName", "Size", "MediaType", "BusType", "HealthStatus", "FirmwareVersion"], filter: "" },
    Query { key: "volume", namespace: CIMV2, class: "Win32_LogicalDisk", props: &["DeviceID", "VolumeName", "Size", "FreeSpace", "FileSystem"], filter: "DriveType=3" },
    Query { key: "monitor", namespace: WMI, class: "WmiMonitorID", props: &["UserFriendlyName", "ManufacturerName", "ProductCodeID", "YearOfManufacture", "InstanceName"], filter: "" },
    Query { key: "monitorSize", namespace: WMI, class: "WmiMonitorBasicDisplayParams", props: &["MaxHorizontalImageSize", "MaxVerticalImageSize", "InstanceName"], filter: "" },
    Query { key: "network", namespace: CIMV2, class: "Win32_NetworkAdapter", props: &["Name", "NetConnectionID", "Speed", "PNPDeviceID", "NetConnectionStatus"], filter: "PhysicalAdapter=TRUE" },
    Query { key: "audio", namespace: CIMV2, class: "Win32_SoundDevice", props: &["Name", "PNPDeviceID"], filter: "" },
    Query { key: "battery", namespace: CIMV2, class: "Win32_Battery", props: &["Name", "DesignVoltage", "EstimatedChargeRemaining"], filter: "" },
    Query { key: "batteryFull", namespace: WMI, class: "BatteryFullChargedCapacity", props: &["FullChargedCapacity"], filter: "" },
    Query { key: "batteryCycle", namespace: WMI, class: "BatteryCycleCount", props: &["CycleCount"], filter: "" },
    Query { key: "pnp", namespace: CIMV2, class: "Win32_PnPEntity", props: &["Name", "PNPClass", "PNPDeviceID"], filter: "PNPClass='Camera' OR PNPClass='Image' OR PNPClass='Bluetooth' OR PNPClass='Keyboard' OR PNPClass='Mouse' OR PNPClass='Biometric' OR PNPClass='SecurityDevices' OR PNPClass='ComputeAccelerator'" },
];

/// 读取全部硬件类别。单个类别失败只会得到空数组，不影响其他类别。会阻塞，请勿在异步线程直接调用。
pub fn collect() -> Value {
    std::thread::spawn(|| unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = collect_on_com_thread();
        if initialized {
            CoUninitialize();
        }
        result
    })
    .join()
    .unwrap_or(Value::Null)
}

fn collect_on_com_thread() -> Value {
    let mut services: Vec<(&str, Option<IWbemServices>)> = Vec::new();
    let mut out = Map::new();
    for q in QUERIES {
        if !services.iter().any(|(ns, _)| *ns == q.namespace) {
            let svc = connect(q.namespace)
                .map_err(|e| tracing::warn!("连接 WMI {} 失败: {e}", q.namespace))
                .ok();
            services.push((q.namespace, svc));
        }
        let svc = services.iter().find(|(ns, _)| *ns == q.namespace).and_then(|(_, s)| s.as_ref());
        let rows = svc
            .and_then(|svc| {
                run_query(svc, q)
                    .map_err(|e| tracing::warn!("WMI 查询 {} 失败: {e}", q.class))
                    .ok()
            })
            .unwrap_or_default();
        out.insert(q.key.to_string(), Value::Array(rows));
    }
    Value::Object(out)
}

fn connect(namespace: &str) -> windows::core::Result<IWbemServices> {
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let empty = BSTR::new();
        let svc =
            locator.ConnectServer(&BSTR::from(namespace), &empty, &empty, &empty, 0, &empty, None)?;
        impersonate(&svc);
        Ok(svc)
    }
}

fn impersonate<P>(proxy: P)
where
    P: windows::core::Param<windows::core::IUnknown>,
{
    unsafe {
        let _ = CoSetProxyBlanket(
            proxy,
            10, // RPC_C_AUTHN_WINNT
            0,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOLE_AUTHENTICATION_CAPABILITIES(0),
        );
    }
}

fn run_query(svc: &IWbemServices, q: &Query) -> windows::core::Result<Vec<Value>> {
    let mut wql = format!("SELECT {} FROM {}", q.props.join(","), q.class);
    if !q.filter.is_empty() {
        wql.push_str(" WHERE ");
        wql.push_str(q.filter);
    }
    let mut rows = Vec::new();
    unsafe {
        let rs = svc.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(wql),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?;
        impersonate(&rs);
        loop {
            let mut objs = [None];
            let mut returned = 0u32;
            rs.Next(NEXT_TIMEOUT_MS, &mut objs, &mut returned).ok()?;
            let Some(obj) = objs[0].take().filter(|_| returned > 0) else {
                break;
            };
            let mut row = Map::new();
            for prop in q.props {
                let mut v = VARIANT::default();
                let value = match obj.Get(&HSTRING::from(*prop), 0, &mut v, None, None) {
                    Ok(()) => variant_to_json(&v),
                    Err(_) => Value::Null,
                };
                row.insert((*prop).to_string(), value);
            }
            rows.push(Value::Object(row));
        }
    }
    Ok(rows)
}

/// 与 Win32 `VARIANT` 内存布局一致（x64）
#[repr(C)]
struct RawVariant {
    vt: u16,
    reserved: [u16; 3],
    data: u64,
    pad: u64,
}

fn variant_to_json(v: &VARIANT) -> Value {
    const VT_ARRAY_I4: u16 = 0x2000 | 3;
    unsafe {
        let raw = &*(v.as_raw() as *const _ as *const RawVariant);
        match raw.vt {
            2 => Value::from(raw.data as i16),
            3 => Value::from(raw.data as i32),
            11 => Value::from(raw.data as i16 != 0),
            17 => Value::from(raw.data as u8),
            19 => Value::from(raw.data as u32),
            8 if raw.data != 0 => {
                let ptr = raw.data as *const u16;
                let len = (0..).take_while(|&i| *ptr.add(i) != 0).count();
                Value::from(String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)).trim())
            }
            VT_ARRAY_I4 if raw.data != 0 => i32_array(raw.data as *const SAFEARRAY),
            _ => Value::Null,
        }
    }
}

unsafe fn i32_array(psa: *const SAFEARRAY) -> Value {
    let (Ok(lo), Ok(hi)) = (SafeArrayGetLBound(psa, 1), SafeArrayGetUBound(psa, 1)) else {
        return Value::Null;
    };
    let mut data = std::ptr::null_mut();
    if hi < lo || SafeArrayAccessData(psa, &mut data).is_err() {
        return Value::Null;
    }
    let items = std::slice::from_raw_parts(data as *const i32, (hi - lo + 1) as usize).to_vec();
    let _ = SafeArrayUnaccessData(psa);
    Value::from(items)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_basic_hardware_as_normal_user() {
        let started = std::time::Instant::now();
        let v = super::collect();
        for (key, rows) in v.as_object().expect("应返回对象") {
            println!("{key}: {} 项", rows.as_array().map_or(0, Vec::len));
        }
        println!("耗时 {:?}", started.elapsed());
        assert!(v["cpu"][0]["Name"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(v["cpu"][0]["NumberOfCores"].as_i64().unwrap_or(0) > 0);
        assert!(v["memory"][0]["Capacity"].as_str().is_some_and(|s| s.parse::<u64>().is_ok()));
    }
}
