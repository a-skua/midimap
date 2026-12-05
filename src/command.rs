use midir::{Ignore, MidiInput};
use std::sync::mpsc;

use midimap::config::Config;
use midimap::engine::Engine;
use midimap::midi::{MidiEvent, find_port};

pub fn cmd_list() -> Result<(), Box<dyn std::error::Error>> {
    let mut midi_in = MidiInput::new("midimap")?;
    midi_in.ignore(Ignore::None);
    let ports = midi_in.ports();

    if ports.is_empty() {
        println!("No MIDI input ports found.");
    } else {
        println!("Available MIDI input ports:");
        for (i, port) in ports.iter().enumerate() {
            println!("  [{}] {}", i, midi_in.port_name(port)?);
        }
    }
    Ok(())
}

pub fn cmd_run(config_path: Option<&str>, debug: bool) -> Result<(), Box<dyn std::error::Error>> {
    let path = Config::resolve_path(config_path)?;
    println!("Using config: {}", path.display());
    let config = Config::load(&path)?;
    let port_filter = config.port.clone();
    let mappings = config.into_mappings()?;

    let mut midi_in = MidiInput::new("midimap")?;
    midi_in.ignore(Ignore::None);
    let port = find_port(&midi_in, port_filter.as_deref())?;
    let port_name = midi_in.port_name(&port)?;
    println!("Listening on: {}", port_name);
    println!("Press Ctrl+C to stop.\n");

    let (tx, rx) = mpsc::channel::<MidiEvent>();

    let _conn = midi_in.connect(
        &port,
        "midimap-input",
        move |_, msg, _| {
            if let Some(event) = MidiEvent::parse(msg) {
                let _ = tx.send(event);
            }
        },
        (),
    )?;

    let mut engine = Engine::new(mappings)?;

    for event in rx {
        engine.handle(&event, |line| {
            if debug {
                println!("{}", line);
            }
        });
    }

    Ok(())
}
