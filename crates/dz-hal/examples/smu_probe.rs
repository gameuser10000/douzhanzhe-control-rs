use dz_hal::pawnio::PawnIoDevice;
use dz_hal::ryzen_smu::RyzenSmuController;
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/PawnIO"));
    let _dev = PawnIoDevice::load_module_from_file(&dir.join("RyzenSMU.bin")).expect("load RyzenSMU.bin");
    let smu = RyzenSmuController::open(&dir).expect("open RyzenSmuController");
    println!("{:#?}", smu.get_fmax_status(None));

    if let Ok(tbl) = PawnIoDevice::load_module_from_file(&dir.join("RyzenSMU.bin"))
        .and_then(|dev| { let _ = dev.execute("ioctl_resolve_pm_table", &[], 2)?; let _ = dev.execute("ioctl_update_pm_table", &[], 0)?; Ok(dev) })
        .and_then(|dev| dev.execute("ioctl_read_pm_table", &[], 128))
    {
        let f = |i: usize| -> f32 {
            let raw = tbl.get(i / 2).copied().unwrap_or(0) as u64;
            let bits = if i % 2 == 0 { raw & 0xFFFF_FFFF } else { raw >> 32 };
            f32::from_bits(bits as u32)
        };
        let mut s = String::new();
        for i in 16..72 {
            let v = f(i);
            if v > 0.5 && v < 6.0 {
                s.push_str(&format!("f{}={:.3} ", i, v));
            }
        }
        println!("PM clocks: {}", s);
    }
}
