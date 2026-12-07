//! Live MIDI input for the GUI: lights keys and drives MIDI learn.
//! Mapped actions are never run here.

use std::sync::mpsc::{self, Receiver};

use eframe::egui;
use midir::{Ignore, MidiInput, MidiInputConnection};

use midimap::midi::{MidiEvent, port_names};

use crate::runner::EventSink;

const CLIENT_NAME: &str = "midimap-gui";

pub fn list_ports() -> Result<Vec<String>, String> {
    let midi_in = MidiInput::new(CLIENT_NAME).map_err(|e| format!("MIDI: {}", e))?;
    Ok(port_names(&midi_in))
}

/// The port `midimap run` would pick: first name containing `filter`,
/// or the first port when there is no filter.
pub fn pick_port<'a>(ports: &'a [String], filter: Option<&str>) -> Option<&'a String> {
    match filter {
        Some(f) => ports.iter().find(|p| p.contains(f)),
        None => ports.first(),
    }
}

pub struct MidiIn {
    // Dropping the connection closes the port.
    _conn: MidiInputConnection<()>,
    port_name: String,
    rx: Receiver<MidiEvent>,
}

impl MidiIn {
    /// Connect to the input port named exactly `name`.
    /// Each event wakes the UI through `ctx.request_repaint()` and is also
    /// passed to `run` (which ignores it unless Run mode is on).
    pub fn connect(name: &str, ctx: egui::Context, run: EventSink) -> Result<Self, String> {
        let mut midi_in = MidiInput::new(CLIENT_NAME).map_err(|e| format!("MIDI: {}", e))?;
        midi_in.ignore(Ignore::All);
        let port = midi_in
            .ports()
            .into_iter()
            .find(|p| midi_in.port_name(p).is_ok_and(|n| n == name))
            .ok_or_else(|| format!("MIDI port '{}' is gone", name))?;

        let (tx, rx) = mpsc::channel();
        let conn = midi_in
            .connect(
                &port,
                "midimap-gui-input",
                move |_, msg, _| {
                    if let Some(event) = MidiEvent::parse(msg) {
                        run.send(event);
                        if tx.send(event).is_ok() {
                            ctx.request_repaint();
                        }
                    }
                },
                (),
            )
            .map_err(|e| format!("Cannot connect to '{}': {}", name, e))?;

        Ok(Self {
            _conn: conn,
            port_name: name.to_string(),
            rx,
        })
    }

    pub fn port_name(&self) -> &str {
        &self.port_name
    }

    /// Events received since the last call.
    pub fn events(&self) -> impl Iterator<Item = MidiEvent> + '_ {
        self.rx.try_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::pick_port;

    #[test]
    fn picks_like_midimap_run() {
        let ports = vec!["IAC Bus 1".to_string(), "Arturia KeyStep".to_string()];
        assert_eq!(pick_port(&ports, None), Some(&ports[0]));
        assert_eq!(pick_port(&ports, Some("Arturia")), Some(&ports[1]));
        assert_eq!(pick_port(&ports, Some("Nope")), None);
        assert_eq!(pick_port(&[], None), None);
    }
}
