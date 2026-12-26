//! uv makes venvs, brings Pythons and packages. Where the system has none,
//! one of our own is taken from PyPI (the program is in its wheel).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::Digest;

use crate::proc::{Step, find};
use crate::t;

fn own() -> PathBuf {
    crate::os::own_bin().join(if cfg!(windows) { "uv.exe" } else { "uv" })
}

/// The system's, or where ours is (or will be).
pub fn path() -> PathBuf {
    find("uv").unwrap_or_else(own)
}

pub fn missing() -> bool {
    find("uv").is_none()
}

/// Steps that run it, with getting it first when it isn't there.
pub fn with(mut steps: Vec<Step>) -> Vec<Step> {
    if missing() {
        steps.insert(0, Step::make(t("Скачать uv (около 20 МБ)", "Download uv (about 20 MB)"), get));
    }
    steps
}

/// The wheel's name ends with it.
fn wheel() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "-win_amd64.whl",
        ("windows", "aarch64") => "-win_arm64.whl",
        ("macos", "x86_64") => "_x86_64.whl",
        ("macos", "aarch64") => "_arm64.whl",
        // (Linked statically: for any Linux.)
        ("linux", "x86_64") => "-musllinux_1_1_x86_64.whl",
        ("linux", "aarch64") => "musllinux_1_1_aarch64.whl",
        _ => return None,
    })
}

fn pick(json: &serde_json::Value, end: &str) -> Option<(String, String)> {
    let mac = std::env::consts::OS == "macos";
    json["urls"].as_array()?.iter().find_map(|f| {
        let name = f["filename"].as_str()?;
        (name.ends_with(end) && name.contains("macosx") == mac && f["yanked"] != true).then_some(())?;
        Some((f["url"].as_str()?.into(), f["digests"]["sha256"].as_str()?.into()))
    })
}

pub fn get() -> Result<(), String> {
    if !missing() {
        return Ok(());
    }
    let end = wheel().ok_or(super::NO_UV)?;
    let (url, sum) = pick(&super::get("https://pypi.org/pypi/uv/json")?, end).ok_or(super::NO_UV)?;
    let e = |e: ureq::Error| format!("uv: {e}");
    let a: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(20))).timeout_global(Some(Duration::from_secs(1800))).build().into();
    let zip = a.get(&url).call().map_err(e)?.body_mut().with_config().limit(200_000_000).read_to_vec().map_err(e)?;
    let got: String = sha2::Sha256::digest(&zip).iter().map(|b| format!("{b:02x}")).collect();
    if got != sum {
        return Err(t("uv скачался с ошибкой: не сошлась контрольная сумма", "uv came broken: its checksum is wrong").into());
    }
    unpack(&zip, &own())
}

fn unpack(zip: &[u8], to: &Path) -> Result<(), String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| e.to_string())?;
    let end = format!("/scripts/{}", to.file_name().unwrap_or_default().to_string_lossy());
    let name = z.file_names().find(|n| n.ends_with(&end)).map(String::from).ok_or(super::NO_UV)?;
    let mut b = Vec::new();
    z.by_name(&name).map_err(|e| e.to_string())?.read_to_end(&mut b).map_err(|e| e.to_string())?;
    let e = |e: std::io::Error| format!("{}: {e}", to.display());
    std::fs::create_dir_all(to.parent().unwrap_or(to)).map_err(e)?;
    // (Whole or not at all; two at once don't write to one file.)
    let part = to.with_file_name(format!("uv-{}.part", std::process::id()));
    std::fs::write(&part, b).map_err(e)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).map_err(e)?;
    }
    std::fs::rename(&part, to).map_err(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn picks_and_unpacks() {
        let f = |n: &str| serde_json::json!({"filename": n, "url": format!("https://x/{n}"), "digests": {"sha256": n}, "yanked": false});
        let all = ["linux_armv6l", "macosx_10_12_x86_64", "macosx_11_0_arm64", "manylinux2014_aarch64.manylinux_2_17_aarch64.musllinux_1_1_aarch64", "manylinux2014_x86_64.manylinux_2_17_x86_64", "musllinux_1_1_x86_64", "win32", "win_amd64", "win_arm64"];
        let j = serde_json::json!({"urls": all.iter().map(|n| f(&format!("uv-1-py3-none-{n}.whl"))).collect::<Vec<_>>()});
        let (url, _) = pick(&j, wheel().unwrap()).unwrap();
        assert!(url.contains(match std::env::consts::OS { "windows" => "win_a", "macos" => "macosx", _ => "musllinux" }), "{url}");
        assert!(url.ends_with(&format!("{}.whl", match std::env::consts::ARCH { "aarch64" if cfg!(target_os = "linux") => "aarch64", "aarch64" => "arm64", _ if cfg!(windows) => "amd64", _ => "x86_64" })), "{url}");

        let d = std::env::temp_dir().join(format!("verstak-uv-{}", std::process::id()));
        let to = d.join("bin").join(own().file_name().unwrap());
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        z.start_file(format!("uv-1.data/scripts/{}", to.file_name().unwrap().to_string_lossy()), o).unwrap();
        z.write_all(b"program").unwrap();
        unpack(&z.finish().unwrap().into_inner(), &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"program");
        assert_eq!(std::fs::read_dir(d.join("bin")).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Needs the network, a PATH without uv, and VERSTAK_BIN: a new folder.
    #[test]
    #[ignore]
    fn real_uv() {
        if std::env::var_os("VERSTAK_BIN").is_none() {
            return;
        }
        assert!(missing(), "{:?}", find("uv"));
        assert_eq!(super::super::pythons(), Err(super::super::NO_UV.into()));
        get().unwrap();
        assert_eq!(path(), own());
        let v = super::super::pythons().unwrap();
        println!("{v:?}");
        assert!(v.iter().any(|p| p.minor == "3.13"), "{v:?}");
    }
}
