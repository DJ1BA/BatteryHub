//! Measures the cost of the game-process scan used by the N9 automation, comparing the old
//! early-exit scan (first matching game wins) with the new full scan (collects every running
//! rule exe, so the most recently launched game can win). Run: cargo run --release --example scan_cost
//! Both variants take one Toolhelp snapshot per scan, exactly like the widget's 4-second tick.
use std::time::Instant;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};

const RULES: [&str; 3] = ["RainbowSix.exe", "cs2.exe", "Story.exe"];
const SCANS: usize = 300;

fn exe_name(entry: &PROCESSENTRY32W) -> String {
    let end = entry.szExeFile.iter().position(|&n| n == 0).unwrap_or(entry.szExeFile.len());
    String::from_utf16_lossy(&entry.szExeFile[..end])
}

/// Old: stop at the first running game (boolean answer).
fn scan_early_exit() -> Option<bool> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let first = Process32FirstW(snapshot, &mut entry).is_ok();
        let mut next = first;
        let mut found = false;
        while next {
            if RULES.iter().any(|g| g.eq_ignore_ascii_case(&exe_name(&entry))) {
                found = true;
                break;
            }
            next = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        first.then_some(found)
    }
}

/// New: collect every running rule exe (no early exit).
fn scan_full() -> Option<Vec<String>> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let first = Process32FirstW(snapshot, &mut entry).is_ok();
        let mut found: Vec<String> = Vec::new();
        let mut next = first;
        while next {
            let name = exe_name(&entry);
            if let Some(rule) = RULES.iter().find(|g| g.eq_ignore_ascii_case(&name))
                && !found.iter().any(|e| e.eq_ignore_ascii_case(rule))
            {
                found.push((*rule).to_string());
            }
            next = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        first.then_some(found)
    }
}

fn main() {
    // Warm up.
    for _ in 0..20 {
        let _ = scan_early_exit();
        let _ = scan_full();
    }
    let t = Instant::now();
    for _ in 0..SCANS {
        let _ = scan_early_exit();
    }
    let old = t.elapsed().as_micros() as f64 / SCANS as f64;
    let t = Instant::now();
    for _ in 0..SCANS {
        let _ = scan_full();
    }
    let new = t.elapsed().as_micros() as f64 / SCANS as f64;
    println!("process scan, {SCANS} runs each (idle desktop, no games running):");
    println!("  old early-exit: {old:.0} us/scan");
    println!("  new full scan:  {new:.0} us/scan");
    println!("  delta:          {:+.0} us/scan ({:+.1}%)", new - old, (new - old) / old * 100.0);
    println!("widget tick every 4 s -> added CPU share: {:.4}% of one core", (new - old) / 4_000_000.0 * 100.0);
}
