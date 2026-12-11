//! Console diagnostic: lists active Windows render outputs (read-only) and the saved future-EQ
//! choice. Changes no audio setting.
fn main() {
    let outs = batteryhub::audio_out::render_outputs();
    for o in &outs {
        println!("{}{}  {}", if o.default { "* " } else { "  " }, o.name, o.id);
    }
    println!("-- {} render outputs", outs.len());
    match (batteryhub::audio_out::chosen_id(), batteryhub::audio_out::chosen_name()) {
        (Some(id), Some(name)) => println!("saved future-EQ output: {name} ({id})"),
        _ => println!("saved future-EQ output: none"),
    }
}
