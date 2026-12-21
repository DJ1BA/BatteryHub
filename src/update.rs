//! "Check for updates" and the version list: asks GitHub for this project's releases, and on
//! request downloads a release's setup, verifies it and starts it.
//!
//! Releases come only from the publication repository configured at build time (BH_UPDATE_REPO).
//! Without it nothing is fetched or installed; the upstream project's releases (UPSTREAM_REPO)
//! are never a source, so they cannot overwrite this local version.
//!
//! Integrity rules (nothing unverified is ever started):
//!  * every release asset must come from `https://github.com/<publication repo>/releases/download/`,
//!    and every redirect must stay on HTTPS and on GitHub's own hosts;
//!  * the release must have SHA256SUMS.txt listing the setup, and the setup's SHA-256 must match;
//!  * when this build carries a release-signing public key (see scripts/new-signing-key.ps1),
//!    SHA256SUMS.txt must also carry a valid ECDSA P-256 signature (SHA256SUMS.txt.sig) made with
//!    the matching private key. Checksums from the same place as the file only catch a broken
//!    download; the signature also catches a release someone else uploaded;
//!  * the downloaded file stays open, with writing and deleting denied, from the hash check until
//!    the setup has started, so it cannot be swapped in between.
//!
//! Uses WinHTTP (part of Windows, loaded only when the user checks) and BCrypt.
use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::*;
use windows::core::{HSTRING, PCWSTR};

/// The original Rust project this build is based on (attribution only). Its releases are never
/// fetched or installed by this build, so they cannot overwrite the local version.
pub const UPSTREAM_REPO: &str = "ferloom/Wireless-Device-Battery-Monitor";
/// GitHub repository (owner/name) this build takes updates from, set at build time with
/// BH_UPDATE_REPO. Empty or unset: no publication repository is configured yet.
pub const REPO: Option<&str> = match option_env!("BH_UPDATE_REPO") {
    Some(s) if !s.is_empty() => Some(s),
    _ => None,
};

/// The publication repository updates may come from: configured, not the upstream project.
/// None while the owner's repository is not set — then nothing is fetched or installed.
pub fn source_repo() -> Option<&'static str> {
    REPO.filter(|r| *r != UPSTREAM_REPO && r.contains('/'))
}
/// Prefix of the setup file in a release ("BatteryHub-Taskbar-Setup-v1.1.exe").
const SETUP_PREFIX: &str = "BatteryHub-Taskbar-Setup-";
/// Largest download accepted (the setup is about 1 MB).
const MAX_BODY: usize = 64 * 1024 * 1024;
/// Public key (X || Y, 64 bytes, hex) of the release-signing key, set at build time from
/// `release-signing.pub` when that file exists. None: releases are checked with SHA-256 only.
const RELEASE_KEY_HEX: Option<&str> = option_env!("BH_RELEASE_KEY");

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// "1.1" (tag without the leading v)
    pub version: String,
    pub setup_name: String,
    pub setup_url: String,
    pub sums_url: Option<String>,
    pub sig_url: Option<String>,
    pub page_url: String,
    /// Published as a pre-release on GitHub.
    pub prerelease: bool,
}

#[derive(Clone, Debug)]
pub enum Check {
    UpToDate { latest: String },
    Available(Release),
    Failed(String),
    /// No publication repository is configured: nothing was fetched, nothing can be installed.
    NoSource,
}

/// Asks GitHub for the latest release and compares it with this build. Blocking (a second or so).
/// Without a configured publication repository no request is made (Check::NoSource).
pub fn check() -> Check {
    let Some(repo) = source_repo() else { return Check::NoSource };
    match latest_release(repo) {
        Ok(r) if crate::install::scheme_cmp(&r.version, crate::install::VERSION).is_gt() => Check::Available(r),
        Ok(r) => Check::UpToDate { latest: r.version },
        Err(e) => Check::Failed(e),
    }
}

fn latest_release(repo: &str) -> Result<Release, String> {
    let (status, body) = http_fetch(&format!("https://api.github.com/repos/{repo}/releases/latest"))?;
    match status {
        200 => parse_release(&String::from_utf8_lossy(&body), repo).ok_or_else(|| "unexpected answer from GitHub".into()),
        // The API is rate-limited (403) or throttled (429): the latest release can still be read
        // from its SHA256SUMS.txt, which GitHub serves without the API. Only the configured
        // repository's own redirect is trusted, and only version-specific URLs are built from it.
        403 | 429 => latest_via_sums(repo),
        404 => Err("no release found".into()),
        _ => Err(format!("HTTP {status}")),
    }
}

/// The tag a `releases/latest/download/SHA256SUMS.txt` redirect points at, when it is exactly this
/// repository's release download of that file (HTTPS, github.com, no extra or traversing path).
fn tag_from_redirect(location: &str, repo: &str) -> Option<String> {
    let rest = location.strip_prefix(&format!("https://github.com/{repo}/releases/download/"))?;
    let (tag, file) = rest.split_once('/')?;
    if file != "SHA256SUMS.txt" || tag.is_empty() || tag == "." || tag == ".." {
        return None;
    }
    if !tag.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return None;
    }
    // The tag must carry a numeric version, so it can agree with the setup's name below.
    tag_version(tag).map(|_| tag.to_string())
}

fn tag_version(tag: &str) -> Option<&str> {
    let version = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
    let parts = version.split('.');
    (parts.clone().count() <= 4 && parts.clone().all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) && part.parse::<u32>().is_ok()))
        .then_some(version)
}

/// Builds a release from a tag and its SHA256SUMS.txt: exactly one Windows x64 setup whose name
/// agrees with the tag's version, listed by exactly one valid SHA-256 line. Duplicates, conflicting
/// lines, other setups or platforms, and damaged manifests all give None. Every URL is the
/// version-specific download of the configured repository (never `latest`, never another host).
fn release_from_sums(tag: &str, sums: &str, repo: &str) -> Option<Release> {
    let version = tag_version(tag)?;
    let setup_name = format!("{SETUP_PREFIX}v{version}.exe");
    let mut hash: Option<String> = None;
    let mut setups = 0;
    for line in sums.lines() {
        let mut it = line.split_whitespace();
        let (Some(h), Some(name)) = (it.next(), it.next()) else { continue };
        let name = name.trim_start_matches('*');
        if !name.starts_with(SETUP_PREFIX) || !name.ends_with(".exe") {
            continue; // not a setup (checksums of other assets, notes, …)
        }
        setups += 1;
        if name != setup_name || h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) || hash.is_some() {
            return None; // another version, a bad hash, or a duplicate / conflicting line
        }
        hash = Some(h.to_lowercase());
    }
    if setups != 1 {
        return None;
    }
    let base = format!("https://github.com/{repo}/releases/download/{tag}");
    let setup_url = format!("{base}/{setup_name}");
    if !is_release_asset(&setup_url, repo) {
        return None;
    }
    Some(Release {
        version: version.to_string(),
        setup_name,
        setup_url,
        sums_url: Some(format!("{base}/SHA256SUMS.txt")),
        sig_url: Some(format!("{base}/SHA256SUMS.txt.sig")),
        page_url: format!("https://github.com/{repo}/releases/tag/{tag}"),
        prerelease: false,
    })
}

/// The latest release without the API: follow the latest-download redirect of SHA256SUMS.txt to
/// its tag (checked to be this repository's own), then read that tag's checksums and build the
/// release from them. The setup itself is downloaded and verified later by `download`, exactly as
/// for an API answer.
fn latest_via_sums(repo: &str) -> Result<Release, String> {
    let latest_sums = format!("https://github.com/{repo}/releases/latest/download/SHA256SUMS.txt");
    let (status, location) = http_fetch_no_redirect(&latest_sums)?;
    if !(300..400).contains(&status) {
        return Err(if status == 404 { "no release found".into() } else { format!("HTTP {status}") });
    }
    let location = location.ok_or("the latest-download redirect had no target")?;
    let tag = tag_from_redirect(&location, repo).ok_or("the latest-download redirect is not this repository's release")?;
    let sums_raw = http_get(&format!("https://github.com/{repo}/releases/download/{tag}/SHA256SUMS.txt"))?;
    release_from_sums(&tag, &String::from_utf8_lossy(&sums_raw), repo)
        .ok_or_else(|| "the release's SHA256SUMS.txt does not list exactly one matching setup".into())
}

/// Every release that has a setup, newest first (for installing a chosen, also older, version).
/// Only from the configured publication repository; without one this errors and fetches nothing.
pub fn list_releases() -> Result<Vec<Release>, String> {
    let repo = source_repo().ok_or("no publication repository is configured for this build (BH_UPDATE_REPO); GitHub releases are not fetched")?;
    let body = http_get(&format!("https://api.github.com/repos/{repo}/releases?per_page=50"))?;
    let text = String::from_utf8_lossy(&body);
    let mut out: Vec<Release> = split_objects(&text).iter().filter_map(|o| parse_release(o, repo)).collect();
    out.sort_by(|a, b| crate::install::version_cmp(&b.version, &a.version));
    out.dedup_by(|a, b| a.version == b.version);
    Ok(out)
}

/// The top-level objects of a JSON array (`[{...}, {...}]`), as text. Strings are skipped, so
/// braces inside release notes do not confuse it.
fn split_objects(json: &str) -> Vec<&str> {
    let b = json.as_bytes();
    let (mut out, mut depth, mut start, mut in_str, mut esc) = (Vec::new(), 0i32, 0usize, false, false);
    for (i, &c) in b.iter().enumerate() {
        if in_str {
            match c {
                _ if esc => esc = false,
                b'\\' => esc = true,
                b'"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'{' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    out.push(&json[start..=i]);
                }
            }
            _ => {}
        }
    }
    out
}

/// Picks the fields needed from GitHub's release JSON (a tiny scanner instead of a JSON library,
/// which would make the program several times larger). Asset URLs from anywhere but this
/// repository's release downloads are ignored.
fn parse_release(json: &str, repo: &str) -> Option<Release> {
    let tag = json_string(json, "tag_name")?;
    let version = tag_version(&tag)?.to_string();
    let page_url = json_string(json, "html_url")
        .filter(|u| u.starts_with(&format!("https://github.com/{repo}/releases/")))
        .unwrap_or_else(|| format!("https://github.com/{repo}/releases/latest"));
    let urls: Vec<String> = json_strings(json, "browser_download_url").into_iter().filter(|u| is_release_asset(u, repo)).collect();
    let setup_url = urls.iter().find(|u| file_name(u).starts_with(SETUP_PREFIX) && u.ends_with(".exe"))?.clone();
    let sums_url = urls.iter().find(|u| file_name(u) == "SHA256SUMS.txt").cloned();
    let sig_url = urls.iter().find(|u| file_name(u) == "SHA256SUMS.txt.sig").cloned();
    let prerelease = json.contains("\"prerelease\": true") || json.contains("\"prerelease\":true");
    Some(Release { version, setup_name: file_name(&setup_url).to_string(), setup_url, sums_url, sig_url, page_url, prerelease })
}

/// A download URL of the publication repository's releases (no other host, path or scheme).
pub fn is_release_asset(url: &str, repo: &str) -> bool {
    let prefix = format!("https://github.com/{repo}/releases/download/");
    url.strip_prefix(&prefix).is_some_and(|rest| {
        let parts: Vec<&str> = rest.split('/').collect();
        parts.len() == 2
            && parts.iter().all(|p| !p.is_empty() && *p != "." && *p != "..")
            && rest.chars().all(|c| c.is_ascii_alphanumeric() || "._-/+".contains(c))
    })
}

fn file_name(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

/// All string values of `"key": "value"` in `json` (no escapes are expected in these values).
fn json_strings(json: &str, key: &str) -> Vec<String> {
    let pat = format!("\"{key}\"");
    let mut out = Vec::new();
    let mut rest = json;
    while let Some(i) = rest.find(&pat) {
        rest = &rest[i + pat.len()..];
        let after = rest.trim_start();
        let Some(after) = after.strip_prefix(':') else { continue };
        let after = after.trim_start();
        let Some(after) = after.strip_prefix('"') else { continue };
        if let Some(end) = after.find('"') {
            out.push(after[..end].to_string());
        }
    }
    out
}

fn json_string(json: &str, key: &str) -> Option<String> {
    json_strings(json, key).into_iter().next()
}

/// The expected SHA-256 (lower-case hex) of `name` in a SHA256SUMS.txt.
pub fn expected_hash(sums: &str, name: &str) -> Option<String> {
    sums.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            Some((it.next()?, it.next()?.trim_start_matches('*')))
        })
        .find(|(_, n)| *n == name)
        .map(|(h, _)| h.to_lowercase())
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
}

/// A verified setup on disk, kept open (other processes may read it, nobody may change or
/// delete it) until `start` ran it.
#[derive(Debug)]
pub struct Verified {
    pub path: PathBuf,
    _lock: std::fs::File,
}

impl Verified {
    /// Starts the setup with `args`; the file lock is released once the process runs.
    pub fn start(self, args: &[&str], no_window: bool) -> std::io::Result<()> {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new(&self.path);
        cmd.args(args);
        if no_window {
            cmd.creation_flags(0x0800_0000);
        }
        cmd.spawn().map(|_| ())
    }
}

/// Downloads the setup of `r`, verifies it (see the module notes) and returns it, locked, from a
/// new folder under %TEMP%.
pub fn download(r: &Release) -> Result<Verified, String> {
    let repo = source_repo().ok_or("no publication repository is configured for this build (BH_UPDATE_REPO); the setup was not started")?;
    download_from(r, repo)
}

fn download_from(r: &Release, repo: &str) -> Result<Verified, String> {
    if !is_release_asset(&r.setup_url, repo) {
        return Err("the release's setup is not on this project's GitHub release page".into());
    }
    let sums_url = r.sums_url.as_ref().ok_or("the release has no SHA256SUMS.txt, so the setup cannot be verified - it was not started")?;
    let sums_raw = http_get(sums_url)?;
    if let Some(key) = release_key() {
        let sig_url = r.sig_url.as_ref().ok_or("the release is not signed (no SHA256SUMS.txt.sig) - the setup was not started")?;
        let sig = http_get(sig_url)?;
        if !verify_signature(&sums_raw, &decode_sig(&sig).ok_or("the release signature is damaged")?, &key) {
            return Err("the release signature does not match this program's release key - the setup was not started".into());
        }
    }
    let sums = String::from_utf8_lossy(&sums_raw).to_string();
    let expected = expected_hash(&sums, &r.setup_name).ok_or("the release's SHA256SUMS.txt does not list the setup")?;
    let data = http_get(&r.setup_url)?;
    let actual = sha256_hex(&data)?;
    if actual != expected {
        return Err(format!("checksum mismatch (expected {expected}, got {actual}) - the setup was not started"));
    }
    // A fresh folder per download (no fixed, guessable path).
    let dir = std::env::temp_dir().join(format!("BatteryHub-Update-{}-{}", std::process::id(), crate::history::now_secs()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(&r.setup_name);
    std::fs::write(&path, &data).map_err(|e| e.to_string())?;
    // Lock it, then check what is on disk is still what was verified.
    let lock = open_locked(&path).map_err(|e| e.to_string())?;
    let on_disk = std::fs::read(&path).map_err(|e| e.to_string())?;
    if sha256_hex(&on_disk)? != expected {
        return Err("the saved setup changed after it was verified - it was not started".into());
    }
    Ok(Verified { path, _lock: lock })
}

/// Opens `path` for reading with only read sharing: no one can write, rename or delete it.
fn open_locked(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).share_mode(0x1 /* FILE_SHARE_READ */).open(path)
}

/// Locks and re-verifies a local setup file (already checked against SHA256SUMS.txt) so it cannot
/// be swapped between the check and the start - the same guarantee as for a downloaded setup.
pub fn lock_local(path: &std::path::Path, expected: &str) -> Result<Verified, String> {
    let lock = open_locked(path).map_err(|e| e.to_string())?;
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    if sha256_hex(&data)? != expected.to_lowercase() {
        return Err("the file changed after it was verified - it was not started".into());
    }
    Ok(Verified { path: path.to_path_buf(), _lock: lock })
}

pub fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    let mut hash = [0u8; 32];
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    if st.is_err() {
        return Err("SHA-256 failed".into());
    }
    Ok(hash)
}

pub fn sha256_hex(data: &[u8]) -> Result<String, String> {
    Ok(sha256(data)?.iter().map(|b| format!("{b:02x}")).collect())
}

// ---- release signatures ------------------------------------------------------------------------

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// The release-signing public key (X || Y) built into this program, if any.
pub fn release_key() -> Option<[u8; 64]> {
    RELEASE_KEY_HEX.and_then(hex_bytes).and_then(|v| v.try_into().ok())
}

/// SHA256SUMS.txt.sig: the 64-byte signature (r || s), raw or as hex text.
fn decode_sig(b: &[u8]) -> Option<Vec<u8>> {
    if b.len() == 64 {
        return Some(b.to_vec());
    }
    hex_bytes(std::str::from_utf8(b).ok()?).filter(|v| v.len() == 64)
}

/// Checks an ECDSA P-256 signature (r || s) of SHA-256(`data`) with public key X || Y.
pub fn verify_signature(data: &[u8], sig: &[u8], key: &[u8; 64]) -> bool {
    let Ok(hash) = sha256(data) else { return false };
    let mut blob = Vec::with_capacity(8 + 64);
    blob.extend_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(key);
    unsafe {
        let mut k = BCRYPT_KEY_HANDLE::default();
        if BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut k, &blob, 0).is_err() {
            return false;
        }
        let ok = BCryptVerifySignature(k, None, &hash, sig, BCRYPT_FLAGS(0)).is_ok();
        let _ = BCryptDestroyKey(k);
        ok
    }
}

// ---- WinHTTP -----------------------------------------------------------------------------------

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Hosts a download may be redirected to (GitHub's API, pages and release file servers).
pub fn trusted_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "github.com" || h == "api.github.com" || h.ends_with(".githubusercontent.com") || h == "githubusercontent.com"
}

// In tests only: a stand-in for the network, keyed by URL and whether redirects are followed.
// Returns (status, Location header, body). None lets the real WinHTTP path run.
#[cfg(test)]
thread_local! {
    static FAKE_HTTP: std::cell::RefCell<Option<Box<dyn Fn(&str, bool) -> Result<(u32, Option<String>, Vec<u8>), String>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Opens an HTTPS GET to a GitHub host with the given redirect policy and sends it. The three
/// handles are returned together so they stay open until the caller is done with the request.
fn open_request(url: &str, redirect_policy: u32) -> Result<(Handle, Handle, Handle), String> {
    let rest = url.strip_prefix("https://").ok_or("only https URLs are used")?;
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    if !trusted_host(host) {
        return Err(format!("{host} is not one of GitHub's hosts"));
    }
    unsafe {
        let session = Handle(WinHttpOpen(
            &HSTRING::from(format!("BatteryHub/{}", crate::install::VERSION)),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return Err("WinHTTP is not available".into());
        }
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let _ = WinHttpSetOption(Some(session.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&redirect_policy.to_le_bytes()));
        let connect = Handle(WinHttpConnect(session.0, &HSTRING::from(host), 443, 0));
        if connect.0.is_null() {
            return Err(format!("cannot reach {host}"));
        }
        let request = Handle(WinHttpOpenRequest(
            connect.0,
            &HSTRING::from("GET"),
            &HSTRING::from(path.as_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err("cannot create the request".into());
        }
        let headers: Vec<u16> = "Accept: application/vnd.github+json\r\n".encode_utf16().collect();
        let _ = WinHttpAddRequestHeaders(request.0, &headers, WINHTTP_ADDREQ_FLAG_ADD);
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(|e| format!("no connection ({})", e.message()))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| format!("no answer ({})", e.message()))?;
        Ok((session, connect, request))
    }
}

/// The response status code (0 when it could not be read).
fn request_status(request: &Handle) -> u32 {
    let mut status = 0u32;
    let mut len = 4u32;
    let mut index = 0u32;
    unsafe {
        let _ = WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut len,
            &mut index,
        );
    }
    status
}

/// The Location header of a redirect, if any.
fn request_location(request: &Handle) -> Option<String> {
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    let mut index = 0u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast()),
            &mut len,
            &mut index,
        )
        .is_ok()
    };
    ok.then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]).trim_end_matches('\0').to_string())
}

/// Where the redirects ended must still be an HTTPS GitHub host.
fn check_final_url(request: &Handle) -> Result<(), String> {
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    if unsafe { WinHttpQueryOption(request.0, WINHTTP_OPTION_URL, Some(buf.as_mut_ptr().cast()), &mut len) }.is_ok() {
        let final_url = String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]);
        let final_url = final_url.trim_end_matches('\0');
        let ok = final_url.strip_prefix("https://").and_then(|r| r.split(['/', ':']).next()).is_some_and(trusted_host);
        if !ok {
            return Err(format!("the download was redirected to an unexpected address ({final_url})"));
        }
    }
    Ok(())
}

/// Reads the whole body, refusing anything over MAX_BODY.
fn read_body(request: &Handle) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut read = 0u32;
        unsafe {
            WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read).map_err(|e| e.message().to_string())?;
        }
        if read == 0 {
            break;
        }
        if body.len() + read as usize > MAX_BODY {
            return Err("the download is far larger than expected - stopped".into());
        }
        body.extend_from_slice(&buf[..read as usize]);
    }
    Ok(body)
}

/// HTTPS GET returning (status, body). Redirects are followed by WinHTTP but never to plain HTTP,
/// and the final address must be on one of GitHub's hosts. A non-200 answer gives its status with
/// an empty body (the caller decides what it means); network failures and oversized bodies error.
fn http_fetch(url: &str) -> Result<(u32, Vec<u8>), String> {
    #[cfg(test)]
    if let Some(r) = FAKE_HTTP.with(|h| h.borrow().as_ref().map(|f| f(url, false))) {
        return r.map(|(status, _, body)| (status, body));
    }
    // Never follow a redirect from HTTPS to HTTP (also WinHTTP's default; set explicitly).
    let (_session, _connect, request) = open_request(url, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP)?;
    check_final_url(&request)?;
    let status = request_status(&request);
    if status != 200 {
        return Ok((status, Vec::new()));
    }
    Ok((status, read_body(&request)?))
}

/// HTTPS GET. Errors on non-200 answers and on bodies over MAX_BODY.
pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let (status, body) = http_fetch(url)?;
    if status != 200 {
        return Err(if status == 404 { "no release found".into() } else { format!("HTTP {status}") });
    }
    Ok(body)
}

/// A single HTTPS GET that does not follow redirects: (status, Location). Used to read the tag a
/// `releases/latest/download/…` redirect points at before fetching anything from it.
fn http_fetch_no_redirect(url: &str) -> Result<(u32, Option<String>), String> {
    #[cfg(test)]
    if let Some(r) = FAKE_HTTP.with(|h| h.borrow().as_ref().map(|f| f(url, true))) {
        return r.map(|(status, location, _)| (status, location));
    }
    let (_session, _connect, request) = open_request(url, WINHTTP_OPTION_REDIRECT_POLICY_NEVER)?;
    Ok((request_status(&request), request_location(&request)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in publication repository (the real one is set at build time, BH_UPDATE_REPO).
    const TEST_REPO: &str = "batteryhub-owner/BatteryHub";

    const SAMPLE: &str = r#"{
      "html_url": "https://github.com/batteryhub-owner/BatteryHub/releases/tag/v1.5",
      "tag_name": "v1.5",
      "prerelease": false,
      "assets": [
        { "name": "BatteryHub-Taskbar-Setup-v1.5.exe",
          "browser_download_url": "https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/BatteryHub-Taskbar-Setup-v1.5.exe" },
        { "name": "SHA256SUMS.txt",
          "browser_download_url": "https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/SHA256SUMS.txt" }
      ]
    }"#;

    #[test]
    fn parses_a_github_release() {
        let r = parse_release(SAMPLE, TEST_REPO).unwrap();
        assert_eq!(r.version, "1.5");
        assert_eq!(r.setup_name, "BatteryHub-Taskbar-Setup-v1.5.exe");
        assert!(r.sums_url.unwrap().ends_with("/SHA256SUMS.txt"));
        assert!(r.page_url.ends_with("/tag/v1.5"));
        assert!(r.sig_url.is_none() && !r.prerelease);
    }

    #[test]
    fn release_without_a_setup_is_rejected() {
        assert!(parse_release(r#"{"tag_name": "v2.0", "assets": []}"#, TEST_REPO).is_none());
    }

    #[test]
    fn assets_from_elsewhere_are_ignored() {
        // A setup hosted anywhere else (another repository - including the upstream project -,
        // another host, plain http) is not used.
        for bad in [
            "https://github.com/someone/else/releases/download/v9/BatteryHub-Taskbar-Setup-v9.exe",
            "https://github.com/ferloom/Wireless-Device-Battery-Monitor/releases/download/v9/BatteryHub-Taskbar-Setup-v9.exe",
            "http://github.com/batteryhub-owner/BatteryHub/releases/download/v9/BatteryHub-Taskbar-Setup-v9.exe",
            "https://evil.example/batteryhub-owner/BatteryHub/releases/download/v9/BatteryHub-Taskbar-Setup-v9.exe",
            "https://github.com/batteryhub-owner/BatteryHub/releases/download/../x/BatteryHub-Taskbar-Setup-v9.exe",
        ] {
            assert!(!is_release_asset(bad, TEST_REPO), "{bad}");
            let json = format!(r#"{{"tag_name": "v9", "assets": [{{"browser_download_url": "{bad}"}}]}}"#);
            assert!(parse_release(&json, TEST_REPO).is_none(), "{bad}");
        }
        assert!(is_release_asset("https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/SHA256SUMS.txt", TEST_REPO));
        assert!(parse_release(r#"{"tag_name": "v1.5; rm", "assets": []}"#, TEST_REPO).is_none());
    }

    #[test]
    fn upstream_is_never_an_update_source() {
        // Even if BH_UPDATE_REPO were pointed at the upstream project, it is not accepted.
        assert_ne!(source_repo(), Some(UPSTREAM_REPO));
        let upstream_sample = SAMPLE.replace(TEST_REPO, UPSTREAM_REPO);
        assert!(parse_release(&upstream_sample, TEST_REPO).is_none());
    }

    #[test]
    fn without_a_source_nothing_is_fetched_or_installed() {
        if source_repo().is_none() {
            assert!(matches!(check(), Check::NoSource));
            assert!(list_releases().is_err());
            let r = parse_release(SAMPLE, TEST_REPO).unwrap();
            assert!(download(&r).is_err());
        }
    }

    #[test]
    fn checksum_lines() {
        let h = "a".repeat(64);
        let sums = format!("{h}  BatteryHub-Taskbar-Setup-v1.5.exe\n{}  other.exe\n", "b".repeat(64));
        assert_eq!(expected_hash(&sums, "BatteryHub-Taskbar-Setup-v1.5.exe"), Some(h.clone()));
        assert_eq!(expected_hash(&format!("{h} *x.exe"), "x.exe"), Some(h));
        assert_eq!(expected_hash(&sums, "missing.exe"), None);
        assert_eq!(expected_hash("zz  x.exe", "x.exe"), None); // not a SHA-256
    }

    #[test]
    fn a_release_without_checksums_is_never_installed() {
        let mut r = parse_release(SAMPLE, TEST_REPO).unwrap();
        r.sums_url = None;
        let err = download_from(&r, TEST_REPO).err().unwrap();
        assert!(err.contains("SHA256SUMS"), "{err}");
    }

    #[test]
    fn only_github_hosts() {
        assert!(trusted_host("github.com") && trusted_host("api.github.com") && trusted_host("release-assets.githubusercontent.com"));
        assert!(!trusted_host("github.com.evil.example") && !trusted_host("evilgithubusercontent.com") && !trusted_host("example.com"));
        assert!(http_get("https://example.com/x").is_err());
        assert!(http_get("http://github.com/x").is_err());
    }

    #[test]
    fn release_list_is_split_into_objects() {
        let json = format!(
            r#"[{SAMPLE}, {{"tag_name": "v1.4", "body": "notes with {{ braces }} and \"quotes\"", "browser_download_url": "https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.4/BatteryHub-Taskbar-Setup-v1.4.exe"}}]"#
        );
        let objs = split_objects(&json);
        assert_eq!(objs.len(), 2);
        let rels: Vec<Release> = objs.iter().filter_map(|o| parse_release(o, TEST_REPO)).collect();
        assert_eq!(rels.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), vec!["1.5", "1.4"]);
    }

    #[test]
    fn sha256_known_value() {
        assert_eq!(sha256_hex(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn signatures_verify_and_tampering_is_caught() {
        // A throw-away key made here: sign with it, verify with its public half.
        unsafe {
            let mut k = BCRYPT_KEY_HANDLE::default();
            BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut k, 256, 0).ok().unwrap();
            BCryptFinalizeKeyPair(k, 0).ok().unwrap();
            let data = b"0123  BatteryHub-Taskbar-Setup-v9.exe\n";
            let hash = sha256(data).unwrap();
            let mut sig = vec![0u8; 64];
            let mut n = 0u32;
            BCryptSignHash(k, None, &hash, Some(&mut sig), &mut n, BCRYPT_FLAGS(0)).ok().unwrap();
            let mut blob = vec![0u8; 8 + 64];
            BCryptExportKey(k, None, BCRYPT_ECCPUBLIC_BLOB, Some(&mut blob), &mut n, 0).ok().unwrap();
            let _ = BCryptDestroyKey(k);
            let key: [u8; 64] = blob[8..72].try_into().unwrap();
            assert!(verify_signature(data, &sig, &key));
            assert!(!verify_signature(b"0123  BatteryHub-Taskbar-Setup-v6.exe\n", &sig, &key));
            let mut bad = sig.clone();
            bad[5] ^= 1;
            assert!(!verify_signature(data, &bad, &key));
            let hex: String = sig.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(decode_sig(hex.as_bytes()), Some(sig));
        }
    }

    #[test]
    fn newer_versions_compare_correctly() {
        use crate::install::version_cmp;
        assert!(version_cmp("1.1", "1.0.1.1").is_gt());
        assert!(version_cmp("1.0.1.1", "1.0.1").is_gt());
        assert!(version_cmp("1.5", "1.10").is_lt());
    }

    // ---- the rate-limit fallback (latest/download/SHA256SUMS.txt) ------------------------------

    /// Installs a fake network for the duration of the returned guard (cleared on drop, so a
    /// panicking test cannot leak it into the next one).
    struct FakeGuard;
    impl Drop for FakeGuard {
        fn drop(&mut self) {
            FAKE_HTTP.with(|h| *h.borrow_mut() = None);
        }
    }
    fn set_fake(f: impl Fn(&str, bool) -> Result<(u32, Option<String>, Vec<u8>), String> + 'static) -> FakeGuard {
        FAKE_HTTP.with(|h| *h.borrow_mut() = Some(Box::new(f)));
        FakeGuard
    }

    const SUMS_15: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  BatteryHub-Taskbar-Setup-v1.5.exe\n";
    const LATEST_API: &str = "https://api.github.com/repos/batteryhub-owner/BatteryHub/releases/latest";
    const LATEST_SUMS: &str = "https://github.com/batteryhub-owner/BatteryHub/releases/latest/download/SHA256SUMS.txt";
    const TAG_SUMS: &str = "https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/SHA256SUMS.txt";
    const REDIRECT_15: &str = "https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/SHA256SUMS.txt";

    /// A fake that rate-limits the API (403 or 429) and serves the v1.5 sums through the redirect.
    fn rate_limited(status: u32, redirect: &'static str, sums: &'static str) -> impl Fn(&str, bool) -> Result<(u32, Option<String>, Vec<u8>), String> {
        move |url, no_redirect| {
            if url == LATEST_API {
                return Ok((status, None, Vec::new()));
            }
            if url == LATEST_SUMS && no_redirect {
                return Ok((302, Some(redirect.to_string()), Vec::new()));
            }
            if url == TAG_SUMS && !no_redirect {
                return Ok((200, None, sums.as_bytes().to_vec()));
            }
            panic!("unexpected request: {url} (no_redirect={no_redirect})");
        }
    }

    #[test]
    fn api_200_is_parsed_as_before() {
        let _g = set_fake(|url, _| {
            assert_eq!(url, LATEST_API);
            Ok((200, None, SAMPLE.as_bytes().to_vec()))
        });
        let r = latest_release(TEST_REPO).unwrap();
        assert_eq!(r.version, "1.5");
        assert_eq!(r.setup_name, "BatteryHub-Taskbar-Setup-v1.5.exe");
    }

    #[test]
    fn rate_limit_falls_back_to_the_sums_redirect() {
        for status in [403, 429] {
            let _g = set_fake(rate_limited(status, REDIRECT_15, SUMS_15));
            let r = latest_release(TEST_REPO).unwrap();
            assert_eq!(r.version, "1.5");
            assert_eq!(r.setup_name, "BatteryHub-Taskbar-Setup-v1.5.exe");
            // Only version-specific URLs of the configured repository, never `latest`.
            assert_eq!(r.setup_url, "https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/BatteryHub-Taskbar-Setup-v1.5.exe");
            assert_eq!(r.sums_url.as_deref(), Some(TAG_SUMS));
            assert_eq!(r.sig_url.as_deref(), Some("https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/SHA256SUMS.txt.sig"));
            assert!(is_release_asset(&r.setup_url, TEST_REPO));
            assert!(!r.setup_url.contains("/latest/"));
        }
    }

    #[test]
    fn other_api_errors_do_not_use_the_fallback() {
        for status in [404u32, 500, 503] {
            let _g = set_fake(move |url, _| {
                assert_eq!(url, LATEST_API);
                Ok((status, None, Vec::new()))
            });
            assert!(latest_release(TEST_REPO).is_err(), "status {status}");
        }
        // A network failure (timeout) surfaces as an error, not a fallback.
        let _g = set_fake(|_, _| Err("no connection (timeout)".into()));
        assert!(latest_release(TEST_REPO).is_err());
    }

    #[test]
    fn a_foreign_redirect_is_refused() {
        for bad in [
            "https://github.com/someone/else/releases/download/v1.5/SHA256SUMS.txt",
            "https://github.com/ferloom/Wireless-Device-Battery-Monitor/releases/download/v1.5/SHA256SUMS.txt",
            "http://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/SHA256SUMS.txt",
            "https://evil.example/batteryhub-owner/BatteryHub/releases/download/v1.5/SHA256SUMS.txt",
            "https://github.com/batteryhub-owner/BatteryHub/releases/download/../v1.5/SHA256SUMS.txt",
            "https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/other.txt",
            "https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.5/sub/SHA256SUMS.txt",
        ] {
            assert!(tag_from_redirect(bad, TEST_REPO).is_none(), "{bad}");
            let _g = set_fake(rate_limited(403, bad, SUMS_15));
            // The sums of the real tag are never even fetched: the redirect is rejected first.
            assert!(latest_release(TEST_REPO).is_err(), "{bad}");
        }
        assert_eq!(tag_from_redirect(REDIRECT_15, TEST_REPO).as_deref(), Some("v1.5"));
    }

    #[test]
    fn tag_and_setup_version_must_agree() {
        // The redirect says v1.5 but the manifest lists a v1.6 setup.
        let sums = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  BatteryHub-Taskbar-Setup-v1.6.exe\n";
        assert!(release_from_sums("v1.5", sums, TEST_REPO).is_none());
        // A non-numeric tag is refused.
        assert!(release_from_sums("nightly", SUMS_15, TEST_REPO).is_none());
        assert!(tag_from_redirect("https://github.com/batteryhub-owner/BatteryHub/releases/download/nightly/SHA256SUMS.txt", TEST_REPO).is_none());
        for invalid in ["v1..5", "v1.5.", "vv1.5", "v4294967296", "v1.2.3.4.5"] {
            assert!(tag_version(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn exactly_one_setup_and_one_checksum_line() {
        let h = "a".repeat(64);
        let b = "b".repeat(64);
        // Two setups (different versions) are ambiguous.
        let two = format!("{h}  BatteryHub-Taskbar-Setup-v1.5.exe\n{b}  BatteryHub-Taskbar-Setup-v1.6.exe\n");
        assert!(release_from_sums("v1.5", &two, TEST_REPO).is_none());
        // A duplicate line for the same setup is refused.
        let dup = format!("{h}  BatteryHub-Taskbar-Setup-v1.5.exe\n{h}  BatteryHub-Taskbar-Setup-v1.5.exe\n");
        assert!(release_from_sums("v1.5", &dup, TEST_REPO).is_none());
        // Conflicting hashes for the same setup are refused.
        let conflict = format!("{h}  BatteryHub-Taskbar-Setup-v1.5.exe\n{b}  BatteryHub-Taskbar-Setup-v1.5.exe\n");
        assert!(release_from_sums("v1.5", &conflict, TEST_REPO).is_none());
        // A damaged hash is refused.
        let bad = "zz  BatteryHub-Taskbar-Setup-v1.5.exe\n";
        assert!(release_from_sums("v1.5", bad, TEST_REPO).is_none());
        // No setup at all (only another platform's build) is refused.
        let other = format!("{h}  BatteryHub-Taskbar-Setup-v1.5-arm64.exe\n");
        assert!(release_from_sums("v1.5", &other, TEST_REPO).is_none());
        // Other assets' checksums alongside the one setup are fine.
        let ok = format!("{h}  BatteryHub-Taskbar-Setup-v1.5.exe\n{b}  portable.zip\n");
        let r = release_from_sums("v1.5", &ok, TEST_REPO).unwrap();
        assert_eq!(r.version, "1.5");
    }

    #[test]
    fn the_fallback_pins_the_tag_it_read() {
        // The first check reads v1.5; a later one would read v1.6. The first release keeps v1.5's
        // URLs, so a changed `latest` between the check and the download cannot swap the file.
        let _g = set_fake(rate_limited(403, REDIRECT_15, SUMS_15));
        let first = latest_release(TEST_REPO).unwrap();
        assert!(first.setup_url.contains("/download/v1.5/"));
        let _g2 = set_fake(|url, no_redirect| {
            if url == LATEST_API {
                return Ok((403, None, Vec::new()));
            }
            if url == LATEST_SUMS && no_redirect {
                return Ok((302, Some("https://github.com/batteryhub-owner/BatteryHub/releases/download/v1.6/SHA256SUMS.txt".into()), Vec::new()));
            }
            Ok((200, None, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  BatteryHub-Taskbar-Setup-v1.6.exe\n".as_bytes().to_vec()))
        });
        let second = latest_release(TEST_REPO).unwrap();
        assert_eq!(second.version, "1.6");
        assert!(first.setup_url.contains("/download/v1.5/"));
        assert_eq!(first.version, "1.5");
    }
}
