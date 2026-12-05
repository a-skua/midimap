//! Reading and rewriting the config file for the GUI.
//!
//! Edits go through `toml_edit` so that comments, ordering and the
//! spelling of untouched entries survive a save.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, Value};

use midimap::config::{Config, Mapping, note_name, parse_note};
use midimap::keys::parse_combo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Keys,
    Text,
    Sh,
}

impl ActionKind {
    pub const ALL: [ActionKind; 3] = [ActionKind::Keys, ActionKind::Text, ActionKind::Sh];

    pub fn as_str(self) -> &'static str {
        match self {
            ActionKind::Keys => "keys",
            ActionKind::Text => "text",
            ActionKind::Sh => "sh",
        }
    }
}

/// One `[[map]]` entry for a note, in the form the editor works with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteMapping {
    /// MIDI channel 1–16, or `None` for any channel.
    pub channel: Option<u8>,
    pub kind: ActionKind,
    /// For `Keys`: tokens joined with `+` (e.g. `cmd+shift+z`).
    /// For `Text` / `Sh`: the literal string.
    pub value: String,
}

impl NoteMapping {
    pub fn summary(&self) -> String {
        let ch = match self.channel {
            Some(c) => format!(" [ch{}]", c),
            None => String::new(),
        };
        format!("{}: {}{}", self.kind.as_str(), self.value, ch)
    }
}

pub struct ConfigDoc {
    path: PathBuf,
    doc: DocumentMut,
}

impl ConfigDoc {
    /// Open the config at `path`. A missing file yields an empty document,
    /// which is created on the first save.
    pub fn open(path: &Path) -> Result<Self, String> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("Cannot read '{}': {}", path.display(), e)),
        };
        Self::parse(path, &text)
    }

    fn parse(path: &Path, text: &str) -> Result<Self, String> {
        let doc: DocumentMut = text
            .parse()
            .map_err(|e| format!("Invalid TOML in '{}': {}", path.display(), e))?;
        Ok(Self {
            path: path.to_path_buf(),
            doc,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The `port` filter (substring of the MIDI input port name), if set.
    pub fn port(&self) -> Option<String> {
        self.doc
            .get("port")
            .and_then(Item::as_str)
            .map(String::from)
    }

    /// The whole config as `midimap run` would load it (notes and CC).
    pub fn runnable_mappings(&self) -> Result<Vec<Mapping>, String> {
        toml::from_str::<Config>(&self.doc.to_string())
            .map_err(|e| format!("Invalid config: {}", e))?
            .into_mappings()
    }

    /// All note mappings, keyed by MIDI note number.
    /// Entries whose note cannot be parsed are skipped (and left untouched on save).
    pub fn note_mappings(&self) -> BTreeMap<u8, Vec<NoteMapping>> {
        let mut out: BTreeMap<u8, Vec<NoteMapping>> = BTreeMap::new();
        let Some(aot) = self.doc.get("map").and_then(Item::as_array_of_tables) else {
            return out;
        };
        for table in aot.iter() {
            if let Some(n) = table_note(table) {
                out.entry(n).or_default().push(read_mapping(table));
            }
        }
        out
    }

    /// Replace the mappings of `note` with `mappings`.
    ///
    /// Existing entries for the note are updated in place (keeping their
    /// comments and note spelling), surplus ones are removed and extra ones
    /// are appended. Nothing changes if validation fails.
    pub fn set_note_mappings(&mut self, note: u8, mappings: &[NoteMapping]) -> Result<(), String> {
        for m in mappings {
            validate(m)?;
        }

        let had_content = !self.doc.to_string().trim().is_empty();
        let mut doc = self.doc.clone();
        if doc.get("map").is_none() {
            doc.insert("map", Item::ArrayOfTables(ArrayOfTables::new()));
        }
        let aot = doc
            .get_mut("map")
            .and_then(Item::as_array_of_tables_mut)
            .ok_or("`map` must be written as [[map]] tables to be edited in the GUI")?;

        let existing: Vec<usize> = aot
            .iter()
            .enumerate()
            .filter(|(_, t)| table_note(t) == Some(note))
            .map(|(i, _)| i)
            .collect();

        for (&idx, m) in existing.iter().zip(mappings) {
            let table = aot.get_mut(idx).expect("index from enumerate");
            write_mapping(table, m);
        }
        for &idx in existing.iter().skip(mappings.len()).rev() {
            aot.remove(idx);
        }
        for m in mappings.iter().skip(existing.len()) {
            let mut table = Table::new();
            table.insert("note", toml_edit::value(note_name(note)));
            write_mapping(&mut table, m);
            // Blank line between tables, but not at the top of an empty file.
            if had_content || !aot.is_empty() {
                table.decor_mut().set_prefix("\n");
            }
            aot.push(table);
        }

        // The result must still load as a config `midimap run` accepts.
        toml::from_str::<Config>(&doc.to_string()).map_err(|e| format!("Invalid config: {}", e))?;

        self.doc = doc;
        Ok(())
    }

    /// Write the document to disk, creating `~/.config/midimap` if needed.
    /// If the path is a symlink (e.g. into a dotfiles repo) its target is written.
    pub fn save(&self) -> Result<(), String> {
        let target = fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir)
                .map_err(|e| format!("Cannot create '{}': {}", dir.display(), e))?;
        }
        let mut tmp = target.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        fs::write(&tmp, self.doc.to_string())
            .map_err(|e| format!("Cannot write '{}': {}", tmp.display(), e))?;
        fs::rename(&tmp, &target).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("Cannot write '{}': {}", target.display(), e)
        })
    }

    #[cfg(test)]
    fn text(&self) -> String {
        self.doc.to_string()
    }
}

fn table_note(table: &Table) -> Option<u8> {
    table
        .get("note")
        .and_then(Item::as_str)
        .and_then(|s| parse_note(s).ok())
}

fn read_mapping(table: &Table) -> NoteMapping {
    let channel = table
        .get("channel")
        .and_then(Item::as_integer)
        .and_then(|c| u8::try_from(c).ok());
    let (kind, value) = if let Some(keys) = table.get("keys").and_then(Item::as_array) {
        let parts: Vec<&str> = keys.iter().filter_map(Value::as_str).collect();
        (ActionKind::Keys, parts.join("+"))
    } else if let Some(text) = table.get("text").and_then(Item::as_str) {
        (ActionKind::Text, text.to_string())
    } else if let Some(sh) = table.get("sh").and_then(Item::as_str) {
        (ActionKind::Sh, sh.to_string())
    } else {
        (ActionKind::Keys, String::new())
    };
    NoteMapping {
        channel,
        kind,
        value,
    }
}

fn write_mapping(table: &mut Table, m: &NoteMapping) {
    set_or_remove(
        table,
        "channel",
        m.channel.map(|c| Value::from(i64::from(c))),
    );
    let keys = (m.kind == ActionKind::Keys).then(|| {
        let mut arr = Array::new();
        for k in split_combo(&m.value) {
            arr.push(k);
        }
        Value::Array(arr)
    });
    set_or_remove(table, "keys", keys);
    set_or_remove(
        table,
        "text",
        (m.kind == ActionKind::Text).then(|| Value::from(m.value.as_str())),
    );
    set_or_remove(
        table,
        "sh",
        (m.kind == ActionKind::Sh).then(|| Value::from(m.value.as_str())),
    );
}

/// Set `key` to `value`, keeping the old value's surrounding whitespace and
/// trailing comment; remove `key` when `value` is `None`.
fn set_or_remove(table: &mut Table, key: &str, value: Option<Value>) {
    match (table.get_mut(key), value) {
        (Some(item), Some(mut v)) => {
            if let Some(old) = item.as_value() {
                *v.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(v);
        }
        (None, Some(v)) => {
            table.insert(key, Item::Value(v));
        }
        (_, None) => {
            table.remove(key);
        }
    }
}

/// Split `cmd+shift+z` into tokens. A trailing `+` key is written `cmd++`.
pub fn split_combo(s: &str) -> Vec<String> {
    let s = s.trim();
    if s == "+" {
        return vec!["+".into()];
    }
    let (head, plus) = match s.strip_suffix("++") {
        Some(h) => (h, true),
        None => (s, false),
    };
    let mut out: Vec<String> = head
        .split('+')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if plus {
        out.push("+".into());
    }
    out
}

fn validate(m: &NoteMapping) -> Result<(), String> {
    if let Some(c) = m.channel
        && !(1..=16).contains(&c)
    {
        return Err(format!("channel must be 1–16, got {}", c));
    }
    match m.kind {
        ActionKind::Keys => {
            let parts = split_combo(&m.value);
            parse_combo(&parts).map_err(|e| format!("Invalid keys '{}': {}", m.value, e))?;
        }
        ActionKind::Text | ActionKind::Sh => {
            if m.value.is_empty() {
                return Err(format!("{} must not be empty", m.kind.as_str()));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"# my config
port = "Arturia"

[[map]]
note = "c4"
keys = ["cmd", "c"]

[[map]]
note = "des4"      # C#4
keys = ["cmd", "v"]

[[map]]
cc = 64
keys = ["space"]
"#;

    fn doc(text: &str) -> ConfigDoc {
        ConfigDoc::parse(Path::new("test.toml"), text).unwrap()
    }

    fn keys(v: &str) -> NoteMapping {
        NoteMapping {
            channel: None,
            kind: ActionKind::Keys,
            value: v.into(),
        }
    }

    #[test]
    fn reads_note_mappings_by_midi_number() {
        let d = doc(SAMPLE);
        let m = d.note_mappings();
        assert_eq!(m[&60], vec![keys("cmd+c")]);
        // `des4` and `cis4` are the same key
        assert_eq!(m[&61], vec![keys("cmd+v")]);
        assert_eq!(m.len(), 2);
        assert_eq!(d.port().as_deref(), Some("Arturia"));
        assert_eq!(doc("").port(), None);
        // Includes the CC entry.
        assert_eq!(d.runnable_mappings().unwrap().len(), 3);
        assert!(doc("[[map]]\nnote = \"c4\"\n").runnable_mappings().is_err());
    }

    #[test]
    fn updates_in_place_keeping_comments() {
        let mut d = doc(SAMPLE);
        d.set_note_mappings(61, &[keys("cmd+shift+v")]).unwrap();
        let out = d.text();
        assert!(out.starts_with("# my config\n"));
        assert!(out.contains(r#"note = "des4"      # C#4"#), "{out}");
        assert!(out.contains(r#"keys = ["cmd", "shift", "v"]"#), "{out}");
        assert!(out.contains("cc = 64"));
    }

    #[test]
    fn switches_action_kind() {
        let mut d = doc(SAMPLE);
        let m = NoteMapping {
            channel: Some(2),
            kind: ActionKind::Text,
            value: "α".into(),
        };
        d.set_note_mappings(60, std::slice::from_ref(&m)).unwrap();
        assert_eq!(d.note_mappings()[&60], vec![m]);
        assert!(!d.text().contains(r#"["cmd", "c"]"#));
    }

    #[test]
    fn appends_and_removes() {
        let mut d = doc(SAMPLE);
        d.set_note_mappings(69, &[keys("f5")]).unwrap();
        assert!(
            d.text()
                .contains("\n\n[[map]]\nnote = \"a4\"\nkeys = [\"f5\"]\n")
        );
        d.set_note_mappings(60, &[]).unwrap();
        let m = d.note_mappings();
        assert!(!m.contains_key(&60));
        assert_eq!(m[&69], vec![keys("f5")]);
        assert!(d.text().contains("cc = 64"));
    }

    #[test]
    fn creates_from_empty_file() {
        let mut d = doc("");
        d.set_note_mappings(60, &[keys("cmd+c")]).unwrap();
        let out = d.text();
        assert_eq!(out, "[[map]]\nnote = \"c4\"\nkeys = [\"cmd\", \"c\"]\n");
        // And it loads as a regular config.
        let cfg: Config = toml::from_str(&out).unwrap();
        assert_eq!(cfg.mappings.len(), 1);
    }

    #[test]
    fn rejects_invalid_input_without_changes() {
        let mut d = doc(SAMPLE);
        let before = d.text();
        assert!(d.set_note_mappings(60, &[keys("cmd+nosuchkey")]).is_err());
        assert!(d.set_note_mappings(60, &[keys("")]).is_err());
        let bad_ch = NoteMapping {
            channel: Some(17),
            ..keys("a")
        };
        assert!(d.set_note_mappings(60, &[bad_ch]).is_err());
        assert_eq!(d.text(), before);
    }

    #[test]
    fn split_combo_handles_plus_key() {
        assert_eq!(split_combo("cmd+c"), vec!["cmd", "c"]);
        assert_eq!(split_combo(" cmd + shift + z "), vec!["cmd", "shift", "z"]);
        assert_eq!(split_combo("cmd++"), vec!["cmd", "+"]);
        assert_eq!(split_combo("+"), vec!["+"]);
        assert!(split_combo("").is_empty());
    }

    #[test]
    fn saves_through_symlink() {
        let dir = std::env::temp_dir().join(format!("midimap-gui-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.toml");
        fs::write(&real, SAMPLE).unwrap();
        let link = dir.join("nested/config.toml");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let mut d = ConfigDoc::open(&link).unwrap();
        d.set_note_mappings(62, &[keys("cmd+z")]).unwrap();
        d.save().unwrap();

        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(
            fs::read_to_string(&real)
                .unwrap()
                .contains(r#"note = "d4""#)
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
