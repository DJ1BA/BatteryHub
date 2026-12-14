use std::cell::RefCell;
use std::time::{Duration, Instant};

use batteryhub::drivers::atk_serial::{N9_FPS_BANDS, N9Bands, apply_n9_eq, read_n9_eq};
use batteryhub::i18n::{tr, trf};
use batteryhub::util::{reg_get_string, reg_set_string};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer, WM_APP};

use super::{SETTINGS_KEY, post_from_thread};

#[path = "n9/editor.rs"]
pub mod editor;

pub const DONE: u32 = WM_APP + 21;
pub const TIMER: usize = 30;
const PROCESS_CHECK_MS: u32 = 4_000;
const READ_INTERVAL: Duration = Duration::from_secs(45);
const RETRY_INTERVAL: Duration = Duration::from_secs(15);
const VALUE: &str = "N9EqualizerV2";
const OLD_VALUE: &str = "N9EqualizerV1";
pub const MAX_PRESETS: usize = 32;
pub type PresetId = u32;
const FPS: PresetId = 1;
const MAIN: PresetId = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Preset {
    id: PresetId,
    name: String,
    bands: N9Bands,
}

/// An audio output assigned to a game rule: the endpoint the game's profile targets (for the
/// per-output EQ). Stored by id (stable) and name (display). Assigning it does not switch the
/// Windows default output - that stays an explicit owner decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputRef {
    pub id: String,
    pub name: String,
}

/// When a rule fires: the app is running, or its window is in the foreground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Running,
    Focus,
}

/// What happens when the rule stops matching: return to the normal profiles, or to the profiles
/// that were active before the rule fired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restore {
    Fallback,
    Previous,
}

/// One game rule: one or more .exe, a trigger, an optional audio-output constraint, a priority,
/// separate headset/mouse actions ("no change" = leave that device alone), a restore behaviour and
/// a low-battery warning flag. The headset preset is applied to the N9; the mouse profile is stored
/// and shown but only written once a confirmed writer for the exact revision exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameRule {
    pub name: String,
    pub exe: String,
    pub exes: Vec<String>,
    pub trigger: Trigger,
    pub preset: PresetId,
    /// "No change" for the headset: the rule does not touch the headset preset.
    pub no_headset: bool,
    pub mouse: Option<String>,
    pub priority: u32,
    pub restore: Restore,
    pub warn: bool,
    pub output: Option<OutputRef>,
}

impl GameRule {
    fn new(exe: &str, preset: PresetId) -> Self {
        Self {
            name: exe.into(),
            exe: exe.into(),
            exes: vec![exe.into()],
            trigger: Trigger::Running,
            preset,
            no_headset: false,
            mouse: None,
            priority: 50,
            restore: Restore::Fallback,
            warn: true,
            output: None,
        }
    }

    fn matches_exe(&self, executable: &str) -> bool {
        self.exes.iter().any(|e| e.eq_ignore_ascii_case(executable))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Preferences {
    profiles: Vec<Preset>,
    fps: PresetId,
    main: PresetId,
    auto: bool,
    rules: Vec<GameRule>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            profiles: vec![Preset { id: MAIN, name: "Main".into(), bands: [0; 10] }, Preset { id: FPS, name: "FPS Games".into(), bands: N9_FPS_BANDS }],
            fps: FPS,
            main: MAIN,
            auto: false,
            rules: Vec::new(),
        }
    }
}

impl Preferences {
    /// Formats: "1" (two fixed presets, game exe lines), "2" (named presets, game exe lines),
    /// "3" (named presets, `rule` lines with a per-game preset and an optional output). Older
    /// formats migrate: every old game exe becomes a rule with the FPS preset (the old behaviour).
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let first = lines.next()?;
        let (auto, fps, main, count, versioned, ver) = if first == "2" || first == "3" || first == "4" {
            let mut header = lines.next()?.split('\t');
            let values =
                (header.next()?, header.next()?.parse().ok()?, header.next()?.parse().ok()?, header.next()?.parse().ok()?, true, first.parse::<u32>().ok()?);
            if header.next().is_some() {
                return None;
            }
            values
        } else {
            (first, FPS, MAIN, 2, false, 1)
        };
        let auto = match auto {
            "1" => true,
            "0" => false,
            _ => return None,
        };
        if !(1..=MAX_PRESETS).contains(&count) {
            return None;
        }
        let mut profiles: Vec<Preset> = Vec::with_capacity(count);
        for index in 0..count {
            let line = lines.next()?;
            let (id, preset) = if versioned {
                let (id, rest) = line.split_once('\t')?;
                (id.parse().ok()?, rest)
            } else {
                (index as PresetId + 1, line)
            };
            let (name, levels) = preset.split_once('\t')?;
            let name = clean_name(name)?.to_string();
            let bands = levels.split(',').map(parse_gain).collect::<Option<Vec<_>>>()?.try_into().ok()?;
            if id == 0 || profiles.iter().any(|p| p.id == id || p.name.eq_ignore_ascii_case(&name)) {
                return None;
            }
            profiles.push(Preset { id, name, bands });
        }
        let rules = match ver {
            4 => rule_lines_v4(lines, &profiles)?,
            3 => rule_lines(lines, &profiles)?,
            _ => game_names(lines)?.into_iter().map(|exe| GameRule::new(&exe, fps)).collect(),
        };
        let prefs = Self { profiles, auto, fps, main, rules };
        (prefs.profile(fps).is_some() && prefs.profile(main).is_some()).then_some(prefs)
    }

    fn to_text(&self) -> String {
        let mut data = format!("4\n{}\t{}\t{}\t{}", u8::from(self.auto), self.fps, self.main, self.profiles.len());
        for preset in &self.profiles {
            let levels = preset.bands.iter().map(i8::to_string).collect::<Vec<_>>().join(",");
            data.push_str(&format!("\n{}\t{}\t{levels}", preset.id, preset.name));
        }
        for rule in &self.rules {
            let (oid, oname) = rule.output.as_ref().map(|o| (o.id.as_str(), o.name.as_str())).unwrap_or(("-", "-"));
            let exes = rule.exes.join(";");
            let mouse = rule.mouse.as_deref().unwrap_or("-");
            data.push_str(&format!(
                "\nrule4\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                rule.name,
                exes,
                rule.trigger as u8,
                rule.preset,
                u8::from(rule.no_headset),
                mouse,
                rule.priority,
                rule.restore as u8,
                u8::from(rule.warn),
                oid,
                oname,
                rule.exe
            ));
        }
        data
    }

    fn persist(&self) -> bool {
        reg_set_string(SETTINGS_KEY, VALUE, &self.to_text())
    }

    fn profile(&self, id: PresetId) -> Option<&Preset> {
        self.profiles.iter().find(|p| p.id == id)
    }
}

/// `rule\t<exe>\t<preset id>\t<output id | ->\t<output name | ->` lines.
fn rule_lines<'a>(lines: impl IntoIterator<Item = &'a str>, profiles: &[Preset]) -> Option<Vec<GameRule>> {
    let mut rules: Vec<GameRule> = Vec::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split('\t');
        if fields.next()? != "rule" {
            return None;
        }
        let exe = fields.next()?;
        let preset: PresetId = fields.next()?.parse().ok()?;
        let oid = fields.next()?;
        let oname = fields.next()?;
        if fields.next().is_some() {
            return None;
        }
        if !valid_exe(exe) || !profiles.iter().any(|p| p.id == preset) {
            return None;
        }
        let output = if oid == "-" && oname == "-" {
            None
        } else {
            if oid.len() > 200 || oname.len() > 200 || oid.chars().any(char::is_control) || oname.chars().any(char::is_control) {
                return None;
            }
            Some(OutputRef { id: oid.into(), name: oname.into() })
        };
        if rules.iter().any(|r| r.exe.eq_ignore_ascii_case(exe)) {
            return None;
        }
        let mut rule = GameRule::new(exe, preset);
        rule.output = output;
        rules.push(rule);
        if rules.len() > 40 {
            return None;
        }
    }
    Some(rules)
}

/// v4 `rule4` lines: name, exes(';'), trigger, preset, no_headset, mouse, priority, restore, warn,
/// output id, output name, primary exe.
fn rule_lines_v4<'a>(lines: impl IntoIterator<Item = &'a str>, profiles: &[Preset]) -> Option<Vec<GameRule>> {
    let mut rules: Vec<GameRule> = Vec::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut f = line.split('\t');
        if f.next()? != "rule4" {
            return None;
        }
        let name = f.next()?.to_string();
        let exes: Vec<String> = f.next()?.split(';').filter(|s| !s.is_empty()).map(str::to_string).collect();
        let trigger = match f.next()?.parse::<u8>().ok()? {
            1 => Trigger::Focus,
            _ => Trigger::Running,
        };
        let preset: PresetId = f.next()?.parse().ok()?;
        let no_headset = f.next()? == "1";
        let mouse = f.next().filter(|m| *m != "-").map(str::to_string);
        let priority: u32 = f.next()?.parse().ok()?;
        let restore = match f.next()?.parse::<u8>().ok()? {
            1 => Restore::Previous,
            _ => Restore::Fallback,
        };
        let warn = f.next()? == "1";
        let oid = f.next()?;
        let oname = f.next()?;
        let exe = f.next()?.to_string();
        if f.next().is_some() || exes.is_empty() || !exes.iter().all(|e| valid_exe(e)) || !profiles.iter().any(|p| p.id == preset) {
            return None;
        }
        let output = if oid == "-" && oname == "-" { None } else { Some(OutputRef { id: oid.into(), name: oname.into() }) };
        let mut rule = GameRule::new(&exe, preset);
        rule.name = name;
        rule.exes = exes;
        rule.trigger = trigger;
        rule.no_headset = no_headset;
        rule.mouse = mouse;
        rule.priority = priority.min(99);
        rule.restore = restore;
        rule.warn = warn;
        rule.output = output;
        rules.push(rule);
        if rules.len() > 40 {
            return None;
        }
    }
    Some(rules)
}

fn valid_exe(name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && name.to_ascii_lowercase().ends_with(".exe") && !name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}

fn clean_name(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty() && name.encode_utf16().count() <= 40 && !name.chars().any(char::is_control)).then_some(name)
}

fn parse_gain(text: &str) -> Option<i8> {
    let value: i8 = text.trim().parse().ok()?;
    (-12..=12).contains(&value).then_some(value)
}

fn game_names<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<Vec<String>> {
    let mut games: Vec<String> = Vec::new();
    for line in lines {
        let name = line.trim();
        if name.is_empty() {
            continue;
        }
        if name.len() > 200 || !name.to_ascii_lowercase().ends_with(".exe") || name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c)) {
            return None;
        }
        if !games.iter().any(|exe| exe.eq_ignore_ascii_case(name)) {
            games.push(name.into());
            if games.len() > 40 {
                return None;
            }
        }
    }
    Some(games)
}

#[derive(Clone, Copy)]
enum Work {
    Read,
    Apply(PresetId, N9Bands),
}

pub struct WorkResult {
    work: Work,
    result: Result<Option<N9Bands>, &'static str>,
}

#[derive(Default)]
struct State {
    preferences: Preferences,
    active: Option<N9Bands>,
    last_choice: Option<PresetId>,
    /// Running rule exes in order of first detection; the last one is the most recently launched
    /// game and wins when several games run at once.
    running: Vec<String>,
    /// The foreground .exe, for "window in focus" rules (refreshed on each scan).
    focus: Option<String>,
    /// Whether a game scan has happened at all (before the first scan, no game-based switching).
    scanned: bool,
    manual: Option<PresetId>,
    pending: Option<PresetId>,
    busy: bool,
    /// Manual pause of the automation (persisted): no game-based switching, manual choice still works.
    paused: bool,
    /// The rule that matched at the last scan (list index and restore behaviour).
    last_rule: Option<(usize, Restore)>,
    /// Restore behaviour of the last rule that stopped matching.
    last_restore: Option<Restore>,
    /// The profile targeted before the current rule episode fired (for Restore::Previous).
    before_rule: Option<PresetId>,
    /// Set on a game launch (none running -> some running), consumed once by the widget for the
    /// single low-battery warning per launch.
    game_launched: bool,
    last_action: Option<Instant>,
    retry_at: Option<Instant>,
    error: Option<&'static str>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The rule exes that are running right now (all of them, not just the first). None when the
/// process snapshot cannot be taken. Uses the same Toolhelp scan as before.
fn running_games(rules: &[GameRule]) -> Option<Vec<String>> {
    if rules.is_empty() {
        return Some(Vec::new());
    }
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let first = Process32FirstW(snapshot, &mut entry).is_ok();
        let mut found: Vec<String> = Vec::new();
        let mut next = first;
        while next {
            let end = entry.szExeFile.iter().position(|&n| n == 0).unwrap_or(entry.szExeFile.len());
            let executable = String::from_utf16_lossy(&entry.szExeFile[..end]);
            if let Some(rule) = rules.iter().find(|r| r.matches_exe(&executable))
                && !found.iter().any(|e| e.eq_ignore_ascii_case(&rule.exe))
            {
                found.push(rule.exe.clone());
            }
            next = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        first.then_some(found)
    }
}

/// The foreground window's process .exe (for "window in focus" rules). None when it cannot be read.
fn foreground_exe() -> Option<String> {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(h, windows::Win32::System::Threading::PROCESS_NAME_FORMAT(0), windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_string)
    }
}

impl State {
    fn active_profile(&self) -> Option<PresetId> {
        let matching = |preset: &Preset| self.active == Some(preset.bands);
        self.last_choice
            .and_then(|id| self.preferences.profile(id))
            .filter(|p| matching(p))
            .or_else(|| self.preferences.profiles.iter().find(|p| matching(p)))
            .map(|p| p.id)
    }

    /// The rule that wins when several match: highest numeric priority, then a focused window,
    /// then rule order. Manual choice overrides it until the game state changes.
    fn active_rule_index(&self) -> Option<usize> {
        if !self.preferences.auto || self.paused {
            return None;
        }
        let matches = |r: &GameRule| match r.trigger {
            Trigger::Running => self.running.iter().any(|e| r.matches_exe(e)),
            Trigger::Focus => self.focus.as_deref().is_some_and(|f| r.matches_exe(f)),
        };
        self.preferences
            .rules
            .iter()
            .enumerate()
            .filter(|(_, r)| matches(r))
            .max_by(|(ia, a), (ib, b)| {
                a.priority.cmp(&b.priority).then_with(|| (a.trigger == Trigger::Focus).cmp(&(b.trigger == Trigger::Focus))).then_with(|| ia.cmp(ib))
            })
            .map(|(index, _)| index)
    }

    fn active_rule(&self) -> Option<&GameRule> {
        self.active_rule_index().map(|index| &self.preferences.rules[index])
    }

    /// Updates the running set and the winning rule, including foreground-only changes.
    fn update_games(&mut self, now: &[String]) {
        let before_any = !self.running.is_empty();
        // Keep the detection order of the games that keep running; append newly seen ones last.
        let mut order: Vec<String> = self.running.iter().filter(|exe| now.iter().any(|n| n.eq_ignore_ascii_case(exe))).cloned().collect();
        for exe in now {
            if !order.iter().any(|e| e.eq_ignore_ascii_case(exe)) {
                order.push(exe.clone());
            }
        }
        let running_changed = self.running != order;
        let launched = !before_any && !order.is_empty();
        self.running = order;
        self.scanned = true;
        let rule_changed = self.note_rule();
        if running_changed || rule_changed {
            // A game-state transition ends a manual override (the old rule), and re-queues the
            // assignment that is relevant now - never a stale one from before the transition.
            self.manual = None;
            self.retry_at = None;
            self.pending = self.desired();
        }
        if launched && self.active_rule().is_some_and(|rule| rule.warn) {
            self.game_launched = true;
        }
    }

    fn desired(&self) -> Option<PresetId> {
        if !self.preferences.auto {
            return None;
        }
        if self.paused {
            return self.manual;
        }
        if let Some(m) = self.manual {
            return Some(m);
        }
        if let Some(r) = self.active_rule() {
            // "No change": the rule leaves the headset preset as it is.
            return if r.no_headset { None } else { Some(r.preset) };
        }
        (self.scanned && !self.preferences.rules.is_empty()).then(|| self.fallback_target())
    }

    /// Where to return when no rule matches: the normal Main profile, or the profile that was
    /// targeted before the last rule episode fired (Restore::Previous).
    fn fallback_target(&self) -> PresetId {
        if self.last_restore == Some(Restore::Previous) { self.before_rule.unwrap_or(self.preferences.main) } else { self.preferences.main }
    }

    /// Notices rule transitions: remembers the pre-rule profile when a rule starts matching and
    /// the ended rule's restore behaviour when it stops. Called after each scan.
    fn note_rule(&mut self) -> bool {
        let now = self.active_rule_index().map(|index| (index, self.preferences.rules[index].restore));
        match (self.last_rule, now) {
            (None, Some(_)) => {
                self.before_rule = Some(self.active_profile().or(self.manual).unwrap_or_else(|| self.fallback_target()));
                self.last_restore = None;
            }
            (Some((_, restore)), None) => {
                self.last_restore = Some(restore);
            }
            _ => {}
        }
        std::mem::replace(&mut self.last_rule, now) != now
    }

    /// Pausing keeps the current curve and allows a manual choice; resuming ends that temporary
    /// manual override and re-queues what the rules want now.
    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.pending = None;
        } else {
            self.manual = None;
            self.retry_at = None;
            self.pending = self.desired();
        }
    }

    fn select_manually(&mut self, id: PresetId) {
        if self.preferences.profile(id).is_some() {
            self.manual = Some(id);
            self.pending = Some(id);
            self.retry_at = None;
        }
    }

    fn work(&mut self, scan: bool) -> Option<Work> {
        if scan && self.preferences.auto && !self.paused && !self.preferences.rules.is_empty() {
            // Only subscribe to the foreground window when a "focus" rule exists.
            if self.preferences.rules.iter().any(|r| r.trigger == Trigger::Focus) {
                self.focus = foreground_exe();
            }
            if let Some(now) = running_games(&self.preferences.rules) {
                self.update_games(&now);
            }
        }
        if self.busy {
            return None;
        }
        // Only the last still-relevant assignment is applied when the port frees: a queued
        // preset that is no longer what automation wants (and was not a manual choice) is dropped.
        if self.pending.is_some_and(|id| self.manual.is_none() && self.desired() != Some(id)) {
            self.pending = self.desired();
        }
        if let Some(id) = self.pending.take()
            && let Some(preset) = self.preferences.profile(id)
        {
            return Some(Work::Apply(id, preset.bands));
        }
        if self.retry_at.is_some_and(|until| Instant::now() < until) {
            return None;
        }
        if let Some(id) = self.desired()
            && let Some(preset) = self.preferences.profile(id)
        {
            if self.active != Some(preset.bands) {
                return Some(Work::Apply(id, preset.bands));
            }
            self.last_choice = Some(id);
        }
        if self.last_action.is_none_or(|when| when.elapsed() >= READ_INTERVAL) {
            return Some(Work::Read);
        }
        None
    }
}

pub fn init(main: HWND) {
    let preferences = [VALUE, OLD_VALUE].into_iter().find_map(|key| reg_get_string(SETTINGS_KEY, key).and_then(|s| Preferences::parse(&s))).unwrap_or_default();
    let paused = batteryhub::util::reg_get_dword(SETTINGS_KEY, PAUSED_VALUE).is_some_and(|v| v != 0);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.preferences = preferences;
        s.paused = paused;
    });
    set_timer(main);
}

const PAUSED_VALUE: &str = "N9AutomationPaused";

fn set_timer(main: HWND) {
    unsafe {
        if STATE.with(|s| {
            let s = s.borrow();
            s.preferences.auto && !s.paused && !s.preferences.rules.is_empty()
        }) {
            SetTimer(Some(main), TIMER, PROCESS_CHECK_MS, None);
        } else {
            let _ = KillTimer(Some(main), TIMER);
        }
    }
}

pub fn status_text() -> String {
    STATE.with(|s| {
        let s = s.borrow();
        let mut text = if s.busy {
            tr("Talking to the headset...")
        } else if let Some(error) = s.error {
            match error {
                "The headset port is busy. Quit ATK HUB from its tray menu, then try again." => tr("The port is busy. Quit ATK HUB from its tray menu."),
                "Turn on the headset and link it to the receiver first." => tr("Turn on the headset and link it to the receiver."),
                "Connect one ATK N9 Ultra 2.4 GHz receiver." => tr("Connect one ATK N9 Ultra receiver."),
                _ => trf("Headset equalizer: {error}", &[("error", error)]),
            }
        } else if let Some(preset) = s.active_profile().and_then(|id| s.preferences.profile(id)) {
            trf("Active: {name}", &[("name", &preset.name)])
        } else if s.last_action.is_some() {
            tr("The headset has a different curve.")
        } else {
            tr("Waiting for headset data...")
        };
        // Applied and waiting are shown separately: a queued assignment is not yet in the headset.
        if let Some(pending) = s.pending.and_then(|id| s.preferences.profile(id))
            && s.active_profile() != Some(pending.id)
        {
            text += &format!(" · {}", trf("waiting: {name}", &[("name", &pending.name)]));
        }
        if let Some(rule) = s.active_rule() {
            text += &format!(" · {}", trf("rule: {name}", &[("name", &rule.name)]));
        }
        if s.paused {
            text += &format!(" · {}", tr("automation paused"));
        }
        text
    })
}

pub fn labels() -> (Vec<(PresetId, String)>, Option<PresetId>) {
    STATE.with(|s| {
        let s = s.borrow();
        (s.preferences.profiles.iter().map(|p| (p.id, p.name.clone())).collect(), s.active_profile())
    })
}

/// Data for the local `--status` JSON (scripts, overlays, a future Stream Deck plugin).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub auto: bool,
    pub paused: bool,
    pub busy: bool,
    pub applied: Option<(PresetId, String)>,
    pub pending: Option<(PresetId, String)>,
    pub desired: Option<(PresetId, String)>,
    pub active_rule_exe: Option<String>,
    pub active_output: Option<OutputRef>,
    pub running: Vec<String>,
    pub error: Option<String>,
}

pub fn status_snapshot() -> StatusSnapshot {
    STATE.with(|s| {
        let s = s.borrow();
        let name = |id: PresetId| s.preferences.profile(id).map(|p| (id, p.name.clone()));
        let rule = s.active_rule();
        StatusSnapshot {
            auto: s.preferences.auto,
            paused: s.paused,
            busy: s.busy,
            applied: s.active_profile().and_then(name),
            pending: s.pending.and_then(name),
            desired: s.desired().and_then(name),
            active_rule_exe: rule.map(|r| r.exe.clone()),
            active_output: rule.and_then(|r| r.output.clone()),
            running: s.running.clone(),
            error: s.error.map(str::to_string),
        }
    })
}

/// The hotkey action: toggle between the FPS Games and Main role presets (a manual choice).
pub fn toggle_roles(main: HWND) {
    let target = STATE.with(|s| {
        let s = s.borrow();
        if s.active_profile() == Some(s.preferences.fps) { s.preferences.main } else { s.preferences.fps }
    });
    select(main, target);
}

/// Manual pause of the automation (persisted). Manual preset choice still applies while paused.
pub fn toggle_paused(main: HWND) {
    set_paused(main, !paused());
}

/// Pause applied live and persisted, so every entry point (tray, editor, main window) shares it.
pub fn set_paused(main: HWND, paused: bool) {
    STATE.with(|s| s.borrow_mut().set_paused(paused));
    batteryhub::util::reg_set_dword(SETTINGS_KEY, PAUSED_VALUE, u32::from(paused));
    set_timer(main);
    tick(main, super::has_n9(), !paused);
    editor::refresh_status();
}

pub fn paused() -> bool {
    STATE.with(|s| s.borrow().paused)
}

/// Consumes the game-launch flag (one low-battery warning per launch, on the widget side).
pub fn take_game_launch() -> bool {
    STATE.with(|s| std::mem::take(&mut s.borrow_mut().game_launched))
}

pub fn tick(main: HWND, connected: bool, scan: bool) {
    let work = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !connected && s.pending.is_none() {
            s.active = None;
            s.last_action = None;
            return None;
        }
        let work = s.work(scan)?;
        s.busy = true;
        Some(work)
    });
    if let Some(work) = work {
        editor::refresh_status();
        post_from_thread(main, DONE, move || {
            let result = match work {
                Work::Read => read_n9_eq(),
                Work::Apply(_, bands) => apply_n9_eq(bands).map(|()| Some(bands)),
            };
            WorkResult { work, result }
        });
    }
}

pub fn select(main: HWND, id: PresetId) {
    STATE.with(|s| s.borrow_mut().select_manually(id));
    tick(main, true, false);
}

pub fn finished(main: HWND, result: WorkResult) {
    let queued = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.last_action = Some(Instant::now());
        s.busy = false;
        s.error = result.result.as_ref().err().copied();
        s.active = result.result.ok().flatten();
        s.retry_at = s.error.map(|_| Instant::now() + RETRY_INTERVAL);
        if s.error.is_none()
            && let Work::Apply(role, _) = result.work
        {
            s.last_choice = Some(role);
        }
        s.pending.is_some()
    });
    editor::refresh_status();
    if queued {
        tick(main, true, false);
    }
}

fn save(main: HWND, preferences: Preferences) -> bool {
    if !preferences.persist() {
        return false;
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let rules_changed = s.preferences.auto != preferences.auto
            || s.preferences.rules != preferences.rules
            || s.preferences.fps != preferences.fps
            || s.preferences.main != preferences.main
            || s.manual.is_some_and(|id| preferences.profile(id).is_none());
        s.preferences = preferences;
        if rules_changed {
            s.running.clear();
            s.focus = None;
            s.scanned = false;
            s.manual = None;
            s.retry_at = None;
            s.pending = None;
            s.last_rule = None;
            s.last_restore = None;
            s.before_rule = None;
        }
    });
    set_timer(main);
    true
}

/// Automation on/off, applied live and persisted (one source of truth with the editor's checkbox).
pub fn set_auto(main: HWND, auto: bool) {
    let prefs = STATE.with(|s| {
        let mut prefs = s.borrow().preferences.clone();
        prefs.auto = auto;
        prefs
    });
    if save(main, prefs) {
        tick(main, super::has_n9(), true);
        editor::refresh_status();
    }
}

pub fn auto_enabled() -> bool {
    STATE.with(|s| s.borrow().preferences.auto)
}

/// The rule that currently wins (name), for the editor and the main window's Rules section.
pub fn active_rule_name() -> Option<String> {
    STATE.with(|s| s.borrow().active_rule().map(|r| r.name.clone()))
}

pub fn open(main: HWND, games: bool) {
    batteryhub::main_window::ensure_open();
    editor::show(main, games);
}

pub fn refresh_theme() {
    editor::refresh_theme();
}

pub fn pre_translate(msg: &windows::Win32::UI::WindowsAndMessaging::MSG) -> bool {
    editor::pre_translate(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game_preferences() -> Preferences {
        Preferences { auto: true, rules: vec![GameRule::new("RainbowSix.exe", FPS)], ..Default::default() }
    }

    #[test]
    fn fresh_settings_offer_two_presets_and_apply_neither_automatically() {
        let mut state = State::default();
        assert_eq!(state.preferences.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Main", "FPS Games"]);
        assert_eq!(state.preferences.profile(state.preferences.main).unwrap().bands, [0; 10]);
        assert!(!state.preferences.auto && state.preferences.rules.is_empty());
        assert_eq!(Preferences::parse(&state.preferences.to_text()), Some(state.preferences.clone()));
        state.update_games(&siege());
        assert_eq!(state.desired(), None);
        assert!(!matches!(state.work(true), Some(Work::Apply(_, _))));
        state.select_manually(FPS);
        assert!(matches!(state.work(false), Some(Work::Apply(FPS, _))));
        state.preferences.auto = true;
        state.manual = None;
        assert_eq!(state.desired(), None, "enabling an empty rule list leaves the headset alone");
    }

    fn siege() -> Vec<String> {
        vec!["RainbowSix.exe".into()]
    }

    #[test]
    fn process_transition_ends_manual_override() {
        let mut state = State { preferences: game_preferences(), ..Default::default() };
        state.update_games(&[]);
        assert_eq!(state.desired(), Some(MAIN));
        state.update_games(&siege());
        assert_eq!(state.desired(), Some(FPS));
        state.manual = Some(MAIN);
        state.update_games(&siege());
        assert_eq!(state.desired(), Some(MAIN));
        state.update_games(&[]);
        assert_eq!(state.manual, None);
        assert_eq!(state.desired(), Some(MAIN));
    }

    #[test]
    fn most_recently_launched_game_wins_and_manual_overrides_until_transition() {
        let mut prefs = game_preferences();
        prefs.profiles.push(Preset { id: 8, name: "Story".into(), bands: [3; 10] });
        prefs.rules.push(GameRule::new("Story.exe", 8));
        let mut state = State { preferences: prefs, ..Default::default() };
        state.update_games(&siege());
        assert_eq!(state.desired(), Some(FPS));
        // A second game launches: its rule wins (most recent launch).
        state.update_games(&["RainbowSix.exe".into(), "Story.exe".into()]);
        assert_eq!(state.desired(), Some(8));
        assert_eq!(state.active_rule().unwrap().exe, "Story.exe");
        // Manual choice overrides the running games...
        state.manual = Some(MAIN);
        assert_eq!(state.desired(), Some(MAIN));
        // ...until the game state changes again.
        state.update_games(&["Story.exe".into()]);
        assert_eq!(state.manual, None);
        assert_eq!(state.desired(), Some(8));
    }

    #[test]
    fn pause_stops_game_switching_but_keeps_manual_choice() {
        let mut state = State { preferences: game_preferences(), ..Default::default() };
        state.update_games(&siege());
        assert_eq!(state.desired(), Some(FPS));
        state.set_paused(true);
        assert_eq!(state.desired(), None);
        state.manual = Some(MAIN);
        assert_eq!(state.desired(), Some(MAIN));
        // Resuming ends the temporary manual override: the running game's rule wins again.
        state.set_paused(false);
        assert_eq!(state.desired(), Some(FPS));
        assert_eq!(state.pending, Some(FPS));
    }

    #[test]
    fn focusing_an_already_running_app_replaces_the_manual_override() {
        let mut preferences = game_preferences();
        preferences.rules[0].trigger = Trigger::Focus;
        let mut state = State { preferences, ..State::default() };
        state.update_games(&siege());
        state.select_manually(MAIN);
        assert!(matches!(state.work(false), Some(Work::Apply(MAIN, _))));

        state.focus = Some("RainbowSix.exe".into());
        state.update_games(&siege());
        assert!(matches!(state.work(false), Some(Work::Apply(FPS, _))));
    }

    #[test]
    fn previous_profile_restores_the_actual_headset_curve_after_game_exit() {
        let mut preferences = game_preferences();
        preferences.rules[0].restore = Restore::Previous;
        preferences.profiles.push(Preset { id: 8, name: "Custom".into(), bands: [3; 10] });
        let mut state = State { preferences, active: Some([3; 10]), ..State::default() };
        state.update_games(&siege());
        assert!(matches!(state.work(false), Some(Work::Apply(FPS, _))));

        state.active = state.preferences.profile(FPS).map(|preset| preset.bands);
        state.update_games(&[]);
        assert!(matches!(state.work(false), Some(Work::Apply(8, bands)) if bands == [3; 10]));
    }

    #[test]
    fn rule_with_low_battery_warnings_disabled_does_not_queue_one() {
        let mut preferences = game_preferences();
        preferences.rules[0].warn = false;
        let mut state = State { preferences, ..State::default() };
        state.update_games(&siege());
        assert_eq!(state.desired(), Some(FPS));
        assert!(!state.game_launched);
    }

    #[test]
    fn automation_detects_a_real_running_windows_executable() {
        let executable = std::env::current_exe().unwrap();
        let executable = executable.file_name().unwrap().to_str().unwrap();
        let mut preferences = game_preferences();
        preferences.rules[0] = GameRule::new(executable, FPS);
        let mut state = State { preferences, ..State::default() };

        assert!(matches!(state.work(true), Some(Work::Apply(FPS, _))));
        assert_eq!(state.active_rule().unwrap().exe, executable);
    }

    #[test]
    fn stale_pending_is_replaced_by_the_relevant_assignment() {
        let mut state = State { preferences: game_preferences(), ..Default::default() };
        state.update_games(&siege());
        state.pending = Some(FPS); // queued while the port was busy
        state.busy = true;
        assert!(state.work(false).is_none());
        // The game exits while the port is busy: the queued FPS preset is no longer relevant.
        state.update_games(&[]);
        assert_eq!(state.pending, Some(MAIN));
        state.busy = false;
        let work = state.work(false).unwrap();
        assert!(matches!(work, Work::Apply(MAIN, _)));
    }

    #[test]
    fn game_launch_flag_is_set_once_per_launch() {
        let mut state = State { preferences: game_preferences(), ..Default::default() };
        state.update_games(&[]);
        assert!(!state.game_launched);
        state.update_games(&siege());
        assert!(state.game_launched);
        state.game_launched = false; // consumed by the widget
        state.update_games(&siege());
        assert!(!state.game_launched, "still running: no new launch");
        state.update_games(&[]);
        state.update_games(&siege());
        assert!(state.game_launched, "a new launch re-arms the warning");
    }

    #[test]
    fn preferences_migrate_and_keep_new_presets_and_assigned_ids() {
        let old = "1\nFPS Games\t-5,-4,-3,-2,-1,0,1,2,1,0\nMain\t2,2,1,0,-1,0,1,1,0,0\nRainbowSix.exe\nRAINBOWSIX.EXE";
        let mut prefs = Preferences::parse(old).unwrap();
        assert!(prefs.auto);
        assert_eq!((prefs.fps, prefs.main), (FPS, MAIN));
        assert_eq!(prefs.profiles.iter().map(|preset| preset.id).collect::<Vec<_>>(), vec![FPS, MAIN]);
        assert_eq!(prefs.profile(MAIN).unwrap().bands, batteryhub::drivers::atk_serial::N9_MAIN_BANDS);
        assert_eq!(prefs.rules, game_preferences().rules);
        assert!(Preferences::parse(&old.replace("-5,", "-13,")).is_none());
        assert!(Preferences::parse(&old.replace("RainbowSix.exe", "RainbowSix")).is_none());
        prefs.profiles.push(Preset { id: 8, name: "Story game".into(), bands: [3; 10] });
        prefs.main = 8;
        assert_eq!(Preferences::parse(&prefs.to_text()), Some(prefs));
    }

    #[test]
    fn v2_games_migrate_to_fps_rules_and_v4_round_trips() {
        let v2 = "2\n1\t1\t2\t2\n1\tFPS Games\t-5,-4,-3,-2,-1,0,1,2,1,0\n2\tMain\t2,2,1,0,-1,0,1,1,0,0\nRainbowSix.exe\nR6.exe";
        let prefs = Preferences::parse(v2).unwrap();
        assert_eq!(prefs.rules.len(), 2);
        assert!(prefs.rules.iter().all(|r| r.preset == FPS && r.output.is_none() && r.trigger == Trigger::Running));
        assert_eq!(prefs.rules[0].exe, "RainbowSix.exe");
        // v3 (single exe + preset + output) migrates to v4 rules.
        let v3 = "3\n1\t1\t2\t2\n1\tFPS Games\t-5,-4,-3,-2,-1,0,1,2,1,0\n2\tMain\t2,2,1,0,-1,0,1,1,0,0\nrule\tRainbowSix.exe\t1\t-\t-";
        let p3 = Preferences::parse(v3).unwrap();
        assert_eq!(p3.rules[0].exes, vec!["RainbowSix.exe".to_string()]);
        // v4 with multiple exes, focus, priority, mouse, restore round-trips.
        let mut prefs = game_preferences();
        prefs.rules[0].preset = MAIN;
        prefs.rules[0].exes = vec!["RainbowSix.exe".into(), "R6.exe".into()];
        prefs.rules[0].trigger = Trigger::Focus;
        prefs.rules[0].priority = 80;
        prefs.rules[0].mouse = Some("Игра".into());
        prefs.rules[0].restore = Restore::Previous;
        prefs.rules[0].output = Some(OutputRef { id: "{0}.abc".into(), name: "Speakers (N9 Ultra)".into() });
        prefs.rules.push(GameRule::new("Story.exe", FPS));
        let text = prefs.to_text();
        assert!(text.starts_with("4\n"));
        assert_eq!(Preferences::parse(&text), Some(prefs));
        // Bad rules are refused: unknown preset, bad exe, extra fields.
        assert!(Preferences::parse(&text.replace("RainbowSix.exe;R6.exe\t1\t2", "RainbowSix.exe;R6.exe\t1\t99")).is_none());
        assert!(Preferences::parse(&text.replace("RainbowSix.exe", "RainbowSix")).is_none());
        assert!(Preferences::parse(&format!("{text}\nrule4\tX\tX.exe\t0\t1\t0\t-\t50\t0\t1\t-\t-\tX.exe\textra")).is_none());
    }

    #[test]
    fn focus_loss_returns_to_main_and_previous_restore_keeps_the_old_profile() {
        let mut prefs = game_preferences();
        prefs.rules[0].trigger = Trigger::Focus;
        let mut state = State { preferences: prefs, ..Default::default() };
        state.update_games(&[]);
        assert_eq!(state.desired(), Some(MAIN));
        // The game window takes focus: the rule fires.
        state.focus = Some("RainbowSix.exe".into());
        state.update_games(&[]);
        assert_eq!(state.desired(), Some(FPS));
        // Focus leaves the game (running set unchanged): back to Main.
        state.focus = Some("explorer.exe".into());
        state.update_games(&[]);
        assert_eq!(state.desired(), Some(MAIN));
        assert_eq!(state.active_rule(), None);

        // Restore::Previous returns to the profile targeted before the rule fired, not Main.
        let mut prefs = game_preferences();
        prefs.rules[0].trigger = Trigger::Focus;
        prefs.rules[0].restore = Restore::Previous;
        let mut state = State { preferences: prefs, ..Default::default() };
        state.update_games(&[]);
        state.manual = Some(FPS); // the user's curve before the game takes focus
        state.focus = Some("RainbowSix.exe".into());
        state.update_games(&[]);
        assert_eq!(state.before_rule, Some(FPS));
        state.manual = None; // no override while the game runs
        state.focus = Some("explorer.exe".into());
        state.update_games(&[]);
        assert_eq!(state.desired(), Some(FPS), "previous profile restored");
        // A new episode remembers the restored profile as its base.
        state.focus = Some("RainbowSix.exe".into());
        state.update_games(&[]);
        state.focus = None;
        state.update_games(&[]);
        assert_eq!(state.desired(), Some(FPS));
    }

    #[test]
    fn fallback_restore_always_returns_to_main() {
        let mut prefs = game_preferences();
        prefs.rules[0].restore = Restore::Fallback;
        let mut state = State { preferences: prefs, ..Default::default() };
        state.update_games(&[]);
        state.manual = Some(FPS);
        state.update_games(&siege());
        assert_eq!(state.desired(), Some(FPS));
        state.update_games(&[]);
        assert_eq!(state.desired(), Some(MAIN), "fallback ignores the pre-rule profile");
    }

    #[test]
    fn output_follows_the_winning_rule_and_disappears_with_it() {
        let mut prefs = game_preferences();
        prefs.rules[0].output = Some(OutputRef { id: "{0}.n9".into(), name: "Speakers (N9 Ultra)".into() });
        prefs.profiles.push(Preset { id: 8, name: "Story".into(), bands: [3; 10] });
        let mut second = GameRule::new("Story.exe", 8);
        second.priority = 80;
        second.output = Some(OutputRef { id: "{0}.hdmi".into(), name: "Odyssey G5 (NVIDIA)".into() });
        prefs.rules.push(second);
        let mut state = State { preferences: prefs, ..Default::default() };
        state.update_games(&siege());
        assert_eq!(state.active_rule().unwrap().output.as_ref().unwrap().id, "{0}.n9");
        // The higher-priority game wins: its output is the rule's target now.
        state.update_games(&["RainbowSix.exe".into(), "Story.exe".into()]);
        assert_eq!(state.active_rule().unwrap().output.as_ref().unwrap().id, "{0}.hdmi");
        // No game runs: no rule output.
        state.update_games(&[]);
        assert!(state.active_rule().is_none());
    }

    #[test]
    fn priority_then_focus_then_order_picks_the_winning_rule() {
        let mut prefs = game_preferences();
        prefs.profiles.push(Preset { id: 8, name: "Story".into(), bands: [3; 10] });
        let mut low = GameRule::new("RainbowSix.exe", FPS);
        low.priority = 40;
        let mut high = GameRule::new("Story.exe", 8);
        high.priority = 80;
        prefs.rules = vec![low, high];
        let mut state = State { preferences: prefs, ..Default::default() };
        state.update_games(&["RainbowSix.exe".into(), "Story.exe".into()]);
        assert_eq!(state.active_rule().unwrap().exe, "Story.exe", "higher priority wins");
        // Equal priority: a focused rule wins over a merely running one.
        state.preferences.rules[0].priority = 80;
        state.preferences.rules[0].trigger = Trigger::Focus;
        state.focus = Some("RainbowSix.exe".into());
        assert_eq!(state.active_rule().unwrap().exe, "RainbowSix.exe");
        // "No change" leaves the headset preset untouched.
        state.preferences.rules[0].no_headset = true;
        assert_eq!(state.desired(), None);
    }
}
