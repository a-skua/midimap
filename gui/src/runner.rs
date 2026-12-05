//! Run mode: execute mapped actions for MIDI input, like `midimap run`.
//!
//! Actions run on a dedicated thread that owns the keyboard emulator.
//! MIDI events are forwarded straight from the MIDI callback, so Run mode
//! keeps working while the window is in the background.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use eframe::egui;
use midimap::config::Mapping;
use midimap::engine::Engine;
use midimap::midi::MidiEvent;

const LOG_LEN: usize = 8;

enum Cmd {
    Event(MidiEvent),
    SetMappings(Vec<Mapping>),
}

#[derive(Default)]
struct Shared {
    /// Most recent first.
    log: VecDeque<String>,
    error: Option<String>,
}

pub struct Runner {
    tx: Sender<Cmd>,
    enabled: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
}

/// Cheap handle for the MIDI callback.
#[derive(Clone)]
pub struct EventSink(Sender<Cmd>);

impl EventSink {
    pub fn send(&self, event: MidiEvent) {
        let _ = self.0.send(Cmd::Event(event));
    }
}

impl Runner {
    pub fn spawn(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let enabled = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));

        let thread_enabled = enabled.clone();
        let thread_shared = shared.clone();
        thread::Builder::new()
            .name("midimap-run".into())
            .spawn(move || {
                // Created on first use, so merely opening the GUI never
                // touches keyboard emulation.
                let mut engine: Option<Engine> = None;
                let mut pending: Vec<Mapping> = Vec::new();
                for cmd in rx {
                    match cmd {
                        Cmd::SetMappings(m) => match engine.as_mut() {
                            Some(e) => e.set_mappings(m),
                            None => pending = m,
                        },
                        Cmd::Event(event) => {
                            if !thread_enabled.load(Ordering::Relaxed) {
                                continue;
                            }
                            if engine.is_none() {
                                match Engine::new(std::mem::take(&mut pending)) {
                                    Ok(e) => engine = Some(e),
                                    Err(err) => {
                                        thread_shared.lock().unwrap().error = Some(err);
                                        thread_enabled.store(false, Ordering::Relaxed);
                                        ctx.request_repaint();
                                        continue;
                                    }
                                }
                            }
                            let mut fired = Vec::new();
                            engine
                                .as_mut()
                                .expect("engine created above")
                                .handle(&event, |line| fired.push(line));
                            if !fired.is_empty() {
                                let mut s = thread_shared.lock().unwrap();
                                for line in fired {
                                    s.log.push_front(line);
                                }
                                s.log.truncate(LOG_LEN);
                                ctx.request_repaint();
                            }
                        }
                    }
                }
            })
            .expect("spawn run thread");

        Self {
            tx,
            enabled,
            shared,
        }
    }

    pub fn sink(&self) -> EventSink {
        EventSink(self.tx.clone())
    }

    pub fn set_mappings(&self, mappings: Vec<Mapping>) {
        let _ = self.tx.send(Cmd::SetMappings(mappings));
    }

    /// Whether events are acted on. Cleared by the run thread if the
    /// keyboard emulator fails to start.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    /// Take the startup error, if the keyboard emulator failed to start.
    pub fn take_error(&self) -> Option<String> {
        self.shared.lock().unwrap().error.take()
    }

    pub fn last_actions(&self) -> Vec<String> {
        self.shared.lock().unwrap().log.iter().cloned().collect()
    }
}

/// Whether this process may send keystrokes. On macOS that needs the
/// Accessibility permission (for the terminal or app that launched us);
/// without it, keystrokes are dropped silently.
#[cfg(target_os = "macos")]
pub fn can_send_keys() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    // SAFETY: no arguments, no preconditions; only queries the TCC database.
    unsafe { AXIsProcessTrusted() }
}

#[cfg(not(target_os = "macos"))]
pub fn can_send_keys() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use midimap::config::Config;
    use std::time::{Duration, Instant};

    fn wait_for(mut cond: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Drives the run thread with `sh` actions only, so no keystrokes are sent.
    #[test]
    fn runs_actions_only_when_enabled() {
        let out = std::env::temp_dir().join(format!("midimap-runner-{}", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let cfg = format!(
            "[[map]]\nnote = \"c4\"\nsh = \"echo c4 >> '{}'\"\n",
            out.display()
        );
        let mappings = toml::from_str::<Config>(&cfg)
            .unwrap()
            .into_mappings()
            .unwrap();

        let runner = Runner::spawn(egui::Context::default());
        runner.set_mappings(mappings);
        let sink = runner.sink();
        let c4 = MidiEvent::NoteOn {
            channel: 0,
            note: 60,
            velocity: 100,
        };

        // Disabled: ignored.
        sink.send(c4);
        thread::sleep(Duration::from_millis(200));
        assert!(!out.exists());

        runner.set_enabled(true);
        sink.send(c4);
        sink.send(MidiEvent::NoteOn {
            channel: 0,
            note: 61,
            velocity: 100,
        });
        if !wait_for(|| runner.last_actions().len() == 1 || runner.take_error().is_some()) {
            panic!("run thread did not respond");
        }
        if runner.last_actions().is_empty() {
            eprintln!("keyboard emulation unavailable here; skipping");
            return;
        }
        assert!(runner.last_actions()[0].starts_with("note c4 (60) → Shell("));
        assert!(wait_for(|| std::fs::read_to_string(&out)
            .map(|s| s == "c4\n")
            .unwrap_or(false)));
        let _ = std::fs::remove_file(&out);
    }
}
