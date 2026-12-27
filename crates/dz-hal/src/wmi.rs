//! WMI ACPI `MICommonInterface` 原生 COM 接口（零 PowerShell 子进程）。
//!
//! 1. 调用 `CoInitializeSecurity` 满足 `root\WMI` ACPI 类的 COM 认证要求；
//! 2. 通过 `CreateInstanceEnum("MICommonInterface")` 动态获取真实 `__RELPATH`（不再写死 `MIFS_0`）；
//! 3. 通过 `IWbemServices::ExecMethod` + `SAFEARRAY(VT_UI1, 32)` 直接调用 `MiInterface`。

use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{w, BSTR, Interface, VARIANT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket,
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOLE_AUTHENTICATION_CAPABILITIES,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayCreateVector, SafeArrayDestroy, SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{VT_ARRAY, VT_BSTR, VT_UI1};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
};

#[repr(C)]
struct RawVariant {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    ptr: *mut std::ffi::c_void,
    _pad: usize,
}

#[derive(Debug, Default, Clone)]
struct WmiCache {
    thermal_mode: u8,
    gpu_mode: u8,
    fn_lock: bool,
    touchpad_lock: bool,
    updated_at: Option<Instant>,
}

pub struct WmiAcpiController {
    instance_path: Option<String>,
    init_error: String,
    cache: Mutex<WmiCache>,
    com_lock: Mutex<()>,
}

impl WmiAcpiController {
    pub fn probe() -> Self {
        let (instance_path, init_error) = match discover_mi_instance_path() {
            Ok(path) => {
                tracing::info!("WMI MICommonInterface 就绪: {}", path);
                (Some(path), String::new())
            }
            Err(e) => {
                tracing::warn!("WMI MICommonInterface 探测失败: {}", e);
                (None, e)
            }
        };

        let ctrl = Self {
            instance_path,
            init_error,
            cache: Mutex::new(WmiCache::default()),
            com_lock: Mutex::new(()),
        };
        if ctrl.is_available() {
            ctrl.refresh_cache();
        }
        ctrl
    }

    pub fn is_available(&self) -> bool {
        self.instance_path.is_some()
    }

    pub fn build_payload(is_set: bool, method_id: u8, arg0: u8, arg1: u8) -> [u8; 32] {
        let mut buf = [0u8; 32];
        buf[1] = if is_set { 251 } else { 250 };
        buf[3] = method_id;
        buf[4] = arg0;
        buf[5] = arg1;
        buf
    }

    fn invoke_mi_interface(&self, input: [u8; 32]) -> Result<[u8; 32], String> {
        let Some(ref path) = self.instance_path else {
            return Err(format!("WMI MICommonInterface 不可用: {}", self.init_error));
        };
        let _guard = self.com_lock.lock().unwrap();
        exec_mi_interface_com(path, input)
    }

    pub fn refresh_cache(&self) {
        if !self.is_available() {
            return;
        }
        let thermal = self
            .invoke_mi_interface(Self::build_payload(false, 8, 0, 0))
            .map(|r| r[4])
            .ok();
        let gpu = self
            .invoke_mi_interface(Self::build_payload(false, 9, 0, 0))
            .map(|r| r[4])
            .ok();
        let fn_lock = self
            .invoke_mi_interface(Self::build_payload(false, 11, 0, 0))
            .map(|r| r[4] != 0)
            .ok();
        let tp_lock = self
            .invoke_mi_interface(Self::build_payload(false, 12, 0, 0))
            .map(|r| r[4] != 0)
            .ok();

        let mut c = self.cache.lock().unwrap();
        if let Some(v) = thermal {
            c.thermal_mode = v;
        }
        if let Some(v) = gpu {
            c.gpu_mode = v;
        }
        if let Some(v) = fn_lock {
            c.fn_lock = v;
        }
        if let Some(v) = tp_lock {
            c.touchpad_lock = v;
        }
        c.updated_at = Some(Instant::now());
    }

    pub fn set_thermal_mode(&self, mode: u8) -> Result<(), String> {
        let payload = Self::build_payload(true, 8, mode, 0);
        self.invoke_mi_interface(payload)?;
        let mut c = self.cache.lock().unwrap();
        c.thermal_mode = mode;
        c.updated_at = Some(Instant::now());
        Ok(())
    }

    pub fn set_gpu_mode(&self, mode: u8) -> Result<(), String> {
        let payload = Self::build_payload(true, 9, mode, 0);
        self.invoke_mi_interface(payload)?;
        let mut c = self.cache.lock().unwrap();
        c.gpu_mode = mode;
        c.updated_at = Some(Instant::now());
        Ok(())
    }

    pub fn set_fn_lock(&self, enabled: bool) -> Result<(), String> {
        let payload = Self::build_payload(true, 11, u8::from(enabled), 0);
        self.invoke_mi_interface(payload)?;
        self.cache.lock().unwrap().fn_lock = enabled;
        Ok(())
    }

    pub fn set_touchpad_lock(&self, locked: bool) -> Result<(), String> {
        let payload = Self::build_payload(true, 12, u8::from(locked), 0);
        self.invoke_mi_interface(payload)?;
        self.cache.lock().unwrap().touchpad_lock = locked;
        Ok(())
    }

    pub fn set_fan_manual(&self, fan_type: u8, enable: bool) -> Result<(), String> {
        let payload = Self::build_payload(true, 20, fan_type, u8::from(enable));
        self.invoke_mi_interface(payload).map(|_| ())
    }

    pub fn set_fan_speed(&self, fan_type: u8, speed_rpm100: u8) -> Result<(), String> {
        let payload = Self::build_payload(true, 21, fan_type, speed_rpm100);
        self.invoke_mi_interface(payload).map(|_| ())
    }

    pub fn cached_snapshot(&self) -> (u8, u8, bool, bool) {
        // 纯内存 O(1) 读取缓存，绝不在遥测热路径同步阻塞 WMI COM 调用
        let c = self.cache.lock().unwrap();
        (c.thermal_mode, c.gpu_mode, c.fn_lock, c.touchpad_lock)
    }
}

fn connect_wmi_service() -> Result<IWbemServices, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOLE_AUTHENTICATION_CAPABILITIES(0),
            None,
        );

        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("CoCreateInstance WbemLocator 失败: {e}"))?;

        let svc = locator
            .ConnectServer(
                &BSTR::from(r"root\WMI"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
            .map_err(|e| format!("ConnectServer root\\WMI 失败: {e}"))?;

        let _ = CoSetProxyBlanket(
            &svc,
            10, // RPC_C_AUTHN_WINNT
            0,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOLE_AUTHENTICATION_CAPABILITIES(0),
        );
        Ok(svc)
    }
}

/// 动态枚举 `root\WMI` 下的 `MICommonInterface` 实例并提取其 `__RELPATH`（失败时回退 MIFS_0）
fn discover_mi_instance_path() -> Result<String, String> {
    let svc = connect_wmi_service()?;
    unsafe {
        if let Ok(enumerator) = svc.CreateInstanceEnum(
            &BSTR::from("MICommonInterface"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) {
            // 必须同时在枚举器代理上设置 Impersonation，否则 Next() 会报 0x80041003
            let _ = CoSetProxyBlanket(
                &enumerator,
                10, // RPC_C_AUTHN_WINNT
                0,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOLE_AUTHENTICATION_CAPABILITIES(0),
            );

            let mut objs = [None];
            let mut returned = 0u32;
            if enumerator
                .Next(WBEM_INFINITE, &mut objs, &mut returned)
                .is_ok()
                && returned > 0
            {
                if let Some(obj) = objs[0].as_ref() {
                    let mut relpath_var = VARIANT::default();
                    if obj
                        .Get(w!("__RELPATH"), 0, &mut relpath_var, None, None)
                        .is_ok()
                    {
                        let raw = relpath_var.as_raw() as *const _ as *const RawVariant;
                        if (*raw).vt == VT_BSTR.0 && !(*raw).ptr.is_null() {
                            let bstr_ptr = (*raw).ptr as *const u16;
                            let mut len = 0usize;
                            while *bstr_ptr.add(len) != 0 {
                                len += 1;
                            }
                            let path =
                                String::from_utf16_lossy(std::slice::from_raw_parts(bstr_ptr, len));
                            if !path.is_empty() {
                                return Ok(path);
                            }
                        }
                    }
                }
            }
        }

        // 回退：直接探测联想斗战者标准路径 ACPI\\PNP0C14\\MIFS_0
        let fallback = r"MICommonInterface.InstanceName='ACPI\\PNP0C14\\MIFS_0'";
        let mut obj: Option<IWbemClassObject> = None;
        svc.GetObject(
            &BSTR::from(fallback),
            Default::default(),
            None,
            Some(&mut obj),
            None,
        )
        .map_err(|e| format!("探测 MICommonInterface 失败（需管理员权限）: {e}"))?;
        if obj.is_some() {
            Ok(fallback.to_string())
        } else {
            Err("未找到 MICommonInterface 实例".into())
        }
    }
}

fn exec_mi_interface_com(instance_path: &str, input: [u8; 32]) -> Result<[u8; 32], String> {
    let svc = connect_wmi_service()?;
    unsafe {
        let class_name = BSTR::from("MICommonInterface");
        let mut class_obj: Option<IWbemClassObject> = None;
        svc.GetObject(
            &class_name,
            Default::default(),
            None,
            Some(&mut class_obj),
            None,
        )
        .map_err(|e| format!("获取 MICommonInterface 类定义失败: {e}"))?;
        let class_obj = class_obj.ok_or("MICommonInterface 类为空")?;

        let mut in_params_def: Option<IWbemClassObject> = None;
        class_obj
            .GetMethod(w!("MiInterface"), 0, &mut in_params_def, std::ptr::null_mut())
            .map_err(|e| format!("获取 MiInterface 方法签名失败: {e}"))?;
        let in_params_def = in_params_def.ok_or("MiInterface 输入参数定义为空")?;

        let in_instance = in_params_def
            .SpawnInstance(0)
            .map_err(|e| format!("SpawnInstance 失败: {e}"))?;

        let psa = SafeArrayCreateVector(VT_UI1, 0, 32);
        if psa.is_null() {
            return Err("SafeArrayCreateVector 失败".into());
        }
        let mut raw_ptr = std::ptr::null_mut();
        if SafeArrayAccessData(psa, &mut raw_ptr).is_err() {
            let _ = SafeArrayDestroy(psa);
            return Err("SafeArrayAccessData 失败".into());
        }
        std::ptr::copy_nonoverlapping(input.as_ptr(), raw_ptr as *mut u8, 32);
        let _ = SafeArrayUnaccessData(psa);

        let variant = VARIANT::default();
        let raw_var = variant.as_raw() as *const _ as *mut RawVariant;
        (*raw_var).vt = (VT_ARRAY | VT_UI1).0;
        (*raw_var).ptr = psa as *mut std::ffi::c_void;

        let put_res = in_instance.Put(w!("InData"), 0, &variant, 0);
        put_res.map_err(|e| format!("写入 InData 参数失败: {e}"))?;

        let obj_path = BSTR::from(instance_path);
        let method_name = BSTR::from("MiInterface");
        let mut out_params: Option<IWbemClassObject> = None;
        svc.ExecMethod(
            &obj_path,
            &method_name,
            Default::default(),
            None,
            &in_instance,
            Some(&mut out_params),
            None,
        )
        .map_err(|e| format!("ExecMethod MiInterface 失败: {e}"))?;

        let mut output = [0u8; 32];
        if let Some(out_obj) = out_params {
            let mut out_var = VARIANT::default();
            if out_obj
                .Get(w!("OutData"), 0, &mut out_var, None, None)
                .is_ok()
            {
                let out_raw = out_var.as_raw() as *const _ as *const RawVariant;
                if (*out_raw).vt == (VT_ARRAY | VT_UI1).0 && !(*out_raw).ptr.is_null() {
                    let out_psa = (*out_raw).ptr as *mut windows::Win32::System::Com::SAFEARRAY;
                    let mut out_ptr = std::ptr::null_mut();
                    if SafeArrayAccessData(out_psa, &mut out_ptr).is_ok() {
                        std::ptr::copy_nonoverlapping(
                            out_ptr as *const u8,
                            output.as_mut_ptr(),
                            32,
                        );
                        let _ = SafeArrayUnaccessData(out_psa);
                    }
                }
            }
        }
        let _ = svc.as_raw();
        Ok(output)
    }
}
