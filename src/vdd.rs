//! Optional virtual display: the MIT-licensed Virtual Display Driver, downloaded on request.
//! https://github.com/VirtualDrivers/Virtual-Display-Driver
use sha2::{Digest, Sha256};
use std::io::Read;
use std::process::Command;
use windows::core::{w, HSTRING};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::HWND;

const URL: &str = "https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/download/26.12.3/VirtualDisplayDriver-x64.Driver.Only.zip";
const SHA256: &str = "9238068c6288e05445381e7bfb111d71e1a554d44f5f9293d5156d181c83c066";

pub fn install() -> Result<(), Box<dyn std::error::Error>> {
    let found = Command::new("pnputil").args(["/enum-devices", "/class", "Display"]).output()?;
    if String::from_utf8_lossy(&found.stdout).contains("Virtual Display Driver") {
        println!("The virtual display is already installed.");
        return Ok(());
    }
    let mut zip = Vec::new();
    ureq::get(URL).call()?.into_reader().take(20_000_000).read_to_end(&mut zip)?;
    let hash: String = Sha256::digest(&zip).iter().map(|b| format!("{b:02x}")).collect();
    if hash != SHA256 {
        return Err("the download does not match the expected SHA-256, nothing was installed".into());
    }
    let dir = std::env::temp_dir().join(format!("tervia-vdd-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    std::fs::write(dir.join("vdd.zip"), zip)?;
    let unzip = Command::new("powershell")
        .args(["-NoProfile", "-Command", "Expand-Archive -LiteralPath vdd.zip -DestinationPath ."])
        .current_dir(&dir)
        .status()?;
    if !unzip.success() {
        return Err("could not unpack the driver".into());
    }
    std::fs::create_dir_all("C:\\VirtualDisplayDriver")?;
    std::fs::copy(dir.join("vdd_settings.xml"), "C:\\VirtualDisplayDriver\\vdd_settings.xml")?;
    create_device(&HSTRING::from(dir.join("MttVDD.inf").as_os_str()))?;
    println!("Virtual display installed. Remove it in Device Manager under Display adapters.");
    Ok(())
}

/// Creates the root-enumerated device and binds the signed driver to it.
fn create_device(inf: &HSTRING) -> windows::core::Result<()> {
    let id: Vec<u8> = "Root\\MttVDD\0\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
    unsafe {
        let set = SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_DISPLAY), HWND::default())?;
        let mut data = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        let result = (|| {
            SetupDiCreateDeviceInfoW(set, w!("Display"), &GUID_DEVCLASS_DISPLAY, w!("Virtual Display Driver"), HWND::default(), DICD_GENERATE_ID, Some(&mut data))?;
            SetupDiSetDeviceRegistryPropertyW(set, &mut data, SPDRP_HARDWAREID, Some(&id))?;
            SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, Some(&data))?;
            let bound = UpdateDriverForPlugAndPlayDevicesW(HWND::default(), w!("Root\\MttVDD"), inf, INSTALLFLAG_FORCE, None);
            if bound.is_err() {
                // Do not leave a device without a driver behind.
                let _ = SetupDiCallClassInstaller(DIF_REMOVE, set, Some(&data));
            }
            bound
        })();
        let _ = SetupDiDestroyDeviceInfoList(set);
        result
    }
}
