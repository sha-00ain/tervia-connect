//! File manager, terminal and process tools. Terminal and processes need --allow-terminal.
use super::Host;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tervia_connect::Msg;

/// Runs a program for at most 15 seconds and returns up to 20,000 characters of output.
fn run(program: &str, args: &[&str], host: &Host) -> std::io::Result<String> {
    let path = host.data.join(format!("out-{}", super::hex(&super::random::<8>().map_err(std::io::Error::other)?)));
    let file = std::fs::File::create(&path)?;
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(file.try_clone()?).stderr(file).spawn()?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > Duration::from_secs(15) {
            child.kill()?;
            child.wait()?;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let text = String::from_utf8_lossy(&std::fs::read(&path)?).chars().take(20_000).collect();
    std::fs::remove_file(path)?;
    Ok(text)
}

pub fn handle(message: Msg, host: &Host) -> String {
    let windows = cfg!(windows);
    let terminal = host.has("--allow-terminal") && !host.view_only;
    let result = match message {
        Msg::MakeDir(p) | Msg::Delete(p) | Msg::Rename(p, _) if host.has("--no-files") || host.view_only => Ok(format!("x Not allowed: {p}")),
        Msg::MakeDir(p) => std::fs::create_dir(host.share.join(p)).map(|()| "x Folder created".into()),
        Msg::Delete(p) => {
            let path = host.share.join(p);
            // Folders are only removed when empty.
            if path.is_dir() { std::fs::remove_dir(path) } else { std::fs::remove_file(path) }.map(|()| "x Deleted".into())
        }
        Msg::Rename(from, to) => {
            let target = host.share.join(to);
            if target.exists() {
                Ok("x That name already exists".into())
            } else {
                std::fs::rename(host.share.join(from), target).map(|()| "x Renamed".into())
            }
        }
        Msg::SystemInfo => Ok(format!(
            "O OS: {} ({})\nCPU threads: {}\nComputer: {}\nTervia Connect {}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::thread::available_parallelism().map_or(0, |n| n.get()),
            std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "unknown".into()),
            env!("CARGO_PKG_VERSION")
        )),
        _ if !terminal => Ok("O Start the host with --allow-terminal to use this.".into()),
        Msg::Run(command) => {
            host.log(&format!("COMMAND {command}"));
            if windows { run("cmd", &["/C", &command], host) } else { run("sh", &["-c", &command], host) }.map(|t| format!("O {t}"))
        }
        Msg::Processes => if windows { run("tasklist", &[], host) } else { run("ps", &["-eo", "pid,comm,%mem", "--sort=-%mem"], host) }.map(|t| format!("O {t}")),
        Msg::Kill(pid) => {
            host.log(&format!("KILL {pid}"));
            let id = pid.to_string();
            if windows { run("taskkill", &["/F", "/PID", &id], host) } else { run("kill", &[&id], host) }.map(|t| format!("O Done. {t}"))
        }
        _ => Ok("x Unsupported".into()),
    };
    result.unwrap_or_else(|e| format!("x Failed: {e}"))
}
