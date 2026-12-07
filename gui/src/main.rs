mod doc;
mod fonts;
mod keyboard;
mod midi_input;
mod runner;
mod synth;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use clap::Parser;
use eframe::egui::{self, Color32, RichText};

use doc::{ActionKind, ConfigDoc, NoteMapping};
use midi_input::MidiIn;
use midimap::config::{Config, note_name};
use midimap::midi::MidiEvent;
use runner::{EventSink, Runner};
use synth::Synth;

#[derive(Parser)]
#[command(version, about = "Edit midimap mappings on a piano keyboard")]
struct Cli {
    /// Config file to edit. Defaults to ~/.config/midimap/config.toml
    /// (created on first save).
    config: Option<PathBuf>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let path = match cli.config {
        Some(p) => p,
        None => Config::default_path().ok_or("HOME is not set")?,
    };
    let doc = ConfigDoc::open(&path)?;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1290.0, 480.0])
            .with_min_inner_size([480.0, 260.0]),
        ..Default::default()
    };
    eframe::run_native(
        "midimap",
        options,
        Box::new(|cc| Ok(Box::new(App::new(doc, cc.egui_ctx.clone())))),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

struct App {
    doc: ConfigDoc,
    mappings: BTreeMap<u8, Vec<NoteMapping>>,
    synth: Option<Synth>,
    selected: Option<u8>,
    editor: Option<Editor>,
    status: Status,
    /// Set when `midimap run` would read a different file than the one edited.
    shadow_warning: Option<String>,
    midi: MidiState,
    run: RunState,
}

struct RunState {
    runner: Runner,
    /// The user's Run toggle. Actions only fire while no editor is open.
    on: bool,
    /// Why Run cannot be used (invalid config, keyboard emulation failed).
    error: Option<String>,
    /// Result of the macOS Accessibility check when Run was turned on.
    can_send_keys: bool,
}

struct MidiState {
    ctx: egui::Context,
    run_sink: EventSink,
    ports: Vec<String>,
    conn: Option<MidiIn>,
    /// Problem with listing or connecting, shown next to the port selector.
    error: Option<String>,
    /// Notes currently held down on the device.
    held: BTreeSet<u8>,
    /// Play the synth for incoming notes.
    sound: bool,
    /// Open the editor for incoming notes.
    learn: bool,
    last_event: Option<String>,
}

impl MidiState {
    /// List ports and connect to the one `midimap run` would use.
    fn new(ctx: egui::Context, run_sink: EventSink, filter: Option<&str>) -> Self {
        let mut state = Self {
            ctx,
            run_sink,
            ports: Vec::new(),
            conn: None,
            error: None,
            held: BTreeSet::new(),
            sound: true,
            learn: false,
            last_event: None,
        };
        state.rescan();
        if let Some(name) = midi_input::pick_port(&state.ports, filter).cloned() {
            state.connect(Some(name));
        } else if let (Some(f), false) = (filter, state.ports.is_empty()) {
            state.error = Some(format!("No port matching '{}' (from config)", f));
        }
        state
    }

    fn rescan(&mut self) {
        match midi_input::list_ports() {
            Ok(ports) => {
                self.ports = ports;
                self.error = None;
            }
            Err(e) => {
                self.ports.clear();
                self.error = Some(e);
            }
        }
        if let Some(c) = &self.conn
            && !self.ports.iter().any(|p| p == c.port_name())
        {
            self.connect(None);
        }
    }

    fn connect(&mut self, name: Option<String>) {
        // Close the old port before opening the new one.
        self.conn = None;
        self.held.clear();
        self.error = None;
        if let Some(name) = name {
            match MidiIn::connect(&name, self.ctx.clone(), self.run_sink.clone()) {
                Ok(c) => self.conn = Some(c),
                Err(e) => self.error = Some(e),
            }
        }
    }

    fn port_name(&self) -> Option<&str> {
        self.conn.as_ref().map(MidiIn::port_name)
    }
}

enum Status {
    Info(String),
    Error(String),
}

struct Editor {
    note: u8,
    rows: Vec<Row>,
    /// The note's mappings as shown when the editor opened. Saving checks the
    /// file still has these, so changes made elsewhere are not overwritten.
    original: Vec<NoteMapping>,
    /// The file changed under the editor; Save is replaced by an explicit choice.
    conflict: bool,
    error: Option<String>,
}

enum SaveError {
    Invalid(String),
    /// The note's mappings in the file differ from `Editor::original`.
    Conflict,
}

impl From<String> for SaveError {
    fn from(e: String) -> Self {
        SaveError::Invalid(e)
    }
}

struct Row {
    kind: ActionKind,
    value: String,
    /// Empty for "any channel".
    channel: String,
}

impl App {
    fn new(doc: ConfigDoc, ctx: egui::Context) -> Self {
        let (synth, status) = match Synth::new() {
            Ok(s) => (
                Some(s),
                Status::Info(
                    "Click a key to play it, double-click to edit its mappings \
                     (or Tab to the keyboard: arrows select, Space plays, Enter edits)."
                        .into(),
                ),
            ),
            Err(e) => (None, Status::Error(format!("Sound disabled: {}", e))),
        };
        let status = match (fonts::install_cjk_fallback(&ctx), status) {
            (None, Status::Info(_)) => Status::Error(
                "No Japanese font found: non-Latin text shows as boxes. \
                 Set MIDIMAP_GUI_FONT to a .ttf/.otf/.ttc file."
                    .into(),
            ),
            (_, status) => status,
        };
        let runner = Runner::spawn(ctx.clone());
        let midi = MidiState::new(ctx, runner.sink(), doc.port().as_deref());
        let mut app = Self {
            midi,
            run: RunState {
                runner,
                on: false,
                error: None,
                can_send_keys: true,
            },
            mappings: BTreeMap::new(),
            doc,
            synth,
            selected: None,
            editor: None,
            status,
            shadow_warning: None,
        };
        app.check_shadowing();
        app.doc_changed();
        app
    }

    /// Refresh everything derived from the document after loading or saving.
    fn doc_changed(&mut self) {
        self.mappings = self.doc.note_mappings();
        match self.doc.runnable_mappings() {
            Ok(m) => {
                self.run.runner.set_mappings(m);
                self.run.error = None;
            }
            Err(e) => {
                self.run.on = false;
                self.run.error = Some(e);
            }
        }
    }

    fn run_bar(&mut self, ui: &mut egui::Ui) {
        if let Some(e) = self.run.runner.take_error() {
            self.run.on = false;
            self.run.error = Some(e);
        }
        ui.horizontal(|ui| {
            let resp = ui
                .add_enabled_ui(self.run.error.is_none(), |ui| {
                    ui.toggle_value(&mut self.run.on, "▶ Run")
                })
                .inner
                .on_hover_text(
                    "Run mapped actions for notes/CC from the MIDI device, like `midimap run`. \
                     Don't run both at once, or each action fires twice.",
                );
            if resp.changed() && self.run.on {
                self.run.can_send_keys = runner::can_send_keys();
            }

            let orange = Color32::from_rgb(0xd0, 0x90, 0x20);
            if let Some(e) = &self.run.error {
                ui.colored_label(Color32::from_rgb(0xd0, 0x40, 0x40), e);
            } else if !self.run.on {
                ui.label("Stopped: notes only light up keys.");
            } else if self.midi.conn.is_none() {
                ui.colored_label(orange, "Running, but no MIDI port is connected.");
            } else if self.editor.is_some() {
                ui.colored_label(orange, "Paused while the editor is open.");
            } else if self.midi.learn {
                ui.colored_label(orange, "Paused while MIDI learn is on.");
            } else {
                ui.colored_label(
                    Color32::from_rgb(0x2e, 0x8b, 0x45),
                    "Running: mapped actions fire for MIDI input.",
                );
            }
            if self.run.on && !self.run.can_send_keys {
                ui.colored_label(
                    orange,
                    "⚠ No Accessibility permission: keys/text are dropped. \
                     Allow the app or terminal running midimap-gui in System Settings → \
                     Privacy & Security → Accessibility, then toggle Run again.",
                );
            }
        });
    }

    /// Fire actions only when Run is on and nothing is being edited:
    /// keystrokes would otherwise land in the editor, and a key pressed for
    /// MIDI learn would also trigger its action.
    fn update_run_enabled(&self) {
        let active = self.run.on && self.editor.is_none() && !self.midi.learn;
        self.run.runner.set_enabled(active);
    }

    fn handle_midi(&mut self) {
        let events: Vec<MidiEvent> = match &self.midi.conn {
            Some(c) => c.events().collect(),
            None => return,
        };
        for event in events {
            match event {
                MidiEvent::NoteOn {
                    channel,
                    note,
                    velocity,
                } => {
                    self.midi.held.insert(note);
                    self.selected = Some(note);
                    if self.midi.sound
                        && let Some(s) = &self.synth
                    {
                        s.play(note);
                    }
                    if self.midi.learn && self.editor.is_none() {
                        self.open_editor(note);
                    }
                    self.midi.last_event = Some(format!(
                        "ch{} {} (MIDI {}) vel {}",
                        channel + 1,
                        note_name(note),
                        note,
                        velocity
                    ));
                }
                MidiEvent::NoteOff { note, .. } => {
                    self.midi.held.remove(&note);
                }
                MidiEvent::ControlChange { channel, cc, value } => {
                    self.midi.last_event = Some(format!("ch{} CC {} = {}", channel + 1, cc, value));
                }
            }
        }
    }

    fn midi_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("MIDI in:");
            let current = self.midi.port_name().map(String::from);
            let mut choice = current.clone();
            egui::ComboBox::from_id_salt("midi-port")
                .width(220.0)
                .selected_text(current.as_deref().unwrap_or("(none)"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut choice, None, "(none)");
                    for p in &self.midi.ports {
                        ui.selectable_value(&mut choice, Some(p.clone()), p);
                    }
                });
            if choice != current {
                self.midi.connect(choice);
            }
            if ui
                .button("Rescan")
                .on_hover_text("Look for MIDI devices again")
                .clicked()
            {
                self.midi.rescan();
            }
            ui.checkbox(&mut self.midi.sound, "Sound")
                .on_hover_text("Play a tone for notes from the device");
            ui.checkbox(&mut self.midi.learn, "MIDI learn")
                .on_hover_text("Open the editor for the key pressed on the device");
            if let Some(e) = &self.midi.error {
                ui.colored_label(Color32::from_rgb(0xd0, 0x40, 0x40), e);
            } else if self.midi.ports.is_empty() {
                ui.label("No MIDI input ports found.");
            }
        });
    }

    fn check_shadowing(&mut self) {
        self.shadow_warning = match Config::resolve_path(None) {
            Ok(used) if !same_file(&used, self.doc.path()) => Some(format!(
                "`midimap run` without arguments reads {} instead of this file",
                used.display()
            )),
            _ => None,
        };
    }

    fn reload(&mut self) {
        match ConfigDoc::open(self.doc.path()) {
            Ok(doc) => {
                self.doc = doc;
                self.doc_changed();
                self.status = Status::Info("Reloaded.".into());
            }
            Err(e) => self.status = Status::Error(e),
        }
        self.check_shadowing();
    }

    fn open_editor(&mut self, note: u8) {
        let original = self.mappings.get(&note).cloned().unwrap_or_default();
        self.editor = Some(Editor {
            note,
            rows: original.iter().map(Row::from).collect(),
            original,
            conflict: false,
            error: None,
        });
    }

    /// Apply the editor's rows and write the file. On error nothing changes on disk.
    ///
    /// The file is read again first so edits to other keys made elsewhere are
    /// kept. With `expected`, the save is refused if this key's mappings in
    /// the file are no longer `expected`.
    fn save(
        &mut self,
        note: u8,
        rows: &[Row],
        expected: Option<&[NoteMapping]>,
    ) -> Result<(), SaveError> {
        let mappings = rows
            .iter()
            .map(|r| {
                let ch = r.channel.trim();
                let channel = if ch.is_empty() {
                    None
                } else {
                    Some(
                        ch.parse::<u8>()
                            .map_err(|_| format!("channel must be 1–16, got '{}'", ch))?,
                    )
                };
                Ok(NoteMapping {
                    channel,
                    kind: r.kind,
                    value: r.value.clone(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;

        let mut doc = ConfigDoc::open(self.doc.path())?;
        if let Some(expected) = expected {
            let on_disk = doc.note_mappings().remove(&note).unwrap_or_default();
            if on_disk != expected {
                return Err(SaveError::Conflict);
            }
        }
        doc.set_note_mappings(note, &mappings)?;
        doc.save()?;
        self.doc = doc;
        self.doc_changed();
        self.status = Status::Info(format!(
            "Saved {} to {}",
            note_name(note),
            self.doc.path().display()
        ));
        Ok(())
    }

    fn editor_window(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.editor.take() else {
            return;
        };
        let mut open = true;
        let mut action = None;
        egui::Window::new(format!("{} (MIDI {})", note_name(editor.note), editor.note))
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .min_width(380.0)
            .open(&mut open)
            .show(ctx, |ui| {
                editor_ui(ui, &mut editor, &mut action);
            });

        match action {
            Some(a @ (EditorAction::Save | EditorAction::Overwrite)) => {
                let rows = std::mem::take(&mut editor.rows);
                let expected = matches!(a, EditorAction::Save).then_some(&editor.original[..]);
                let result = self.save(editor.note, &rows, expected);
                editor.rows = rows;
                match result {
                    Ok(()) => return,
                    Err(SaveError::Invalid(e)) => editor.error = Some(e),
                    Err(SaveError::Conflict) => {
                        editor.conflict = true;
                        editor.error = Some(format!(
                            "{}'s mappings were changed in the file since this editor opened. \
                             Overwrite them with yours, or load the file's version \
                             (your edits here are discarded).",
                            note_name(editor.note)
                        ));
                    }
                }
            }
            Some(EditorAction::LoadFromFile) => {
                self.reload();
                let original = self.mappings.get(&editor.note).cloned().unwrap_or_default();
                editor.rows = original.iter().map(Row::from).collect();
                editor.original = original;
                editor.conflict = false;
                editor.error = None;
            }
            Some(EditorAction::Cancel) => return,
            None => {}
        }
        if open {
            self.editor = Some(editor);
        }
    }
}

enum EditorAction {
    /// Save unless the file changed under the editor.
    Save,
    /// Save even though the file changed (after a conflict).
    Overwrite,
    /// Discard the edits and show the file's current mappings.
    LoadFromFile,
    Cancel,
}

impl From<&NoteMapping> for Row {
    fn from(m: &NoteMapping) -> Self {
        Row {
            kind: m.kind,
            value: m.value.clone(),
            channel: m.channel.map(|c| c.to_string()).unwrap_or_default(),
        }
    }
}

/// One mapping: action kind, channel and a remove button on top,
/// the value in a full-width field below. Returns true if removal was requested.
fn mapping_row(ui: &mut egui::Ui, i: usize, row: &mut Row) -> bool {
    let mut remove = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("kind", i))
                .width(64.0)
                .selected_text(row.kind.as_str())
                .show_ui(ui, |ui| {
                    for k in ActionKind::ALL {
                        ui.selectable_value(&mut row.kind, k, k.as_str());
                    }
                });
            ui.label("channel");
            ui.add(
                egui::TextEdit::singleline(&mut row.channel)
                    .hint_text("any")
                    .desired_width(40.0),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✕").on_hover_text("Remove").clicked() {
                    remove = true;
                }
            });
        });
        let width = ui.available_width();
        let field = match row.kind {
            ActionKind::Keys => egui::TextEdit::singleline(&mut row.value)
                .hint_text("cmd+shift+z")
                .font(egui::TextStyle::Monospace),
            ActionKind::Text => egui::TextEdit::singleline(&mut row.value).hint_text("こんにちは"),
            ActionKind::Sh => egui::TextEdit::multiline(&mut row.value)
                .hint_text("say hello")
                .font(egui::TextStyle::Monospace)
                .desired_rows(2),
        };
        ui.add(field.desired_width(width));
    });
    remove
}

fn editor_ui(ui: &mut egui::Ui, editor: &mut Editor, action: &mut Option<EditorAction>) {
    if editor.rows.is_empty() {
        ui.label("No mappings for this key yet.");
    } else {
        let mut remove = None;
        egui::ScrollArea::vertical()
            .max_height(420.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (i, row) in editor.rows.iter_mut().enumerate() {
                    if mapping_row(ui, i, row) {
                        remove = Some(i);
                    }
                    ui.add_space(4.0);
                }
            });
        if let Some(i) = remove {
            editor.rows.remove(i);
        }
    }

    if ui.button("+ Add mapping").clicked() {
        editor.rows.push(Row {
            kind: ActionKind::Keys,
            value: String::new(),
            channel: String::new(),
        });
    }

    if let Some(e) = &editor.error {
        ui.colored_label(Color32::from_rgb(0xd0, 0x40, 0x40), e);
    }

    ui.separator();
    ui.horizontal(|ui| {
        if editor.conflict {
            if ui.button("Overwrite").clicked() {
                *action = Some(EditorAction::Overwrite);
            }
            if ui.button("Load file's version").clicked() {
                *action = Some(EditorAction::LoadFromFile);
            }
        } else if ui.button("Save").clicked() {
            *action = Some(EditorAction::Save);
        }
        if ui.button("Cancel").clicked() {
            *action = Some(EditorAction::Cancel);
        }
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_midi();

        egui::Panel::top("header").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.doc.path().display().to_string()).monospace());
                if ui.button("Reload").clicked() {
                    self.reload();
                }
            });
            if let Some(w) = &self.shadow_warning {
                ui.colored_label(Color32::from_rgb(0xd0, 0x90, 0x20), format!("⚠ {}", w));
            }
            self.midi_bar(ui);
            self.run_bar(ui);
        });

        let mut hovered = None;
        egui::Panel::bottom("status").show(ui, |ui| {
            match &self.status {
                Status::Info(s) => ui.label(s),
                Status::Error(s) => ui.colored_label(Color32::from_rgb(0xd0, 0x40, 0x40), s),
            };
        });

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::horizontal().show(ui, |ui| {
                let resp = keyboard::keyboard(ui, &self.mappings, &self.midi.held, self.selected);
                if let Some(n) = resp.pressed {
                    self.selected = Some(n);
                    if let Some(s) = &self.synth {
                        s.play(n);
                    }
                }
                if let Some(n) = resp.edit {
                    self.open_editor(n);
                }
                hovered = resp.hovered;
            });
            ui.add_space(6.0);
            if let Some(n) = hovered.or(self.selected) {
                let summary = match self.mappings.get(&n) {
                    Some(ms) => ms
                        .iter()
                        .map(NoteMapping::summary)
                        .collect::<Vec<_>>()
                        .join(" / "),
                    None => "(no mapping)".into(),
                };
                ui.horizontal(|ui| {
                    ui.label(format!("{} (MIDI {}) → {}", note_name(n), n, summary));
                    if Some(n) == self.selected
                        && self.editor.is_none()
                        && ui.button("Edit…").clicked()
                    {
                        self.open_editor(n);
                    }
                });
            }
            if let Some(e) = &self.midi.last_event {
                ui.label(RichText::new(format!("Last MIDI in: {}", e)).weak());
            }
            if let Some(a) = self.run.runner.last_actions().first() {
                ui.label(RichText::new(format!("Last action: {}", a)).weak());
            }
        });

        let ctx = ui.ctx().clone();
        self.editor_window(&ctx);
        self.update_run_enabled();
    }
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
