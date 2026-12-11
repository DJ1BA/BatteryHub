//! The local status snapshot (`--status`): one JSON document for scripts, overlays and a future
//! Stream Deck plugin. The running widget writes it next to the battery history on every poll
//! and every EQ state change; `--status` prints the file (or an offline document when the widget
//! is not running). Pure formatting here - no Win32, fully testable.

/// One device line of the snapshot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceLine {
    pub key: String,
    pub name: String,
    pub kind: String,
    pub percent: i32,
    pub charging: bool,
    pub full: bool,
    pub asleep: bool,
    pub connected: bool,
    pub via: String,
    pub source: String,
    pub measured_at: Option<u64>,
}

/// The headset-EQ automation state (mapped from the widget's n9 module).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct N9Status {
    pub auto: bool,
    pub paused: bool,
    pub busy: bool,
    pub applied: Option<(u32, String)>,
    pub pending: Option<(u32, String)>,
    pub desired: Option<(u32, String)>,
    pub active_rule_exe: Option<String>,
    pub active_output_name: Option<String>,
    pub running: Vec<String>,
    pub error: Option<String>,
}

/// JSON string escaping (quotes, backslash, control characters; UTF-8 passes through).
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn jstr(s: &str) -> String {
    format!("\"{}\"", esc(s))
}

fn jopt_str(v: &Option<String>) -> String {
    v.as_deref().map(jstr).unwrap_or_else(|| "null".into())
}

fn jpreset(v: &Option<(u32, String)>) -> String {
    match v {
        Some((id, name)) => format!("{{\"id\":{id},\"name\":{}}}", jstr(name)),
        None => "null".into(),
    }
}

/// The full snapshot document.
pub fn build_json(version: &str, now: u64, devices: &[DeviceLine], n9: &N9Status) -> String {
    let mut out = format!(
        "{{\"app\":\"BatteryHub\",\"version\":{},\"generated_at\":{now},\"widget_running\":true,\"devices\":[",
        jstr(version)
    );
    for (i, d) in devices.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"key\":{},\"name\":{},\"kind\":{},\"percent\":{},\"charging\":{},\"full\":{},\"asleep\":{},\"connected\":{},\"via\":{},\"source\":{},\"measured_at\":{}}}",
            jstr(&d.key),
            jstr(&d.name),
            jstr(&d.kind),
            d.percent,
            d.charging,
            d.full,
            d.asleep,
            d.connected,
            jstr(&d.via),
            jstr(&d.source),
            d.measured_at.map(|t| t.to_string()).unwrap_or_else(|| "null".into()),
        ));
    }
    out.push_str("],\"n9\":{");
    out.push_str(&format!(
        "\"auto\":{},\"paused\":{},\"busy\":{},\"applied\":{},\"pending\":{},\"desired\":{},\"active_rule_exe\":{},\"active_output_name\":{},\"running\":[",
        n9.auto,
        n9.paused,
        n9.busy,
        jpreset(&n9.applied),
        jpreset(&n9.pending),
        jpreset(&n9.desired),
        jopt_str(&n9.active_rule_exe),
        jopt_str(&n9.active_output_name),
    ));
    for (i, exe) in n9.running.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&jstr(exe));
    }
    out.push_str("],\"error\":");
    out.push_str(&jopt_str(&n9.error));
    out.push_str("}}");
    out
}

/// The document `--status` prints when the widget is not running (no live data is invented).
pub fn offline_json(version: &str, now: u64) -> String {
    format!("{{\"app\":\"BatteryHub\",\"version\":{},\"generated_at\":{now},\"widget_running\":false,\"devices\":[],\"n9\":null}}", jstr(version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(esc("a\"b\\c"), "a\\\"b\\\\c");
        assert_eq!(esc("line\nbreak\ttab\r"), "line\\nbreak\\ttab\\r");
        assert_eq!(esc("\u{1}"), "\\u0001");
        assert_eq!(esc("Мышь 鼠标"), "Мышь 鼠标");
    }

    #[test]
    fn snapshot_contains_the_states_scripts_need() {
        let devices = vec![DeviceLine {
            key: "atk-serial:1204".into(),
            name: "ATK N9 Ultra".into(),
            kind: "Headset".into(),
            percent: 60,
            charging: true,
            via: "2.4 GHz receiver".into(),
            source: "ATK HUB".into(),
            measured_at: Some(1_795_000_000),
            connected: true,
            ..Default::default()
        }];
        let n9 = N9Status {
            auto: true,
            applied: Some((1, "FPS Games".into())),
            pending: Some((2, "Main".into())),
            desired: Some((2, "Main".into())),
            active_rule_exe: Some("RainbowSix.exe".into()),
            running: vec!["RainbowSix.exe".into()],
            ..Default::default()
        };
        let json = build_json("0.1.0", 1_795_000_060, &devices, &n9);
        assert!(json.starts_with("{\"app\":\"BatteryHub\",\"version\":\"0.1.0\",\"generated_at\":1795000060,\"widget_running\":true"));
        assert!(json.contains("\"percent\":60"));
        assert!(json.contains("\"charging\":true"));
        assert!(json.contains("\"measured_at\":1795000000"));
        assert!(json.contains("\"source\":\"ATK HUB\""));
        // Applied and pending are separate fields.
        assert!(json.contains("\"applied\":{\"id\":1,\"name\":\"FPS Games\"}"));
        assert!(json.contains("\"pending\":{\"id\":2,\"name\":\"Main\"}"));
        assert!(json.contains("\"running\":[\"RainbowSix.exe\"]"));
        assert!(json.contains("\"error\":null"));
        // Balanced braces/brackets (a rough structural check).
        assert_eq!(json.matches('{').count(), json.matches('}').count());
        assert_eq!(json.matches('[').count(), json.matches(']').count());
    }

    #[test]
    fn offline_document_says_the_widget_is_not_running() {
        let json = offline_json("0.1.0", 42);
        assert!(json.contains("\"widget_running\":false"));
        assert!(json.contains("\"devices\":[]"));
        assert!(json.contains("\"n9\":null"));
        assert!(!json.contains("\"percent\""));
    }

    #[test]
    fn names_with_quotes_stay_valid_json_strings() {
        let devices = vec![DeviceLine { name: "Мышь \"Pro\" \\ 2".into(), ..Default::default() }];
        let json = build_json("0.1.0", 0, &devices, &N9Status::default());
        assert!(json.contains("\"name\":\"Мышь \\\"Pro\\\" \\\\ 2\""));
    }
}
