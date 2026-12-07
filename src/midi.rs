//! MIDI input helpers shared by the CLI and the GUI.

use midir::{MidiInput, MidiInputPort};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiEvent {
    /// Note On with non-zero velocity. `channel` is 0-indexed.
    NoteOn {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    /// Note Off, or Note On with velocity 0.
    NoteOff {
        channel: u8,
        note: u8,
    },
    ControlChange {
        channel: u8,
        cc: u8,
        value: u8,
    },
}

impl MidiEvent {
    /// Decode a raw MIDI message. Messages other than notes and CC yield `None`.
    pub fn parse(msg: &[u8]) -> Option<Self> {
        let [status, d1, d2, ..] = *msg else {
            return None;
        };
        let channel = status & 0x0F;
        match status & 0xF0 {
            0x90 if d2 > 0 => Some(MidiEvent::NoteOn {
                channel,
                note: d1,
                velocity: d2,
            }),
            0x90 | 0x80 => Some(MidiEvent::NoteOff { channel, note: d1 }),
            0xB0 => Some(MidiEvent::ControlChange {
                channel,
                cc: d1,
                value: d2,
            }),
            _ => None,
        }
    }
}

/// Names of the available input ports, in the order `midi_in.ports()` returns them.
pub fn port_names(midi_in: &MidiInput) -> Vec<String> {
    midi_in
        .ports()
        .iter()
        .map(|p| midi_in.port_name(p).unwrap_or_else(|_| "(unknown)".into()))
        .collect()
}

/// Pick an input port: the first whose name contains `filter`,
/// or the first port when no filter is given.
pub fn find_port(midi_in: &MidiInput, filter: Option<&str>) -> Result<MidiInputPort, String> {
    let ports = midi_in.ports();
    if ports.is_empty() {
        return Err("No MIDI input ports found.".into());
    }
    let idx = match filter {
        Some(f) => ports
            .iter()
            .position(|p| midi_in.port_name(p).map(|n| n.contains(f)).unwrap_or(false))
            .ok_or_else(|| format!("No port matching '{}'", f))?,
        None => 0,
    };
    Ok(ports[idx].clone())
}

#[cfg(test)]
mod tests {
    use super::MidiEvent;

    #[test]
    fn parses_notes_and_cc() {
        assert_eq!(
            MidiEvent::parse(&[0x91, 60, 100]),
            Some(MidiEvent::NoteOn {
                channel: 1,
                note: 60,
                velocity: 100
            })
        );
        assert_eq!(
            MidiEvent::parse(&[0x90, 60, 0]),
            Some(MidiEvent::NoteOff {
                channel: 0,
                note: 60
            })
        );
        assert_eq!(
            MidiEvent::parse(&[0x80, 61, 64]),
            Some(MidiEvent::NoteOff {
                channel: 0,
                note: 61
            })
        );
        assert_eq!(
            MidiEvent::parse(&[0xBF, 64, 127]),
            Some(MidiEvent::ControlChange {
                channel: 15,
                cc: 64,
                value: 127
            })
        );
    }

    #[test]
    fn ignores_other_messages() {
        assert_eq!(MidiEvent::parse(&[0xE0, 0, 64]), None); // pitch bend
        assert_eq!(MidiEvent::parse(&[0xF8]), None); // clock
        assert_eq!(MidiEvent::parse(&[0x90, 60]), None); // truncated
    }
}
