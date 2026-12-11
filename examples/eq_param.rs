//! Software EQ prototype demonstration (simulation only - no APO, no real audio change).
//! Run: cargo run --release --example eq_param [path\to\ParametricEQ.txt]
//! Without a path it uses a built-in AutoEq-style sample. It detects the real render outputs
//! (read-only), picks the explicitly chosen one (audio_out), and applies / disables / restores the
//! curve in an in-memory backend, printing each step.
use batteryhub::audio_out;
use batteryhub::eq_param::{self, EqBackend, SimBackend};

const SAMPLE: &str = "Preamp: -6.5 dB\nFilter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 1.41\nFilter 2: ON LSC Fc 105 Hz Gain 5.0 dB Q 0.71\nFilter 3: ON HSC Fc 8000 Hz Gain -2.0 dB Q 0.71\n";

fn main() {
    let text = std::env::args().nth(1).map(|p| std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"))).unwrap_or_else(|| SAMPLE.to_string());
    let curve = eq_param::parse_autoeq(&text).expect("valid AutoEq parametric file");
    println!("== Import preview ==\n{}", eq_param::preview(&curve));

    let outputs = audio_out::render_outputs();
    println!("== Active render outputs (read-only) ==");
    for o in &outputs {
        println!("  {}{}  {}", if o.default { "[default] " } else { "" }, o.name, o.id);
    }
    let chosen = audio_out::chosen_id();
    println!("Explicitly chosen output: {}", chosen.as_deref().unwrap_or("(none - choose one in the diagnostics window)"));

    let mut sim = SimBackend { present: outputs.clone(), ..Default::default() };
    match eq_param::apply_to_selected(&mut sim, chosen.as_deref(), &curve) {
        Ok(prev) => {
            println!("== Apply (simulation) ==\nApplied to the chosen output; previous curve: {}", prev.is_some());
            println!("Current: {:?}", sim.current(chosen.as_deref().unwrap_or_default()).map(|c| c.filters.len()));
            let _ = eq_param::disable_selected(&mut sim, chosen.as_deref());
            println!("== Disable (simulation) ==\nCurrent after disable: {:?}", sim.current(chosen.as_deref().unwrap_or_default()));
            let _ = eq_param::restore(&mut sim, chosen.as_deref().unwrap_or_default(), prev.as_ref());
            println!("== Restore (simulation) ==\nRestored previous state: {}", sim.current(chosen.as_deref().unwrap_or_default()).is_some() == prev.is_some());
        }
        Err(e) => println!("== Apply refused ==\n{e}"),
    }
    println!("\nNo APO was installed and no real audio setting was changed.");
}
