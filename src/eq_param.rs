//! Parametric software EQ prototype: import an AutoEq `ParametricEQ.txt`, keep it separately from
//! the hardware 10-band profile, and apply / disable / restore it on ONE explicitly chosen output
//! through a backend. The only backend here is a simulation - no APO is installed, no real audio
//! setting is changed; installing a real effect and listening are a separate owner session
//! (docs/EQ-EXPANSION.md). The output choice is the explicit one from audio_out.rs.
//!
//! Scenario reference: equinox (CC BY-NC 4.0) - used as a scenario reference only, no code copied
//! (its licence is not compatible with this project's distribution). Imported third-party preset
//! sets keep their own distribution terms; check each set before redistributing it.

use crate::audio_out::{self, Output};

/// The AutoEq parametric filter types this prototype handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    Peaking,
    LowShelf,
    HighShelf,
}

impl FilterKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Peaking => "PK",
            Self::LowShelf => "LSC",
            Self::HighShelf => "HSC",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "PK" => Some(Self::Peaking),
            "LSC" => Some(Self::LowShelf),
            "HSC" => Some(Self::HighShelf),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParametricFilter {
    pub kind: FilterKind,
    /// Centre / corner frequency, Hz.
    pub freq: f32,
    /// Gain, dB.
    pub gain: f32,
    pub q: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParametricCurve {
    /// Preamp, dB (AutoEq uses a negative preamp to avoid clipping).
    pub preamp: f32,
    pub filters: Vec<ParametricFilter>,
}

pub const MAX_FILTERS: usize = 32;

fn num(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// Parses AutoEq's ParametricEQ.txt:
///   Preamp: -6.5 dB
///   Filter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 1.41
/// Only ON filters are kept; OFF filters are skipped. Unknown types / out-of-range values refuse
/// the whole file (nothing is applied from a partial import).
pub fn parse_autoeq(text: &str) -> Result<ParametricCurve, String> {
    let mut curve = ParametricCurve::default();
    let mut seen_preamp = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("Preamp:") {
            let v = rest.trim().trim_end_matches("dB").trim();
            let p = num(v).ok_or("bad preamp value")?;
            if !(-30.0..=30.0).contains(&p) {
                return Err("preamp out of range (-30..30 dB)".into());
            }
            curve.preamp = p;
            seen_preamp = true;
        } else if line.starts_with("Filter") {
            let rest = line.split_once(':').map(|(_, r)| r.trim()).ok_or("bad filter line")?;
            let mut it = rest.split_whitespace();
            let on = it.next().ok_or("bad filter line")?;
            if on.eq_ignore_ascii_case("OFF") {
                continue;
            }
            if !on.eq_ignore_ascii_case("ON") {
                return Err("filter state must be ON or OFF".into());
            }
            let kind = FilterKind::parse(it.next().ok_or("missing filter type")?).ok_or("unsupported filter type (PK/LSC/HSC)")?;
            let field = |name: &str, it: &mut dyn Iterator<Item = &str>| -> Option<f32> {
                while let Some(tok) = it.next() {
                    if tok.eq_ignore_ascii_case(name) {
                        return it.next().and_then(num);
                    }
                }
                None
            };
            let freq = field("Fc", &mut it).ok_or("missing Fc")?;
            let gain = field("Gain", &mut it).ok_or("missing Gain")?;
            let q = field("Q", &mut it).ok_or("missing Q")?;
            if !(10.0..=24000.0).contains(&freq) || !(-30.0..=30.0).contains(&gain) || !(0.1..=20.0).contains(&q) {
                return Err("filter value out of range".into());
            }
            curve.filters.push(ParametricFilter { kind, freq, gain, q });
            if curve.filters.len() > MAX_FILTERS {
                return Err("too many filters".into());
            }
        } else {
            return Err(format!("unknown line: {line}"));
        }
    }
    if !seen_preamp {
        return Err("missing Preamp line".into());
    }
    Ok(curve)
}

/// Canonical text form (round-trips with parse_autoeq), for storing separately from the hardware
/// profile (registry value EqParametricV1, not N9EqualizerV2).
pub fn to_text(curve: &ParametricCurve) -> String {
    let mut out = format!("Preamp: {:.2} dB\n", curve.preamp);
    for (i, f) in curve.filters.iter().enumerate() {
        out.push_str(&format!("Filter {}: ON {} Fc {:.0} Hz Gain {:.2} dB Q {:.2}\n", i + 1, f.kind.label(), f.freq, f.gain, f.q));
    }
    out
}

/// A human-readable preview: preamp and every filter's frequency / gain / type / Q.
pub fn preview(curve: &ParametricCurve) -> String {
    let mut out = format!("Preamp {:.2} dB, {} filter(s):\n", curve.preamp, curve.filters.len());
    for (i, f) in curve.filters.iter().enumerate() {
        out.push_str(&format!("  {}. {}  {:.0} Hz  {:+.2} dB  Q {:.2}\n", i + 1, f.kind.label(), f.freq, f.gain, f.q));
    }
    out
}

// ---- isolated application prototype (simulation) -------------------------------------------------

/// What applying EQ to one output does. The real implementation would install/configure an APO on
/// that endpoint; here it only exists as a simulation so the flow can be tested without touching
/// the system's sound.
pub trait EqBackend {
    /// The outputs present right now.
    fn outputs(&self) -> Vec<Output>;
    /// The curve currently applied to an output (None = no EQ).
    fn current(&self, output_id: &str) -> Option<ParametricCurve>;
    fn apply(&mut self, output_id: &str, curve: &ParametricCurve) -> Result<(), String>;
    fn disable(&mut self, output_id: &str) -> Result<(), String>;
}

/// In-memory backend: remembers one curve per output, can be told an output disappeared, and can
/// fail the next write (to test recovery).
#[derive(Default)]
pub struct SimBackend {
    pub present: Vec<Output>,
    pub curves: std::collections::HashMap<String, ParametricCurve>,
    pub fail_next: bool,
}

impl EqBackend for SimBackend {
    fn outputs(&self) -> Vec<Output> {
        self.present.clone()
    }
    fn current(&self, output_id: &str) -> Option<ParametricCurve> {
        self.curves.get(output_id).cloned()
    }
    fn apply(&mut self, output_id: &str, curve: &ParametricCurve) -> Result<(), String> {
        if self.fail_next {
            self.fail_next = false;
            return Err("simulated write failure".into());
        }
        if !self.present.iter().any(|o| o.id == output_id) {
            return Err("the output is not present".into());
        }
        self.curves.insert(output_id.into(), curve.clone());
        Ok(())
    }
    fn disable(&mut self, output_id: &str) -> Result<(), String> {
        if self.fail_next {
            self.fail_next = false;
            return Err("simulated write failure".into());
        }
        self.curves.remove(output_id);
        Ok(())
    }
}

/// Applies a curve to the explicitly chosen output, but only while that output is still present
/// (audio_out::selected). Returns the previous curve so the caller can restore it.
pub fn apply_to_selected(backend: &mut dyn EqBackend, chosen_id: Option<&str>, curve: &ParametricCurve) -> Result<Option<ParametricCurve>, String> {
    let outputs = backend.outputs();
    let Some(out) = audio_out::selected(&outputs, chosen_id) else {
        return Err("the chosen output is not present - nothing was applied".into());
    };
    let previous = backend.current(&out.id);
    backend.apply(&out.id, curve)?;
    Ok(previous)
}

/// Disables EQ on the chosen output (only if present).
pub fn disable_selected(backend: &mut dyn EqBackend, chosen_id: Option<&str>) -> Result<(), String> {
    let outputs = backend.outputs();
    let Some(out) = audio_out::selected(&outputs, chosen_id) else {
        return Err("the chosen output is not present".into());
    };
    backend.disable(&out.id)
}

/// Restores a previous curve after a failed apply (or on demand). If the previous state was "no
/// EQ", disables instead. A restore that itself fails leaves the backend's state untouched.
pub fn restore(backend: &mut dyn EqBackend, output_id: &str, previous: Option<&ParametricCurve>) -> Result<(), String> {
    match previous {
        Some(c) => backend.apply(output_id, c),
        None => backend.disable(output_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Preamp: -6.5 dB\nFilter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 1.41\nFilter 2: ON LSC Fc 105 Hz Gain 5.0 dB Q 0.71\nFilter 3: ON HSC Fc 8000 Hz Gain -2.0 dB Q 0.71\n";

    fn outs() -> Vec<Output> {
        vec![Output { id: "{0}.a".into(), name: "Speakers".into(), default: true }, Output { id: "{0}.b".into(), name: "N9 Ultra".into(), default: false }]
    }

    #[test]
    fn parses_autoeq_and_round_trips() {
        let c = parse_autoeq(SAMPLE).unwrap();
        assert_eq!(c.preamp, -6.5);
        assert_eq!(c.filters.len(), 3);
        assert_eq!(c.filters[0], ParametricFilter { kind: FilterKind::Peaking, freq: 105.0, gain: -3.2, q: 1.41 });
        assert_eq!(c.filters[1].kind, FilterKind::LowShelf);
        assert_eq!(c.filters[2].kind, FilterKind::HighShelf);
        assert_eq!(parse_autoeq(&to_text(&c)).unwrap(), c);
        let p = preview(&c);
        assert!(p.contains("Preamp -6.50 dB") && p.contains("105 Hz") && p.contains("Q 1.41"));
    }

    #[test]
    fn off_filters_skip_and_bad_files_refuse() {
        let c = parse_autoeq("Preamp: 0 dB\nFilter 1: OFF PK Fc 100 Hz Gain 1 dB Q 1\nFilter 2: ON PK Fc 200 Hz Gain 2 dB Q 1\n").unwrap();
        assert_eq!(c.filters.len(), 1);
        assert!(parse_autoeq("Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 1\n").is_err()); // no preamp
        assert!(parse_autoeq("Preamp: 0 dB\nFilter 1: ON XX Fc 100 Hz Gain 1 dB Q 1\n").is_err()); // unknown type
        assert!(parse_autoeq("Preamp: 0 dB\nFilter 1: ON PK Fc 5 Hz Gain 1 dB Q 1\n").is_err()); // freq range
        assert!(parse_autoeq("Preamp: 0 dB\nFilter 1: ON PK Fc 100 Hz Gain 99 dB Q 1\n").is_err()); // gain range
        assert!(parse_autoeq("Preamp: 0 dB\nFilter 1: ON PK Fc 100 Hz Gain 1 dB Q 0\n").is_err()); // q range
        assert!(parse_autoeq("Preamp: 0 dB\ngarbage\n").is_err());
        assert!(parse_autoeq("Preamp: 99 dB\n").is_err());
    }

    #[test]
    fn apply_only_to_a_present_chosen_output() {
        let mut b = SimBackend { present: outs(), ..Default::default() };
        let c = parse_autoeq(SAMPLE).unwrap();
        // No choice: nothing applied.
        assert!(apply_to_selected(&mut b, None, &c).is_err());
        assert!(b.curves.is_empty());
        // A choice that is not present: nothing applied.
        assert!(apply_to_selected(&mut b, Some("{0}.gone"), &c).is_err());
        // The chosen, present output gets the curve; previous was none.
        assert_eq!(apply_to_selected(&mut b, Some("{0}.b"), &c).unwrap(), None);
        assert_eq!(b.current("{0}.b"), Some(c.clone()));
        assert!(b.current("{0}.a").is_none(), "other outputs are never touched");
    }

    #[test]
    fn output_disappearance_blocks_apply_and_reapply_works() {
        let mut b = SimBackend { present: outs(), ..Default::default() };
        let c = parse_autoeq(SAMPLE).unwrap();
        apply_to_selected(&mut b, Some("{0}.b"), &c).unwrap();
        // The output disappears: a re-apply refuses, the old curve is not silently moved.
        b.present = vec![outs()[0].clone()];
        assert!(apply_to_selected(&mut b, Some("{0}.b"), &c).is_err());
        assert!(disable_selected(&mut b, Some("{0}.b")).is_err());
        // It comes back: re-apply works.
        b.present = outs();
        assert!(apply_to_selected(&mut b, Some("{0}.b"), &c).is_ok());
        assert_eq!(b.current("{0}.b"), Some(c));
    }

    #[test]
    fn recovery_after_a_failed_apply_restores_the_previous_curve() {
        let mut b = SimBackend { present: outs(), ..Default::default() };
        let old = parse_autoeq("Preamp: -1 dB\nFilter 1: ON PK Fc 500 Hz Gain 1 dB Q 1\n").unwrap();
        let new = parse_autoeq(SAMPLE).unwrap();
        b.curves.insert("{0}.b".into(), old.clone());
        // The write fails: the caller restores the previous curve.
        b.fail_next = true;
        let previous = b.current("{0}.b");
        let r = apply_to_selected(&mut b, Some("{0}.b"), &new);
        assert!(r.is_err());
        restore(&mut b, "{0}.b", previous.as_ref()).unwrap();
        assert_eq!(b.current("{0}.b"), Some(old));
        // A failed apply over "no EQ" restores to no EQ.
        b.curves.clear();
        b.fail_next = true;
        let previous = b.current("{0}.b");
        assert!(apply_to_selected(&mut b, Some("{0}.b"), &new).is_err());
        restore(&mut b, "{0}.b", previous.as_ref()).unwrap();
        assert!(b.current("{0}.b").is_none());
    }

    #[test]
    fn disable_and_restore_are_separate_from_the_hardware_profile() {
        let mut b = SimBackend { present: outs(), ..Default::default() };
        let c = parse_autoeq(SAMPLE).unwrap();
        apply_to_selected(&mut b, Some("{0}.b"), &c).unwrap();
        disable_selected(&mut b, Some("{0}.b")).unwrap();
        assert!(b.current("{0}.b").is_none());
        restore(&mut b, "{0}.b", Some(&c)).unwrap();
        assert_eq!(b.current("{0}.b"), Some(c));
    }
}
