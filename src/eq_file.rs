//! The single-preset `.eq` file shared by BatteryHub and ATK HUB:
//! `{"name":"...","value":[10 gains],"type":"default","eqId":5}`.
//!
//! BatteryHub's export already writes this shape; the import here reads it back (and files ATK
//! HUB exported), validating the name and the ten gains BEFORE anything is saved. A file that is
//! damaged, has the wrong band count or out-of-range gains is refused whole. Importing never
//! applies the curve to the headset - that stays a separate explicit action.

pub const EQ_BANDS: usize = 10;
pub const EQ_GAIN_MIN: i8 = -12;
pub const EQ_GAIN_MAX: i8 = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EqFile {
    pub name: String,
    pub bands: [i8; EQ_BANDS],
}

/// Serializes to the ATK HUB / BatteryHub `.eq` shape (same as the editor's existing export).
pub fn to_eq(name: &str, bands: &[i8; EQ_BANDS]) -> String {
    let name = name.replace('\\', "\\\\").replace('"', "\\\"");
    let values = bands.iter().map(i8::to_string).collect::<Vec<_>>().join(",");
    format!("{{\"name\":\"{name}\",\"value\":[{values}],\"type\":\"default\",\"eqId\":5}}\n")
}

/// Reads the JSON string value of `"key"` (handles \" and \\ escapes). None if absent.
fn json_string(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let start = text.find(&pat)? + pat.len();
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let mut chars = rest.strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            },
            c => out.push(c),
        }
    }
    None // unterminated string
}

/// Reads the integer array value of `"key"`. None if absent or not a clean array of integers.
fn json_int_array(text: &str, key: &str) -> Option<Vec<i64>> {
    let pat = format!("\"{key}\"");
    let start = text.find(&pat)? + pat.len();
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('[')?;
    let end = rest.find(']')?;
    let body = rest[..end].trim();
    if body.is_empty() {
        return Some(Vec::new());
    }
    body.split(',').map(|v| v.trim().parse::<i64>().ok()).collect()
}

/// Parses and validates a `.eq` file. The name must be non-empty; exactly ten gains, each in
/// -12..=12. `eqId`/`type` are accepted as written by ATK HUB / BatteryHub but not required.
pub fn parse_eq(text: &str) -> Result<EqFile, String> {
    let name = json_string(text, "name").ok_or("нет поля name")?;
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("пустое название пресета".into());
    }
    if name.chars().count() > 40 {
        return Err("название длиннее 40 символов".into());
    }
    let values = json_int_array(text, "value").ok_or("нет массива value")?;
    if values.len() != EQ_BANDS {
        return Err(format!("ожидалось {EQ_BANDS} полос, получено {}", values.len()));
    }
    let mut bands = [0i8; EQ_BANDS];
    for (i, v) in values.iter().enumerate() {
        if !(*v >= EQ_GAIN_MIN as i64 && *v <= EQ_GAIN_MAX as i64) {
            return Err(format!("полоса {}: значение {v} вне диапазона {EQ_GAIN_MIN}..{EQ_GAIN_MAX}", i + 1));
        }
        bands[i] = *v as i8;
    }
    Ok(EqFile { name, bands })
}

/// A name that does not collide with `existing` (case-insensitive): "Name", "Name (2)", ...
pub fn unique_name(base: &str, existing: &[String]) -> String {
    if !existing.iter().any(|n| n.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base} ({i})"))
        .find(|candidate| !existing.iter().any(|n| n.eq_ignore_ascii_case(candidate)))
        .unwrap_or_else(|| base.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "{\"name\":\"FPS Games\",\"value\":[-5,-4,-3,-2,-1,0,1,2,1,0],\"type\":\"default\",\"eqId\":5}\n";

    #[test]
    fn round_trip() {
        let f = parse_eq(SAMPLE).unwrap();
        assert_eq!(f.name, "FPS Games");
        assert_eq!(f.bands, [-5, -4, -3, -2, -1, 0, 1, 2, 1, 0]);
        assert_eq!(parse_eq(&to_eq(&f.name, &f.bands)).unwrap(), f);
    }

    #[test]
    fn cyrillic_names_and_escapes() {
        let bands = [0i8; 10];
        let text = to_eq("Мой пресет \"Кино\" \\ ночной", &bands);
        let f = parse_eq(&text).unwrap();
        assert_eq!(f.name, "Мой пресет \"Кино\" \\ ночной");
        assert_eq!(f.bands, bands);
        // A plain Cyrillic name without escapes.
        assert_eq!(parse_eq("{\"name\":\"Игровой\",\"value\":[0,0,0,0,0,0,0,0,0,0]}").unwrap().name, "Игровой");
    }

    #[test]
    fn atk_hub_shape_is_accepted() {
        // ATK HUB writes the same fields; extra whitespace / field order must not matter.
        let t = "{ \"eqId\":5, \"value\":[1,2,3,4,5,6,7,8,9,10], \"name\":\"ATK\", \"type\":\"default\" }";
        let f = parse_eq(t).unwrap();
        assert_eq!(f.name, "ATK");
        assert_eq!(f.bands, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    }

    #[test]
    fn damaged_files_are_refused_whole() {
        assert!(parse_eq("").is_err());
        assert!(parse_eq("not json").is_err());
        assert!(parse_eq("{\"value\":[0,0,0,0,0,0,0,0,0,0]}").is_err()); // no name
        assert!(parse_eq("{\"name\":\"\",\"value\":[0,0,0,0,0,0,0,0,0,0]}").is_err()); // empty name
        assert!(parse_eq("{\"name\":\"x\",\"value\":[0,0,0]}").is_err()); // wrong band count
        assert!(parse_eq("{\"name\":\"x\",\"value\":[0,0,0,0,0,0,0,0,0,13]}").is_err()); // out of range
        assert!(parse_eq("{\"name\":\"x\",\"value\":[0,0,0,0,0,0,0,0,0,-13]}").is_err());
        assert!(parse_eq("{\"name\":\"x\",\"value\":[0,0,0,0,0,0,0,0,0,\"a\"]}").is_err()); // not a number
        assert!(parse_eq("{\"name\":\"x\",\"value\":[0,0,0,0,0,0,0,0,0,0").is_err()); // unterminated
        assert!(parse_eq("{\"name\":\"x\",\"value\":[0,0,0,0,0,0,0,0,0,0],\"name\":\"y\"}").is_ok()); // first name wins
    }

    #[test]
    fn name_conflicts_get_a_suffix() {
        let existing = vec!["FPS Games".to_string(), "Main".to_string()];
        assert_eq!(unique_name("New", &existing), "New");
        assert_eq!(unique_name("FPS Games", &existing), "FPS Games (2)");
        assert_eq!(unique_name("fps games", &existing), "fps games (2)"); // case-insensitive
        let more = vec!["FPS Games".to_string(), "FPS Games (2)".to_string()];
        assert_eq!(unique_name("FPS Games", &more), "FPS Games (3)");
    }
}
