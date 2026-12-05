mod doc;
mod keyboard;
mod synth;

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::Parser;
use eframe::egui::{self, Color32, RichText};

use doc::{ActionKind, ConfigDoc, NoteMapping};
use midimap::config::{Config, note_name};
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
            .with_inner_size([1290.0, 300.0])
            .with_min_inner_size([480.0, 260.0]),
        ..Default::default()
    };
    eframe::run_native(
        "midimap",
        options,
        Box::new(|_cc| Ok(Box::new(App::new(doc)))),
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
}

enum Status {
    Info(String),
    Error(String),
}

struct Editor {
    note: u8,
    rows: Vec<Row>,
    error: Option<String>,
}

struct Row {
    kind: ActionKind,
    value: String,
    /// Empty for "any channel".
    channel: String,
}

impl App {
    fn new(doc: ConfigDoc) -> Self {
        let (synth, status) = match Synth::new() {
            Ok(s) => (
                Some(s),
                Status::Info("Click a key to play it, double-click to edit its mappings.".into()),
            ),
            Err(e) => (None, Status::Error(format!("Sound disabled: {}", e))),
        };
        let mut app = Self {
            mappings: doc.note_mappings(),
            doc,
            synth,
            selected: None,
            editor: None,
            status,
            shadow_warning: None,
        };
        app.check_shadowing();
        app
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
                self.mappings = self.doc.note_mappings();
                self.status = Status::Info("Reloaded.".into());
            }
            Err(e) => self.status = Status::Error(e),
        }
        self.check_shadowing();
    }

    fn open_editor(&mut self, note: u8) {
        let rows = self
            .mappings
            .get(&note)
            .into_iter()
            .flatten()
            .map(|m| Row {
                kind: m.kind,
                value: m.value.clone(),
                channel: m.channel.map(|c| c.to_string()).unwrap_or_default(),
            })
            .collect();
        self.editor = Some(Editor {
            note,
            rows,
            error: None,
        });
    }

    /// Apply the editor's rows and write the file. On error nothing changes on disk.
    fn save(&mut self, note: u8, rows: &[Row]) -> Result<(), String> {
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
        doc.set_note_mappings(note, &mappings)?;
        doc.save()?;
        self.doc = doc;
        self.mappings = self.doc.note_mappings();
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
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                editor_ui(ui, &mut editor, &mut action);
            });

        match action {
            Some(EditorAction::Save) => {
                let rows = std::mem::take(&mut editor.rows);
                match self.save(editor.note, &rows) {
                    Ok(()) => return,
                    Err(e) => {
                        editor.rows = rows;
                        editor.error = Some(e);
                    }
                }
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
    Save,
    Cancel,
}

fn editor_ui(ui: &mut egui::Ui, editor: &mut Editor, action: &mut Option<EditorAction>) {
    if editor.rows.is_empty() {
        ui.label("No mappings for this key yet.");
    } else {
        let mut remove = None;
        egui::Grid::new("mappings")
            .num_columns(4)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label("action");
                ui.label("value");
                ui.label("channel");
                ui.end_row();
                for (i, row) in editor.rows.iter_mut().enumerate() {
                    egui::ComboBox::from_id_salt(("kind", i))
                        .width(64.0)
                        .selected_text(row.kind.as_str())
                        .show_ui(ui, |ui| {
                            for k in ActionKind::ALL {
                                ui.selectable_value(&mut row.kind, k, k.as_str());
                            }
                        });
                    let hint = match row.kind {
                        ActionKind::Keys => "cmd+shift+z",
                        ActionKind::Text => "α",
                        ActionKind::Sh => "say hello",
                    };
                    ui.add(
                        egui::TextEdit::singleline(&mut row.value)
                            .hint_text(hint)
                            .desired_width(220.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut row.channel)
                            .hint_text("any")
                            .desired_width(40.0),
                    );
                    if ui.small_button("✕").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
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
        if ui.button("Save").clicked() {
            *action = Some(EditorAction::Save);
        }
        if ui.button("Cancel").clicked() {
            *action = Some(EditorAction::Cancel);
        }
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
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
                let resp = keyboard::keyboard(ui, &self.mappings, self.selected);
                if let Some(n) = resp.pressed {
                    self.selected = Some(n);
                    if let Some(s) = &self.synth {
                        s.play(n);
                    }
                }
                if let Some(n) = resp.double_clicked {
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
                ui.label(format!("{} (MIDI {}) → {}", note_name(n), n, summary));
            }
        });

        let ctx = ui.ctx().clone();
        self.editor_window(&ctx);
    }
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
