//! Windows service: runs the host as SYSTEM in the console session, so the sign-in screen and
//! administrator prompts can be controlled. Installed only from Program Files.
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::Security::*;
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Services::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;

static STOP: AtomicBool = AtomicBool::new(false);
type Res = Result<(), Box<dyn std::error::Error>>;

/// The folder only SYSTEM and administrators can open.
pub fn data_dir() -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe.parent().unwrap_or(&exe).join("service-data"))
}

fn run(program: &str, args: &[&str]) -> Res {
    if Command::new(program).args(args).status()?.success() {
        Ok(())
    } else {
        Err(format!("{program} failed (run from an administrator prompt)").into())
    }
}

pub fn install(user_data: &std::path::Path) -> Res {
    let exe = std::env::current_exe()?;
    let protected = std::env::var_os("ProgramFiles").is_some_and(|p| exe.starts_with(p));
    if !protected {
        // A SYSTEM service must not run a file that a normal user can replace.
        return Err("copy tervia-connect.exe into C:\\Program Files\\Tervia Connect and run it from there".into());
    }
    if !user_data.join("password").exists() {
        return Err("set an unattended password first: --set-password".into());
    }
    let dir = data_dir()?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.to_string_lossy().into_owned();
    run("icacls", &[&path, "/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"])?;
    for name in ["password", "totp", "cloud-key", "options"] {
        if user_data.join(name).exists() {
            std::fs::copy(user_data.join(name), dir.join(name))?;
        }
    }
    let command = format!("\"{}\" --service", exe.display());
    run("sc", &["create", "TerviaConnect", "binPath=", &command, "start=", "auto"])?;
    run("sc", &["start", "TerviaConnect"])
}

pub fn uninstall() -> Res {
    let _ = run("sc", &["stop", "TerviaConnect"]);
    run("sc", &["delete", "TerviaConnect"])
}

/// Starts the host as SYSTEM inside the given session.
unsafe fn launch(session: u32) -> windows::core::Result<HANDLE> {
    let exe = std::env::current_exe().unwrap_or_default();
    let options = data_dir().and_then(|d| std::fs::read_to_string(d.join("options"))).unwrap_or_default();
    let flags: Vec<&str> = options.lines().filter(|l| l.starts_with("--") && !l.contains([' ', '"'])).collect();
    let mut command: Vec<u16> = format!("\"{}\" --service-host {}", exe.display(), flags.join(" ")).encode_utf16().chain([0]).collect();
    let (mut own, mut copy) = (HANDLE::default(), HANDLE::default());
    OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY, &mut own)?;
    let duplicated = DuplicateTokenEx(own, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut copy);
    let _ = CloseHandle(own);
    duplicated?;
    let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
    let startup = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desktop.as_mut_ptr()), ..Default::default() };
    let mut process = PROCESS_INFORMATION::default();
    let started = SetTokenInformation(copy, TokenSessionId, std::ptr::from_ref(&session).cast(), 4).and_then(|()| {
        CreateProcessAsUserW(copy, PCWSTR::null(), PWSTR(command.as_mut_ptr()), None, None, false, CREATE_NO_WINDOW, None, PCWSTR::null(), &startup, &mut process)
    });
    let _ = CloseHandle(copy);
    started?;
    let _ = CloseHandle(process.hThread);
    Ok(process.hProcess)
}

unsafe extern "system" fn control(code: u32, _: u32, _: *mut std::ffi::c_void, _: *mut std::ffi::c_void) -> u32 {
    if code == SERVICE_CONTROL_STOP || code == SERVICE_CONTROL_SHUTDOWN {
        STOP.store(true, SeqCst);
    }
    0
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    let Ok(handle) = RegisterServiceCtrlHandlerExW(w!("TerviaConnect"), Some(control), None) else { return };
    let report = |state| {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
            ..Default::default()
        };
        let _ = SetServiceStatus(handle, &status);
    };
    report(SERVICE_RUNNING);
    let mut child: Option<(HANDLE, u32)> = None;
    while !STOP.load(SeqCst) {
        let session = WTSGetActiveConsoleSessionId();
        let alive = child.is_some_and(|(p, s)| s == session && WaitForSingleObject(p, 0) == WAIT_TIMEOUT);
        if !alive {
            if let Some((p, _)) = child.take() {
                let _ = TerminateProcess(p, 0);
                let _ = CloseHandle(p);
            }
            child = launch(session).ok().map(|p| (p, session));
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    if let Some((p, _)) = child {
        let _ = TerminateProcess(p, 0);
        let _ = CloseHandle(p);
    }
    report(SERVICE_STOPPED);
}

pub fn dispatch() -> Res {
    let mut name: Vec<u16> = "TerviaConnect\0".encode_utf16().collect();
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr())? };
    Ok(())
}

/// Moves this thread to the desktop that currently receives input (normal, UAC or sign-in).
pub struct Desktop(Option<HDESK>);

impl Desktop {
    pub fn new() -> Self {
        Desktop(None)
    }
    pub fn follow(&mut self) {
        unsafe {
            let Ok(now) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(0x1000_0000)) else { return };
            if SetThreadDesktop(now).is_ok() {
                if let Some(old) = self.0.replace(now) {
                    let _ = CloseDesktop(old);
                }
            } else {
                let _ = CloseDesktop(now);
            }
        }
    }
}
