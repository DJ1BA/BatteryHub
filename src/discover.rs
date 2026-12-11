//! Passive battery-report discovery (the time-limited scan idea from the MIT-licensed
//! battery-hub project, adapted to this codebase's HID diagnostics). Three separate steps:
//! collect observations, verify candidates against two user-confirmed levels, export a minimal
//! profile.
//!
//! Safety: the scan only listens (read-only HID open, no output/feature reports are ever sent),
//! and only on vendor-defined service collections of the one selected device - keyboard, mouse
//! and voice input reports are never recorded. Nothing is written to the device. A result is
//! always a *candidate*: a single matching field or several conflicting ones are kept for the
//! user to verify on the device, never promoted to a confirmed driver automatically. The
//! exported profile carries no serial number, no device path/address and no raw input reports.

/// One input report heard during the scan. `path` identifies the physical interface (two
/// receivers can share a VID/PID); it is kept in memory only and never exported.
#[derive(Clone, Debug)]
pub struct Observation {
    pub at: u64,
    pub path: String,
    pub data: Vec<u8>,
}

/// A level the user confirmed from the vendor app / device display at a known time.
#[derive(Clone, Debug)]
pub struct Confirmation {
    pub at: u64,
    pub level: i32,
}

/// A byte position that tracked both confirmed levels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldCandidate {
    /// First byte of the report as read (the report id for numbered reports).
    pub report_id: u8,
    /// Offset of the level byte within the report as read.
    pub offset: usize,
    pub matches1: usize,
    pub matches2: usize,
}

/// How long the passive scan listens.
pub const LISTEN_SECS: u64 = 60;
/// Observations this close to a confirmation count for it.
const WINDOW_SECS: u64 = 20;
/// A candidate must be stable: at least this many matching observations per level...
const MIN_MATCHES: usize = 3;
/// ...and at least 75% of the window's observations (a random byte rarely holds a level).
const STABLE_NUM: usize = 3;
const STABLE_DEN: usize = 4;

/// Only vendor-defined service collections are listened to. Generic desktop (keyboard/mouse),
/// consumer and telephony pages are never recorded.
pub fn is_service_collection(page: u16) -> bool {
    page >= 0xFF00
}

fn stable(matches: usize, total: usize) -> bool {
    matches >= MIN_MATCHES && matches * STABLE_DEN >= total * STABLE_NUM
}

/// Finds byte positions that held the first confirmed level around the first confirmation and
/// a different level around the second. Pure: the observations must already belong to one
/// physical interface (the session filters by path).
pub fn find_candidates(obs: &[Observation], confs: &[Confirmation]) -> Vec<FieldCandidate> {
    let Some(c1) = confs.first() else { return Vec::new() };
    let Some(c2) = confs.iter().find(|c| c.level != c1.level) else { return Vec::new() };
    if !(0..=100).contains(&c1.level) || !(0..=100).contains(&c2.level) {
        return Vec::new();
    }
    let near = |c: &Confirmation| -> Vec<&Observation> { obs.iter().filter(|o| o.at.abs_diff(c.at) <= WINDOW_SECS).collect() };
    let (o1, o2) = (near(c1), near(c2));
    if o1.len() < MIN_MATCHES || o2.len() < MIN_MATCHES {
        return Vec::new();
    }
    let Some(first) = o1.first() else { return Vec::new() };
    let (len, rid) = (first.data.len(), first.data[0]);
    let mut out = Vec::new();
    for off in 0..len {
        let m1 = o1.iter().filter(|o| o.data.len() == len && o.data[0] == rid && o.data[off] as i32 == c1.level).count();
        if !stable(m1, o1.len()) {
            continue;
        }
        let m2 = o2.iter().filter(|o| o.data.len() == len && o.data[0] == rid && o.data[off] as i32 == c2.level).count();
        if stable(m2, o2.len()) {
            out.push(FieldCandidate { report_id: rid, offset: off, matches1: m1, matches2: m2 });
        }
    }
    out
}

/// The minimal exportable profile: identity + the candidate field + the confirmed levels.
/// No serial, no path/address, no raw reports. Always marked a candidate.
pub fn export_profile(vid: u16, pid: u16, page: u16, usage: u16, cand: &FieldCandidate, levels: &[i32]) -> String {
    let levels = levels.iter().map(|l| l.to_string()).collect::<Vec<_>>().join(",");
    format!(
        "{{\"format\":1,\"status\":\"candidate\",\"vid\":\"{vid:04X}\",\"pid\":\"{pid:04X}\",\"usage_page\":\"{page:04X}\",\"usage_id\":\"{usage:04X}\",\"report_id\":{},\"offset\":{},\"encoding\":\"u8\",\"scale\":1,\"confirmed_levels\":[{levels}]}}\n",
        cand.report_id, cand.offset
    )
}

/// One discovery session, bound to a single physical interface (path). Observations from other
/// interfaces (e.g. a second receiver with the same VID/PID) are ignored.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub vid: u16,
    pub pid: u16,
    pub page: u16,
    pub usage: u16,
    pub path: String,
    pub observations: Vec<Observation>,
    pub confirmations: Vec<Confirmation>,
    pub candidates: Vec<FieldCandidate>,
    pub listening: bool,
}

impl Session {
    pub fn push(&mut self, o: Observation) {
        if o.path == self.path && is_service_collection(self.page) {
            self.observations.push(o);
        }
    }

    pub fn confirm(&mut self, level: i32, now: u64) {
        if (0..=100).contains(&level) {
            self.confirmations.push(Confirmation { at: now, level });
        }
    }

    pub fn analyze(&mut self) -> usize {
        self.candidates = find_candidates(&self.observations, &self.confirmations);
        self.candidates.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation(at: u64, path: &str, level_byte: u8, fill: u8) -> Observation {
        let mut data = vec![fill; 16];
        data[0] = 0x07; // report id
        data[5] = level_byte;
        Observation { at, path: path.into(), data }
    }

    fn confs() -> Vec<Confirmation> {
        vec![Confirmation { at: 100, level: 80 }, Confirmation { at: 200, level: 60 }]
    }

    #[test]
    fn a_stable_field_tracking_two_levels_is_found() {
        let mut obs = Vec::new();
        for i in 0..10 {
            obs.push(observation(90 + i * 2, "a", 80, (i * 7) as u8));
            obs.push(observation(190 + i * 2, "a", 60, (i * 13) as u8));
        }
        let c = find_candidates(&obs, &confs());
        assert_eq!(c.len(), 1, "exactly the level byte: {c:?}");
        assert_eq!(c[0].offset, 5);
        assert_eq!(c[0].report_id, 0x07);
    }

    #[test]
    fn random_bytes_do_not_make_a_candidate() {
        // Pseudo-random reports (no fixed level byte): with two different confirmed levels and
        // the stability requirement, a chance match does not survive.
        let mut obs = Vec::new();
        let mut seed = 12345u32;
        for i in 0..40 {
            let mut data = vec![0u8; 16];
            data[0] = 0x07;
            for b in data.iter_mut().skip(1) {
                seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                *b = (seed >> 16) as u8;
            }
            obs.push(Observation { at: 90 + (i % 20) * 2, path: "a".into(), data });
        }
        // The random fill never holds 80 around t=100 and 60 around t=200 stably.
        assert!(find_candidates(&obs, &confs()).is_empty());
    }

    #[test]
    fn no_reports_or_one_level_means_no_candidates() {
        assert!(find_candidates(&[], &confs()).is_empty());
        let o = vec![observation(100, "a", 80, 0)];
        // Only one confirmation: nothing to compare.
        assert!(find_candidates(&o, &[Confirmation { at: 100, level: 80 }]).is_empty());
        // Two confirmations of the SAME level: not a verification.
        assert!(find_candidates(&o, &[Confirmation { at: 100, level: 80 }, Confirmation { at: 200, level: 80 }]).is_empty());
        // Too few observations around a confirmation: not stable.
        let few = vec![observation(99, "a", 80, 0), observation(101, "a", 80, 0), observation(199, "a", 60, 0), observation(201, "a", 60, 0)];
        assert!(find_candidates(&few, &confs()).is_empty());
    }

    #[test]
    fn conflicting_fields_are_all_kept_as_candidates() {
        // Two bytes both track the levels (e.g. a duplicate field): both stay candidates,
        // none is auto-chosen.
        let mut obs = Vec::new();
        for i in 0..10 {
            let mut o1 = observation(90 + i * 2, "a", 80, 0);
            o1.data[9] = 80;
            let mut o2 = observation(190 + i * 2, "a", 60, 0);
            o2.data[9] = 60;
            obs.push(o1);
            obs.push(o2);
        }
        let c = find_candidates(&obs, &confs());
        assert_eq!(c.len(), 2);
        assert!(c.iter().any(|f| f.offset == 5) && c.iter().any(|f| f.offset == 9));
    }

    #[test]
    fn identical_vid_pid_receivers_are_not_mixed() {
        let mut session = Session { vid: 0x1234, pid: 0x5678, page: 0xFF00, usage: 0x0001, path: "receiver-a".into(), ..Default::default() };
        for i in 0..10 {
            // Same VID/PID, different physical receivers: only "receiver-a" is kept.
            session.push(observation(90 + i * 2, "receiver-a", 80, 0));
            session.push(observation(90 + i * 2, "receiver-b", 42, 0));
            session.push(observation(190 + i * 2, "receiver-a", 60, 0));
            session.push(observation(190 + i * 2, "receiver-b", 42, 0));
        }
        assert_eq!(session.observations.len(), 20);
        session.confirm(80, 100);
        session.confirm(60, 200);
        assert_eq!(session.analyze(), 1);
        assert_eq!(session.candidates[0].offset, 5);
    }

    #[test]
    fn only_vendor_service_collections_are_listened_to() {
        assert!(is_service_collection(0xFF00) && is_service_collection(0xFFAB));
        assert!(!is_service_collection(0x0001)); // generic desktop (keyboard/mouse)
        assert!(!is_service_collection(0x000C)); // consumer
        assert!(!is_service_collection(0x000B)); // telephony
        let mut session = Session { page: 0x0001, path: "a".into(), ..Default::default() };
        session.push(observation(100, "a", 80, 0));
        assert!(session.observations.is_empty(), "a keyboard collection is never recorded");
    }

    #[test]
    fn exported_profile_is_minimal_and_marked_candidate() {
        let cand = FieldCandidate { report_id: 7, offset: 5, matches1: 10, matches2: 10 };
        let json = export_profile(0x1234, 0x5678, 0xFF00, 0x0001, &cand, &[80, 60]);
        assert!(json.contains("\"status\":\"candidate\""));
        assert!(json.contains("\"vid\":\"1234\"") && json.contains("\"pid\":\"5678\""));
        assert!(json.contains("\"offset\":5") && json.contains("\"report_id\":7"));
        assert!(json.contains("\"confirmed_levels\":[80,60]"));
        // No serial, no address/path, no raw report bytes.
        assert!(!json.contains("path") && !json.contains("serial") && !json.contains("data"));
    }
}
