//! Installs the latest GitHub release after checking it against the release's checksum list.
use sha2::{Digest, Sha256};
use std::io::Read;

fn get(url: &str, limit: u64) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut body = Vec::new();
    ureq::get(url).set("User-Agent", "tervia-connect").call()?.into_reader().take(limit).read_to_end(&mut body)?;
    Ok(body)
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let repo = option_env!("GITHUB_REPOSITORY").ok_or("this build does not know its repository")?;
    let release: serde_json::Value = serde_json::from_slice(&get(&format!("https://api.github.com/repos/{repo}/releases/latest"), 1_000_000)?)?;
    let latest = release["tag_name"].as_str().ok_or("no release found")?.trim_start_matches('v');
    let number = |v: &str| v.split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    if number(latest) <= number(env!("CARGO_PKG_VERSION")) {
        println!("Already up to date.");
        return Ok(());
    }
    let asset = |wanted: &dyn Fn(&str) -> bool| {
        release["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(wanted))
    };
    let setup = asset(&|n| n.starts_with("TerviaConnect-Setup-") && n.ends_with(".exe")).ok_or("the release has no installer")?;
    let sums = asset(&|n| n == "SHA256SUMS.txt").ok_or("the release has no checksums")?;
    let name = setup["name"].as_str().ok_or("bad asset")?;
    let list = String::from_utf8(get(sums["browser_download_url"].as_str().ok_or("bad asset")?, 100_000)?)?;
    let file = get(setup["browser_download_url"].as_str().ok_or("bad asset")?, 200_000_000)?;
    let hash: String = Sha256::digest(&file).iter().map(|b| format!("{b:02x}")).collect();
    if !list.lines().any(|l| l.starts_with(&hash) && l.ends_with(name)) {
        return Err("checksum mismatch, nothing was installed".into());
    }
    let path = std::env::temp_dir().join(format!("tervia-setup-{}.exe", std::process::id()));
    std::fs::write(&path, file)?;
    std::process::Command::new(path).arg("/SILENT").spawn()?;
    Ok(())
}
