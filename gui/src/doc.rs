//! Reading and rewriting the config file for the GUI.
//!
//! Edits go through `toml_edit` so that comments, ordering and the
//! spelling of untouched entries survive a save.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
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
    /// For `Keys`: tokens joined with `+` (e.g. `cmd+shift+z`, `ctrl+++a`
    /// for `["ctrl", "+", "a"]`); see [`split_combo`].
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
    ///
    /// If the path is a symlink (e.g. into a dotfiles repo) its target is
    /// written, even when that target does not exist yet. The file is
    /// replaced atomically via a uniquely named temporary file in the same
    /// directory, keeping the permissions of the file it replaces.
    pub fn save(&self) -> Result<(), String> {
        let target = resolve_symlinks(&self.path)?;
        let dir = match target.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        fs::create_dir_all(dir).map_err(|e| format!("Cannot create '{}': {}", dir.display(), e))?;

        let err = |e: std::io::Error| format!("Cannot write '{}': {}", target.display(), e);
        // Created exclusively and readable only by the owner (0600 on Unix).
        let mut tmp = tempfile::Builder::new()
            .prefix(".midimap-")
            .suffix(".tmp")
            .tempfile_in(dir)
            .map_err(err)?;
        match fs::metadata(&target) {
            Ok(meta) => tmp
                .as_file()
                .set_permissions(meta.permissions())
                .map_err(err)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(err(e)),
        }
        tmp.write_all(self.doc.to_string().as_bytes())
            .map_err(err)?;
        tmp.as_file().sync_all().map_err(err)?;
        // On failure the temporary file is removed when dropped.
        tmp.persist(&target).map_err(|e| err(e.error))?;
        Ok(())
    }

    #[cfg(test)]
    fn text(&self) -> String {
        self.doc.to_string()
    }
}

/// Follow `path` through any chain of symlinks to the file that should be
/// written. Unlike `fs::canonicalize` this also works when the final target
/// does not exist yet (a dangling link), so the link itself is never replaced.
fn resolve_symlinks(path: &Path) -> Result<PathBuf, String> {
    const MAX_HOPS: usize = 40;
    let mut p = path.to_path_buf();
    for _ in 0..MAX_HOPS {
        match fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                let link = fs::read_link(&p)
                    .map_err(|e| format!("Cannot read link '{}': {}", p.display(), e))?;
                // A relative link is relative to the directory holding it.
                p = match p.parent() {
                    Some(dir) => dir.join(link),
                    None => link,
                };
            }
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(p),
            Err(e) => return Err(format!("Cannot access '{}': {}", p.display(), e)),
        }
    }
    Err(format!(
        "Cannot write '{}': too many levels of symbolic links",
        path.display()
    ))
}

/// The editor's text for a `keys` array.
fn array_combo(keys: &Array) -> String {
    let parts: Vec<&str> = keys.iter().filter_map(Value::as_str).collect();
    parts.join("+")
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
        (ActionKind::Keys, array_combo(keys))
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
    // Leave an unedited `keys` array exactly as written.
    let keys_unchanged = m.kind == ActionKind::Keys
        && table
            .get("keys")
            .and_then(Item::as_array)
            .is_some_and(|a| array_combo(a) == m.value);
    if !keys_unchanged {
        let keys = (m.kind == ActionKind::Keys).then(|| {
            let mut arr = Array::new();
            for k in split_combo(&m.value) {
                arr.push(k);
            }
            Value::Array(arr)
        });
        set_or_remove(table, "keys", keys);
    }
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

/// Split `cmd+shift+z` into tokens.
///
/// `+` separates tokens, and a `+` where a token is expected is the plus key
/// itself: `cmd++` is `["cmd", "+"]` and `ctrl+++a` is `["ctrl", "+", "a"]`.
/// So joining tokens with `+` and splitting again gives the same tokens.
pub fn split_combo(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s.trim_start();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('+') {
            out.push("+".to_string());
            rest = r;
        } else {
            let end = rest.find('+').unwrap_or(rest.len());
            out.push(rest[..end].trim().to_string());
            rest = &rest[end..];
        }
        // The separator after the token, if any.
        rest = rest.trim_start();
        rest = rest.strip_prefix('+').unwrap_or(rest).trim_start();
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
        assert_eq!(split_combo("ctrl+++a"), vec!["ctrl", "+", "a"]);
        assert_eq!(split_combo("++a"), vec!["+", "a"]);
        assert_eq!(split_combo("cmd + + a"), vec!["cmd", "+", "a"]);
        assert_eq!(split_combo("cmd+"), vec!["cmd"]);
        assert!(split_combo("").is_empty());
        for tokens in [
            vec!["ctrl", "+", "a"],
            vec!["+", "+"],
            vec!["cmd", "shift", "+"],
            vec!["+"],
        ] {
            assert_eq!(split_combo(&tokens.join("+")), tokens);
        }
    }

    #[test]
    fn keeps_literal_plus_key_on_save() {
        let mut d = doc("[[map]]\nnote = \"c4\"\nkeys = [\"ctrl\", \"+\", \"a\"]\n");
        let mut m = d.note_mappings()[&60].clone();
        assert_eq!(m, vec![keys("ctrl+++a")]);
        // Changing only the channel leaves the array as written.
        m[0].channel = Some(3);
        d.set_note_mappings(60, &m).unwrap();
        assert!(
            d.text().contains(r#"keys = ["ctrl", "+", "a"]"#),
            "{}",
            d.text()
        );
        // Editing the combo itself also keeps the plus key.
        d.set_note_mappings(60, &[keys("cmd+++b")]).unwrap();
        assert!(
            d.text().contains(r#"keys = ["cmd", "+", "b"]"#),
            "{}",
            d.text()
        );
    }

    #[test]
    fn saves_through_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        fs::write(&real, SAMPLE).unwrap();
        let link = dir.path().join("nested/config.toml");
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
    }

    #[cfg(unix)]
    #[test]
    fn saves_through_dangling_symlink() {
        let dir = tempfile::tempdir().unwrap();
        // Relative link to a file (and directory) that do not exist yet.
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink("dotfiles/midimap.toml", &link).unwrap();

        let mut d = ConfigDoc::open(&link).unwrap();
        d.set_note_mappings(60, &[keys("cmd+c")]).unwrap();
        d.save().unwrap();

        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let real = dir.path().join("dotfiles/midimap.toml");
        assert!(fs::read_to_string(real).unwrap().contains(r#"note = "c4""#));
    }

    #[cfg(unix)]
    #[test]
    fn save_keeps_permissions_and_leaves_no_temp_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // A leftover file named like the old fixed temp path must not matter.
        fs::write(dir.path().join("config.toml.tmp"), "unrelated").unwrap();
        fs::write(&path, SAMPLE).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        let mut d = ConfigDoc::open(&path).unwrap();
        d.set_note_mappings(62, &[keys("cmd+z")]).unwrap();
        d.save().unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains(r#"note = "d4""#)
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("config.toml.tmp")).unwrap(),
            "unrelated"
        );
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");

        // A new file is created owner-only.
        let fresh = dir.path().join("new.toml");
        ConfigDoc::open(&fresh).unwrap().save().unwrap();
        let mode = fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
