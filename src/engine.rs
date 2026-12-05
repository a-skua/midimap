//! Turning MIDI events into actions: shared by `midimap run` and the GUI's Run mode.

use enigo::{Enigo, Settings};

use crate::config::Mapping;
use crate::midi::MidiEvent;

/// The mappings that fire for `event`, in config order.
pub fn matching<'a>(
    mappings: &'a [Mapping],
    event: &'a MidiEvent,
) -> impl Iterator<Item = &'a Mapping> + 'a {
    mappings.iter().filter(move |m| {
        // channel in MIDI is 0-indexed; config uses 1-indexed
        let channel_ok = |channel: u8| m.channel.is_none_or(|ch| ch == channel + 1);
        match *event {
            MidiEvent::NoteOn { channel, note, .. } => m.note == Some(note) && channel_ok(channel),
            MidiEvent::ControlChange { channel, cc, value } => {
                m.cc == Some(cc)
                    && channel_ok(channel)
                    && m.min_value.is_none_or(|min| value >= min)
            }
            MidiEvent::NoteOff { .. } => false,
        }
    })
}

/// One line for `--debug` output: `note c4 (60) → Keys(cmd+c)`.
pub fn describe(m: &Mapping, event: &MidiEvent) -> String {
    match *event {
        MidiEvent::NoteOn { note, .. } | MidiEvent::NoteOff { note, .. } => {
            let label = m.note_name.as_deref().unwrap_or("");
            format!("note {} ({}) → {}", label, note, m.action.label())
        }
        MidiEvent::ControlChange { cc, value, .. } => {
            format!("cc {}={} → {}", cc, value, m.action.label())
        }
    }
}

/// Owns the keyboard emulator and runs the matching actions for each event.
pub struct Engine {
    mappings: Vec<Mapping>,
    enigo: Enigo,
}

impl Engine {
    pub fn new(mappings: Vec<Mapping>) -> Result<Self, String> {
        let enigo = Enigo::new(&Settings::default())
            .map_err(|e| format!("Cannot start keyboard emulation: {}", e))?;
        Ok(Self { mappings, enigo })
    }

    pub fn set_mappings(&mut self, mappings: Vec<Mapping>) {
        self.mappings = mappings;
    }

    /// Run every action mapped to `event`; `log` receives a `describe` line for each.
    pub fn handle(&mut self, event: &MidiEvent, mut log: impl FnMut(String)) {
        for m in matching(&self.mappings, event) {
            log(describe(m, event));
            m.action.run(&mut self.enigo);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn mappings(toml: &str) -> Vec<Mapping> {
        toml::from_str::<Config>(toml)
            .unwrap()
            .into_mappings()
            .unwrap()
    }

    fn fired(ms: &[Mapping], e: MidiEvent) -> Vec<String> {
        matching(ms, &e).map(|m| m.action.label()).collect()
    }

    const CFG: &str = r#"
[[map]]
note = "c4"
text = "any"

[[map]]
note = "c4"
channel = 2
text = "ch2"

[[map]]
cc = 64
min_value = 64
text = "pedal"
"#;

    #[test]
    fn notes_match_by_number_and_channel() {
        let ms = mappings(CFG);
        let on = |channel, note| MidiEvent::NoteOn {
            channel,
            note,
            velocity: 100,
        };
        assert_eq!(fired(&ms, on(0, 60)), vec!["Text(any)"]);
        assert_eq!(fired(&ms, on(1, 60)), vec!["Text(any)", "Text(ch2)"]);
        assert!(fired(&ms, on(0, 61)).is_empty());
        assert!(
            fired(
                &ms,
                MidiEvent::NoteOff {
                    channel: 0,
                    note: 60
                }
            )
            .is_empty()
        );
    }

    #[test]
    fn cc_respects_min_value() {
        let ms = mappings(CFG);
        let cc = |value| MidiEvent::ControlChange {
            channel: 0,
            cc: 64,
            value,
        };
        assert_eq!(fired(&ms, cc(64)), vec!["Text(pedal)"]);
        assert!(fired(&ms, cc(63)).is_empty());
    }
}
