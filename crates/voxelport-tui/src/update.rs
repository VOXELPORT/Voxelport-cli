//! Updating the app itself, from https://cli.voxelport.in: `vp update` in a terminal, or `u` in the app when the
//! header says a newer version is out. The download is checked against the site's SHA256SUMS, exactly as the
//! installers do, and swapped in with one rename, so a cut-off download never leaves a broken program behind.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub const SITE: &str = "https://cli.voxelport.in";
/// A bigger file than this is not ours.
const MAX_BYTES: u64 = 200 * 1024 * 1024;

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The file on the site that fits this computer.
pub fn asset() -> Option<&'static str> {
    if cfg!(windows) {
        Some("voxelport-tui.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("voxelport-tui-linux-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("voxelport-tui-linux-arm64")
    } else {
        None
    }
}

fn parts(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches('v');
    let nums: Option<Vec<u64>> = v.split('.').map(|p| p.parse().ok()).collect();
    nums.filter(|n| (1..=4).contains(&n.len()))
}

/// True when `latest` is a newer version than `have`. Anything that is not a plain version number never is.
pub fn is_newer(latest: &str, have: &str) -> bool {
    match (parts(latest), parts(have)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(300)).redirects(0).user_agent(&format!("voxelport-tui/{}", current())).build()
}

fn get(agent: &ureq::Agent, path: &str, limit: u64) -> Result<Vec<u8>, String> {
    let response = agent.get(&format!("{SITE}/{path}")).call().map_err(|e| format!("Could not reach {SITE} ({e})."))?;
    let mut body = Vec::new();
    response.into_reader().take(limit + 1).read_to_end(&mut body).map_err(|e| e.to_string())?;
    if body.len() as u64 > limit {
        return Err(format!("{path} is bigger than expected."));
    }
    Ok(body)
}

/// The newest version on the site.
pub fn latest() -> Result<String, String> {
    let body = get(&agent(), "version.txt", 64)?;
    let v = String::from_utf8_lossy(&body).trim().to_string();
    parts(&v).map(|_| v.clone()).ok_or_else(|| "The site gave an unexpected version.".to_string())
}

/// The SHA-256 the site lists for `file`, from a SHA256SUMS file.
fn listed_hash(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, name) = l.trim().split_once(char::is_whitespace)?;
        (name.trim().trim_start_matches('*') == file && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

/// Puts `bytes` in place of the program at `exe`. On Windows a running program cannot be overwritten, but it can be
/// renamed, so the old one steps aside first (it is removed the next time the app starts).
fn swap_in(exe: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = exe.parent().ok_or("Can't tell where the program is.")?;
    let name = exe.file_name().ok_or("Can't tell where the program is.")?.to_string_lossy().into_owned();
    let new = dir.join(format!(".{name}.new"));
    let denied = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!("No permission to change {}. It was installed for all users: run  sudo vp update", exe.display())
        } else {
            e.to_string()
        }
    };
    std::fs::write(&new, bytes).map_err(denied)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    if cfg!(windows) {
        let old = dir.join(format!("{name}.old"));
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(exe, &old) {
            let _ = std::fs::remove_file(&new);
            return Err(format!("Could not move the old program aside ({e})."));
        }
        if let Err(e) = std::fs::rename(&new, exe) {
            let _ = std::fs::rename(&old, exe);
            return Err(format!("Could not put the new program in place ({e})."));
        }
    } else if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::remove_file(&new);
        return Err(denied(e));
    }
    Ok(())
}

/// Removes what a Windows update left beside the program.
pub fn clean_up() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(name) = exe.file_name() {
            let _ = std::fs::remove_file(exe.with_file_name(format!("{}.old", name.to_string_lossy())));
        }
    }
}

/// Downloads the newest build and puts it in place of this program. Returns where it went.
pub fn install() -> Result<PathBuf, String> {
    let file = asset().ok_or("There is no build of the terminal app for this computer.")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let agent = agent();
    let sums = String::from_utf8_lossy(&get(&agent, "SHA256SUMS", 64 * 1024)?).into_owned();
    let want = listed_hash(&sums, file).ok_or("The site lists no checksum for this computer's build.")?;
    let bytes = get(&agent, file, MAX_BYTES)?;
    let got = format!("{:x}", Sha256::digest(&bytes));
    if got != want {
        return Err("The download does not match its checksum. Nothing was changed.".into());
    }
    swap_in(&exe, &bytes)?;
    Ok(exe)
}

/// `vp update`: checks, and updates when there is something newer.
pub fn command() -> Result<String, String> {
    let latest = latest()?;
    if !is_newer(&latest, current()) {
        return Ok(format!("You have the newest version ({}).", current()));
    }
    let exe = install()?;
    Ok(format!("Updated {} to {latest} ({}). If VoxelPort is open, quit it and start it again to use the new version.", current(), exe.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number_and_junk_is_never_newer() {
        assert!(is_newer("0.4.1", "0.4.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("v1.0", "0.4.0"));
        assert!(!is_newer("0.4.0", "0.4.0"));
        assert!(!is_newer("0.3.9", "0.4.0"));
        assert!(!is_newer("<html>", "0.4.0"));
        assert!(!is_newer("1.2.3.4.5", "0.4.0"));
    }

    #[test]
    fn the_checksum_is_found_only_for_the_exact_file() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums = format!("{a}  voxelport-tui.exe\n{b}  voxelport-tui-linux-x64\nnothex  voxelport-tui-linux-arm64\n");
        assert_eq!(listed_hash(&sums, "voxelport-tui-linux-x64"), Some("b".repeat(64)));
        assert_eq!(listed_hash(&sums, "voxelport-tui.exe"), Some(a));
        assert_eq!(listed_hash(&sums, "voxelport-tui-linux-arm64"), None, "not a real hash");
        assert_eq!(listed_hash(&sums, "voxelport-tui"), None);
    }

    #[test]
    fn the_new_program_replaces_the_old_one_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(if cfg!(windows) { "voxelport-tui.exe" } else { "voxelport-tui" });
        std::fs::write(&exe, b"old").unwrap();
        swap_in(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(!dir.path().join(format!(".{}.new", exe.file_name().unwrap().to_string_lossy())).exists(), "nothing left half-done");
    }
}
