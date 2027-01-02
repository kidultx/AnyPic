//! Preferences that outlive a run: screenshot switches, encoding parameters and export location.
//!
//! `settings.json` lives in the per-user application data folder: Application Support/AnyPic
//! on macOS, APPDATA/AnyPic on Windows, and XDG_CONFIG_HOME/anypic (or ~/.config/anypic) elsewhere.
//! Missing or damaged files give safe defaults; reading never writes the file.
//!
//! The v1 app shares this file. New settings use `v2_` keys rather than its `format`, `presets`,
//! etc. [`merged`] keeps every unmanaged member's original JSON text. The two M4 screenshot
//! keys retain their names and defaults. If v1 rewrites the file it can still drop our keys.
//! JSON parsing and writing use `std` only; saves use a temporary file followed by rename.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::compress::OutputFormat;
use crate::frame;
use crate::shot_shortcut;

const FILE_NAME: &str = "settings.json";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DestKind {
    Beside,
    Folder,
}

/// Stable values, not widget indices or unsubmitted input drafts.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Prefs {
    /// The user's saved intent, not a temporary hot-key registration failure.
    pub shot_shortcut: bool,
    /// The remembered key, including while the shortcut is disabled.
    pub shot_shortcut_binding: cpui::Shortcut,
    pub shot_copy_to_clipboard: bool,
    pub format: OutputFormat,
    /// Zero means no resize; otherwise one of the supported long-edge sizes.
    pub resize_edge: u32,
    /// Zero means off. Positive values are whole KiB, stored as bytes.
    pub target_bytes: u64,
    pub dest_kind: DestKind,
    pub dest_folder: Option<PathBuf>,
    /// Optional card styling; hidden presets remain remembered while disabled.
    pub frame_enabled: bool,
    pub frame_options: frame::Options,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            shot_shortcut: true,
            shot_shortcut_binding: shot_shortcut::default_shortcut(),
            shot_copy_to_clipboard: true,
            format: OutputFormat::Auto,
            resize_edge: 0,
            target_bytes: 0,
            dest_kind: DestKind::Beside,
            dest_folder: None,
            frame_enabled: false,
            frame_options: frame::Options::default(),
        }
    }
}

/// Where this user's `settings.json` goes, or `None` when the environment names no home folder.
pub fn default_path() -> Option<PathBuf> {
    path_in(|key| std::env::var_os(key))
}

/// The location rule of [`default_path`], with the environment passed in so it can be tested.
fn path_in(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = PathBuf::from(env("HOME")?);
        Some(
            home.join("Library")
                .join("Application Support")
                .join("AnyPic")
                .join(FILE_NAME),
        )
    }
    #[cfg(windows)]
    {
        let appdata = PathBuf::from(env("APPDATA")?);
        Some(appdata.join("AnyPic").join(FILE_NAME))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        if let Some(xdg) = env("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()) {
            return Some(PathBuf::from(xdg).join("anypic").join(FILE_NAME));
        }
        let home = PathBuf::from(env("HOME")?);
        Some(home.join(".config").join("anypic").join(FILE_NAME))
    }
}

/// The saved preferences, or the defaults when the file is missing, unreadable or not the shape
/// [`parse`] accepts.
pub fn load(path: &Path) -> Prefs {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| parse(&text))
        .unwrap_or_default()
}

/// Writes preferences on an explicit change, preserving unmanaged members (see [`merged`]).
/// A temporary file followed by rename keeps the old file intact if a write fails.
pub fn save(path: &Path, prefs: &Prefs) -> Result<(), String> {
    // Reject invalid typed input even when disabled, before creating a directory or temp file.
    shot_shortcut::normalize(prefs.shot_shortcut_binding)?;
    if prefs
        .dest_folder
        .as_ref()
        .is_some_and(|folder| folder.to_str().is_none())
    {
        return Err("导出目录不是有效的 UTF-8 路径，无法保存设置".to_owned());
    }
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        fs::create_dir_all(dir).map_err(|e| format!("创建目录 {} 失败：{e}", dir.display()))?;
    }
    let existing = fs::read_to_string(path).unwrap_or_default();
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if let Err(e) = fs::write(&tmp, merged(&existing, prefs)) {
        return Err(format!("写入 {} 失败：{e}", tmp.display()));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入 {} 失败：{e}", path.display()));
    }
    Ok(())
}

/// The managed members of a fresh settings file, in a stable order.
pub fn to_json(prefs: &Prefs) -> String {
    // Keep the existing pure, infallible serializer; save rejects invalid bindings first.
    let binding = shot_shortcut::to_config(prefs.shot_shortcut_binding).unwrap_or_else(|_| {
        shot_shortcut::to_config(shot_shortcut::default_shortcut())
            .expect("the default screenshot shortcut has config text")
    });
    let binding = json_string(&binding);
    let format = match prefs.format {
        OutputFormat::Auto | OutputFormat::Webp => "auto",
        OutputFormat::Jpg => "jpg",
        OutputFormat::Png => "png",
    };
    let dest = match prefs.dest_kind {
        DestKind::Beside => "beside",
        DestKind::Folder => "folder",
    };
    let folder = prefs
        .dest_folder
        .as_ref()
        .map(|path| json_string(&path.to_string_lossy()))
        .unwrap_or_else(|| "null".to_owned());
    let background = prefs.frame_options.background.as_str();
    let padding = prefs.frame_options.padding.as_str();
    let corners = prefs.frame_options.corners.as_str();
    format!(
        "{{\n  \"shot_shortcut\": {shot_shortcut},\n  \"shot_copy_to_clipboard\": {shot_copy},\n  \"v2_shot_shortcut_binding\": {binding},\n  \"v2_output_format\": \"{format}\",\n  \"v2_resize_long_edge\": {resize},\n  \"v2_target_bytes\": {target},\n  \"v2_export_mode\": \"{dest}\",\n  \"v2_export_folder\": {folder},\n  \"v2_frame_enabled\": {frame_enabled},\n  \"v2_frame_background\": \"{background}\",\n  \"v2_frame_padding\": \"{padding}\",\n  \"v2_frame_corners\": \"{corners}\",\n  \"v2_frame_stroke\": {stroke},\n  \"v2_frame_shadow\": {shadow}\n}}\n",
        shot_shortcut = prefs.shot_shortcut,
        shot_copy = prefs.shot_copy_to_clipboard,
        resize = prefs.resize_edge,
        target = prefs.target_bytes,
        frame_enabled = prefs.frame_enabled,
        stroke = prefs.frame_options.stroke,
        shadow = prefs.frame_options.shadow,
    )
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch <= '\u{1f}' => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// The text [`save`] writes. Unmanaged keys and values retain their original JSON slices;
/// only our managed fields are replaced. Explicit saves repair an unusable file.
pub fn merged(existing: &str, prefs: &Prefs) -> String {
    let Some(members) = members(existing) else {
        return to_json(prefs);
    };
    let others: Vec<&Member<'_>> = members
        .iter()
        .filter(|member| !is_managed(&member.key))
        .collect();
    if others.is_empty() {
        return to_json(prefs);
    }
    let mut out = String::from("{\n");
    for member in others {
        out.push_str("  ");
        out.push_str(member.raw_key);
        out.push_str(": ");
        out.push_str(member.raw_value);
        out.push_str(",\n");
    }
    let managed = to_json(prefs);
    out.push_str(managed.strip_prefix("{\n").expect("our JSON object prefix"));
    out
}

fn is_managed(key: &str) -> bool {
    matches!(
        key,
        "shot_shortcut"
            | "shot_copy_to_clipboard"
            | "v2_shot_shortcut_binding"
            | "v2_output_format"
            | "v2_resize_long_edge"
            | "v2_target_bytes"
            | "v2_export_mode"
            | "v2_export_folder"
            | "v2_frame_enabled"
            | "v2_frame_background"
            | "v2_frame_padding"
            | "v2_frame_corners"
            | "v2_frame_stroke"
            | "v2_frame_shadow"
    )
}

/// Reads the text [`save`] writes (with or without the members of other apps). `None` when the
/// text is not a JSON object of the expected shape — a switch whose value is not `true` /
/// `false` counts as the wrong shape. Keys this version does not know are skipped; a switch
/// that is missing keeps its default.
pub fn parse(text: &str) -> Option<Prefs> {
    let mut prefs = Prefs::default();
    for member in members(text)? {
        match member.key.as_str() {
            "shot_shortcut" => prefs.shot_shortcut = switch_value(member.raw_value)?,
            "shot_copy_to_clipboard" => {
                prefs.shot_copy_to_clipboard = switch_value(member.raw_value)?
            }
            "v2_shot_shortcut_binding" => {
                prefs.shot_shortcut_binding = string_value(member.raw_value)
                    .as_deref()
                    .and_then(shot_shortcut::parse_config)
                    .unwrap_or_else(shot_shortcut::default_shortcut);
            }
            "v2_output_format" => {
                prefs.format = match string_value(member.raw_value).as_deref() {
                    Some("jpg") => OutputFormat::Jpg,
                    Some("png") => OutputFormat::Png,
                    _ => OutputFormat::Auto,
                };
            }
            "v2_resize_long_edge" => {
                prefs.resize_edge = member
                    .raw_value
                    .parse::<u32>()
                    .ok()
                    .filter(|edge| matches!(edge, 0 | 800 | 1280 | 1600 | 1920 | 2560 | 3840))
                    .unwrap_or(0);
            }
            "v2_target_bytes" => {
                prefs.target_bytes = member
                    .raw_value
                    .parse::<u64>()
                    .ok()
                    .filter(|bytes| bytes % 1024 == 0)
                    .unwrap_or(0);
            }
            "v2_export_mode" => {
                prefs.dest_kind = if string_value(member.raw_value).as_deref() == Some("folder") {
                    DestKind::Folder
                } else {
                    DestKind::Beside
                };
            }
            "v2_export_folder" => {
                prefs.dest_folder = string_value(member.raw_value)
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute());
            }
            "v2_frame_enabled" => {
                prefs.frame_enabled = switch_value(member.raw_value).unwrap_or(false);
            }
            "v2_frame_background" => {
                prefs.frame_options.background = string_value(member.raw_value)
                    .as_deref()
                    .and_then(frame::Background::from_str)
                    .unwrap_or(frame::Options::default().background);
            }
            "v2_frame_padding" => {
                prefs.frame_options.padding = string_value(member.raw_value)
                    .as_deref()
                    .and_then(frame::Padding::from_str)
                    .unwrap_or(frame::Options::default().padding);
            }
            "v2_frame_corners" => {
                prefs.frame_options.corners = string_value(member.raw_value)
                    .as_deref()
                    .and_then(frame::Corners::from_str)
                    .unwrap_or(frame::Options::default().corners);
            }
            "v2_frame_stroke" => {
                prefs.frame_options.stroke = switch_value(member.raw_value).unwrap_or(true);
            }
            "v2_frame_shadow" => {
                prefs.frame_options.shadow = switch_value(member.raw_value).unwrap_or(false);
            }
            _ => {}
        }
    }
    Some(prefs)
}

fn string_value(raw: &str) -> Option<String> {
    let mut json = Json {
        bytes: raw.as_bytes(),
        at: 0,
    };
    let value = json.string()?;
    (json.at == json.bytes.len()).then_some(value)
}

/// A switch is stored as the JSON literal `true` or `false` and nothing else.
fn switch_value(raw: &str) -> Option<bool> {
    match raw {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// One member of a JSON object as it was written: the decoded key, the key's text (quotes
/// included) and the value's text.
struct Member<'a> {
    key: String,
    raw_key: &'a str,
    raw_value: &'a str,
}

/// The members of a JSON object in file order. `None` unless `text` is exactly one JSON object
/// (a byte-order mark in front is tolerated).
fn members(text: &str) -> Option<Vec<Member<'_>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut json = Json {
        bytes: text.as_bytes(),
        at: 0,
    };
    let mut out = Vec::new();
    json.ws();
    json.expect(b'{')?;
    json.ws();
    if json.peek() == Some(b'}') {
        json.at += 1;
    } else {
        loop {
            json.ws();
            let key_start = json.at;
            let key = json.string()?;
            let key_end = json.at;
            json.ws();
            json.expect(b':')?;
            json.ws();
            let value_start = json.at;
            json.skip_value()?;
            let value_end = json.at;
            out.push(Member {
                key,
                raw_key: text.get(key_start..key_end)?,
                raw_value: text.get(value_start..value_end)?,
            });
            json.ws();
            match json.next()? {
                b',' => continue,
                b'}' => break,
                _ => return None,
            }
        }
    }
    json.ws();
    (json.at == json.bytes.len()).then_some(out)
}

/// Just enough JSON for the settings file: a cursor over the bytes.
struct Json<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Json<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Some(byte)
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn expect(&mut self, want: u8) -> Option<()> {
        (self.next()? == want).then_some(())
    }

    /// Consumes `word` when it is next; anything else leaves the cursor where it was.
    fn literal(&mut self, word: &str) -> Option<()> {
        let end = self.at + word.len();
        if self.bytes.get(self.at..end)? != word.as_bytes() {
            return None;
        }
        self.at = end;
        Some(())
    }

    /// A JSON string, quotes included. Bytes outside escapes are copied as they are (UTF-8).
    fn string(&mut self) -> Option<String> {
        self.expect(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            match self.next()? {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let escaped = match self.next()? {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.unicode_escape()?,
                        _ => return None,
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(escaped.encode_utf8(&mut buf).as_bytes());
                }
                // Raw control characters are not allowed inside JSON strings.
                0x00..=0x1f => return None,
                byte => out.push(byte),
            }
        }
    }

    /// The character after `\u`, including a surrogate pair written as two escapes.
    fn unicode_escape(&mut self) -> Option<char> {
        let high = self.hex4()?;
        let code = if (0xd800..0xdc00).contains(&high) {
            self.expect(b'\\')?;
            self.expect(b'u')?;
            let low = self.hex4()?;
            if !(0xdc00..0xe000).contains(&low) {
                return None;
            }
            0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00)
        } else {
            high
        };
        char::from_u32(code)
    }

    fn hex4(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..4 {
            let digit = char::from(self.next()?).to_digit(16)?;
            value = value * 16 + digit;
        }
        Some(value)
    }

    /// A JSON number: `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`.
    fn number(&mut self) -> Option<()> {
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        match self.next()? {
            b'0' => {}
            b'1'..=b'9' => self.digits(),
            _ => return None,
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return None;
            }
            self.digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return None;
            }
            self.digits();
        }
        Some(())
    }

    fn digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
    }

    /// Any JSON value, for keys the app does not read.
    fn skip_value(&mut self) -> Option<()> {
        match self.peek()? {
            b'"' => self.string().map(|_| ()),
            b't' => self.literal("true"),
            b'f' => self.literal("false"),
            b'n' => self.literal("null"),
            b'-' | b'0'..=b'9' => self.number(),
            b'[' => {
                self.at += 1;
                self.ws();
                if self.peek() == Some(b']') {
                    self.at += 1;
                    return Some(());
                }
                loop {
                    self.ws();
                    self.skip_value()?;
                    self.ws();
                    match self.next()? {
                        b',' => continue,
                        b']' => return Some(()),
                        _ => return None,
                    }
                }
            }
            b'{' => {
                self.at += 1;
                self.ws();
                if self.peek() == Some(b'}') {
                    self.at += 1;
                    return Some(());
                }
                loop {
                    self.ws();
                    self.string()?;
                    self.ws();
                    self.expect(b':')?;
                    self.ws();
                    self.skip_value()?;
                    self.ws();
                    match self.next()? {
                        b',' => continue,
                        b'}' => return Some(()),
                        _ => return None,
                    }
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{Key, KeyCode, Mods, Shortcut};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("anypic-prefs-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn defaults_are_both_switches_on() {
        assert_eq!(
            Prefs::default().shot_shortcut_binding,
            shot_shortcut::default_shortcut()
        );
        assert_eq!(
            Prefs::default(),
            Prefs {
                shot_shortcut: true,
                shot_copy_to_clipboard: true,
                ..Prefs::default()
            }
        );
    }

    #[test]
    fn to_json_and_parse_round_trip_every_combination() {
        for (shot_shortcut, shot_copy_to_clipboard) in
            [(true, true), (true, false), (false, true), (false, false)]
        {
            let prefs = Prefs {
                shot_shortcut,
                shot_copy_to_clipboard,
                ..Prefs::default()
            };
            let text = to_json(&prefs);
            assert_eq!(parse(&text), Some(prefs.clone()), "{text}");
        }
        let text = to_json(&Prefs {
            shot_shortcut: false,
            shot_copy_to_clipboard: true,
            ..Prefs::default()
        });
        assert_eq!(
            text,
            "{\n  \"shot_shortcut\": false,\n  \"shot_copy_to_clipboard\": true,\n  \"v2_shot_shortcut_binding\": \"mod-alt-s\",\n  \"v2_output_format\": \"auto\",\n  \"v2_resize_long_edge\": 0,\n  \"v2_target_bytes\": 0,\n  \"v2_export_mode\": \"beside\",\n  \"v2_export_folder\": null,\n  \"v2_frame_enabled\": false,\n  \"v2_frame_background\": \"lavender\",\n  \"v2_frame_padding\": \"standard\",\n  \"v2_frame_corners\": \"medium\",\n  \"v2_frame_stroke\": true,\n  \"v2_frame_shadow\": false\n}\n"
        );
    }

    #[test]
    fn shortcut_bindings_round_trip_canonical_config_even_while_disabled() {
        for enabled in [false, true] {
            for text in [
                "mod-alt-s",
                "MOD-SHIFT-9",
                "ctrl-alt-1",
                "alt--",
                "mod-`",
                "alt-\\",
                "mod-;",
                "alt-pageup",
                "ctrl-enter",
                "mod-space",
                "f12",
            ] {
                let binding = shot_shortcut::parse_config(text).unwrap();
                let prefs = Prefs {
                    shot_shortcut: enabled,
                    shot_shortcut_binding: binding,
                    format: OutputFormat::Jpg,
                    ..Prefs::default()
                };
                let serialized = to_json(&prefs);
                assert_eq!(parse(&serialized), Some(prefs.clone()), "{serialized}");
                assert_eq!(parse(&merged(V1_FILE, &prefs)), Some(prefs));
                let raw = members(&serialized)
                    .unwrap()
                    .into_iter()
                    .find(|member| member.key == "v2_shot_shortcut_binding")
                    .unwrap()
                    .raw_value;
                assert_eq!(
                    string_value(raw),
                    Some(shot_shortcut::to_config(binding).unwrap())
                );
                assert_ne!(binding.to_text().unwrap(), binding.to_string());
            }
        }
    }

    #[test]
    fn missing_or_invalid_shortcut_binding_defaults_only_that_field() {
        let other_fields = r#""shot_shortcut": false, "shot_copy_to_clipboard": false,
            "v2_output_format": "png", "v2_resize_long_edge": 1600,
            "v2_target_bytes": 748544, "v2_export_mode": "folder",
            "v2_frame_enabled": true, "v2_frame_background": "ink""#;
        let expected = Prefs {
            shot_shortcut: false,
            shot_copy_to_clipboard: false,
            format: OutputFormat::Png,
            resize_edge: 1600,
            target_bytes: 731 * 1024,
            dest_kind: DestKind::Folder,
            frame_enabled: true,
            frame_options: frame::Options {
                background: frame::Background::Ink,
                ..frame::Options::default()
            },
            ..Prefs::default()
        };
        assert_eq!(
            parse(&format!("{{{other_fields}}}")),
            Some(expected.clone())
        );
        for raw in [
            "null",
            "true",
            "false",
            "123",
            "-1",
            "1.5",
            "[]",
            "{}",
            r#""""#,
            r#""not-a-shortcut""#,
            r#""s""#,
            r#""7""#,
            r#""space""#,
            r#""shift-s""#,
            r#""shift-space""#,
            r#""shift-f5""#,
            r#""mod-esc""#,
            r#""ctrl-escape""#,
            r#""alt-tab""#,
            r#""f13""#,
            r#""mod-é""#,
            r#""mod-界""#,
            r#""ctrl-😀""#,
            r#""mod-é""#,
            r#""mod-😀""#,
            r#""ctrl-!""#,
            r#""ctrl-+""#,
            r#""mod-copy""#,
            r#""Ctrl+Alt+S""#,
            r#""⌥⌘S""#,
        ] {
            let text = format!("{{{other_fields}, \"v2_shot_shortcut_binding\": {raw}}}");
            assert_eq!(parse(&text), Some(expected.clone()), "{raw}");
        }
    }

    #[test]
    fn shortcut_binding_decodes_escaped_keys_and_ascii_values() {
        let text = r#"{"shot_shortcut": false, "v2_output_format": "jpg",
            "v2_shot_shortcut_binding": "Ctrl-Shift-S"}"#;
        assert_eq!(
            parse(text),
            Some(Prefs {
                shot_shortcut: false,
                shot_shortcut_binding: Shortcut::new('s').ctrl().shift(),
                format: OutputFormat::Jpg,
                ..Prefs::default()
            })
        );
    }

    #[test]
    fn the_last_shortcut_member_wins_including_invalid_value_fallback() {
        for (first, last, binding) in [
            (r#""alt-a""#, r#""f6""#, Shortcut::new(Key::F6)),
            (
                r#""alt-a""#,
                r#""shift-f5""#,
                shot_shortcut::default_shortcut(),
            ),
            (r#""alt-a""#, "false", shot_shortcut::default_shortcut()),
            ("null", r#""alt-s""#, Shortcut::new('s').alt()),
            (
                r#""broken""#,
                r#""CTRL-SHIFT-S""#,
                Shortcut::new('s').ctrl().shift(),
            ),
        ] {
            let text = format!(
                r#"{{"v2_shot_shortcut_binding": {first},
                    "v2_shot_shortcut_binding": {last}, "shot_shortcut": false}}"#
            );
            assert_eq!(
                parse(&text),
                Some(Prefs {
                    shot_shortcut: false,
                    shot_shortcut_binding: binding,
                    ..Prefs::default()
                }),
                "{text}"
            );
        }
    }

    #[test]
    fn merging_shortcut_duplicates_preserves_unknown_and_legacy_raw_slices() {
        let existing = r#"{"v2_shot_shortcut_binding":"alt-a",
            "v2_shot_shortcut_binding":"f4",
            "screenshotShortcut":"Cmd+1",
            "v2_future": { "number": 1e+02, "array": [true, null, "raw\/slash"] },
            "presets": [ { "name": "图" } ]}"#;
        let prefs = Prefs {
            shot_shortcut: false,
            shot_shortcut_binding: Shortcut::command('7').shift(),
            ..Prefs::default()
        };
        let text = merged(existing, &prefs);
        assert_eq!(parse(&text), Some(prefs));
        assert_eq!(text.matches("\"v2_shot_shortcut_binding\"").count(), 1);
        assert!(!text.contains(r#""alt-a""#));
        assert!(!text.contains(r#""f4""#));
        assert!(text.contains(r#""screenshotShortcut": "Cmd+1""#));
        let before: Vec<_> = members(existing)
            .unwrap()
            .into_iter()
            .filter(|member| !is_managed(&member.key))
            .map(|member| (member.raw_key, member.raw_value))
            .collect();
        let after: Vec<_> = members(&text)
            .unwrap()
            .into_iter()
            .filter(|member| !is_managed(&member.key))
            .map(|member| (member.raw_key, member.raw_value))
            .collect();
        assert_eq!(after, before);
    }

    #[test]
    fn explicit_command_config_follows_platform_support_without_losing_other_prefs() {
        let binding = if cfg!(target_vendor = "apple") {
            Shortcut {
                mods: Mods {
                    cmd: true,
                    alt: true,
                    shift: true,
                    ..Mods::default()
                },
                key: KeyCode::Char('7'),
            }
        } else {
            shot_shortcut::default_shortcut()
        };
        let text = r#"{"shot_shortcut": false, "v2_output_format": "jpg",
            "v2_shot_shortcut_binding": "cmd-alt-shift-7"}"#;
        assert_eq!(
            parse(text),
            Some(Prefs {
                shot_shortcut: false,
                shot_shortcut_binding: binding,
                format: OutputFormat::Jpg,
                ..Prefs::default()
            })
        );
    }

    #[test]
    fn save_then_load_round_trips_and_creates_the_folder() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("AnyPic").join("settings.json");
        assert!(!path.exists());
        let prefs = Prefs {
            shot_shortcut: false,
            shot_shortcut_binding: Shortcut::new('\\').alt(),
            shot_copy_to_clipboard: false,
            ..Prefs::default()
        };
        save(&path, &prefs).unwrap();
        assert_eq!(load(&path), prefs);
        assert_eq!(fs::read_to_string(&path).unwrap(), to_json(&prefs));

        // Saving again replaces the file, and the temporary file is gone.
        let again = Prefs {
            shot_shortcut: true,
            shot_shortcut_binding: Shortcut::new(Key::F12),
            shot_copy_to_clipboard: false,
            ..Prefs::default()
        };
        save(&path, &again).unwrap();
        assert_eq!(load(&path), again);
        let names: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json".to_owned()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loading_missing_default_or_invalid_shortcut_binding_never_writes() {
        let dir = temp_dir("shortcut-load");
        let path = dir.join("nested").join("settings.json");
        assert_eq!(load(&path), Prefs::default());
        assert!(!dir.exists());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in [
            V1_FILE,
            r#"{"shot_shortcut":false,"v2_output_format":"png"}"#,
            r#"{"shot_shortcut":false,"v2_output_format":"png",
                "v2_shot_shortcut_binding":"mod-alt-s"}"#,
            r#"{"shot_shortcut":false,"v2_output_format":"png",
                "v2_shot_shortcut_binding":"shift-f5","v2_future":{"raw": 1e+2}}"#,
            r#"{"shot_shortcut":false,"v2_output_format":"png",
                "v2_shot_shortcut_binding":null}"#,
            r#"{"shot_shortcut":false,"v2_output_format":"png",
                "v2_shot_shortcut_binding":"ctrl-😀"}"#,
        ] {
            fs::write(&path, text).unwrap();
            let expected = parse(text).unwrap();
            assert_eq!(
                expected.shot_shortcut_binding,
                shot_shortcut::default_shortcut()
            );
            assert_eq!(load(&path), expected);
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert!(!path.with_file_name("settings.json.tmp").exists());
            assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_typed_shortcut_binding_is_rejected_before_any_save_side_effect() {
        let dir = temp_dir("shortcut-invalid-save");
        let path = dir.join("nested").join("settings.json");
        let mut invalid_bindings = vec![
            Shortcut::new('s'),
            Shortcut::new('s').shift(),
            Shortcut::new(Key::F5).shift(),
            Shortcut::command(Key::Escape),
            Shortcut::command(Key::Tab),
            Shortcut::command('é'),
            Shortcut::command('!'),
            Shortcut::command(Key::Copy),
            Shortcut::command(Key::WordLeft),
        ];
        if !cfg!(target_vendor = "apple") {
            invalid_bindings.push(Shortcut {
                mods: Mods {
                    cmd: true,
                    ..Mods::default()
                },
                key: KeyCode::Char('s'),
            });
        }
        for enabled in [false, true] {
            for &binding in &invalid_bindings {
                let prefs = Prefs {
                    shot_shortcut: enabled,
                    shot_shortcut_binding: binding,
                    ..Prefs::default()
                };
                assert!(save(&path, &prefs).is_err(), "{binding:?}");
                assert!(!dir.exists());
            }
        }

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, V1_FILE).unwrap();
        let tmp = path.with_file_name("settings.json.tmp");
        fs::write(&tmp, "existing temporary file").unwrap();
        for enabled in [false, true] {
            for &binding in &invalid_bindings {
                let prefs = Prefs {
                    shot_shortcut: enabled,
                    shot_shortcut_binding: binding,
                    ..Prefs::default()
                };
                assert!(save(&path, &prefs).is_err(), "{binding:?}");
                assert_eq!(fs::read_to_string(&path).unwrap(), V1_FILE);
                assert_eq!(fs::read_to_string(&tmp).unwrap(), "existing temporary file");
            }
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_a_raw_uppercase_binding_writes_canonical_text() {
        let dir = temp_dir("shortcut-uppercase-save");
        let path = dir.join("settings.json");
        let binding = Shortcut {
            key: KeyCode::Char('K'),
            mods: Shortcut::command('k').alt().shift().mods,
        };
        let prefs = Prefs {
            shot_shortcut: false,
            shot_shortcut_binding: binding,
            ..Prefs::default()
        };
        save(&path, &prefs).unwrap();
        assert_eq!(
            load(&path),
            Prefs {
                shot_shortcut_binding: shot_shortcut::normalize(binding).unwrap(),
                ..prefs
            }
        );
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("\"v2_shot_shortcut_binding\": \"mod-alt-shift-k\"")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_or_unreadable_files_give_the_defaults() {
        let dir = temp_dir("missing");
        assert_eq!(load(&dir.join("settings.json")), Prefs::default());
        // A directory where the file should be cannot be read as text either.
        fs::create_dir_all(dir.join("settings.json")).unwrap();
        assert_eq!(load(&dir.join("settings.json")), Prefs::default());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_json_gives_the_defaults() {
        let damaged = [
            "",
            "   \n",
            "not json",
            "null",
            "true",
            "[]",
            "[true, false]",
            "{",
            "}",
            "{\"shot_shortcut\": true",
            "{\"shot_shortcut\": true} trailing",
            "{\"shot_shortcut\" true}",
            "{\"shot_shortcut\": true,}",
            "{\"shot_shortcut\": }",
            "{\"shot_shortcut\": \"false\"}",
            "{\"shot_shortcut\": 0}",
            "{\"shot_shortcut\": null}",
            "{\"shot_shortcut\": [false]}",
            "{\"shot_shortcut\": true \"shot_copy_to_clipboard\": false}",
            "{'shot_shortcut': false}",
            "{\"shot_shortcut\": TRUE}",
            "{\"shot_shortcut\": false, \"x\": [1, 2}",
            "{\"shot_shortcut\": false, \"x\": 01}",
        ];
        for text in damaged {
            assert_eq!(parse(text), None, "should be rejected: {text:?}");
        }
        // And `load` of such a file is the default, not an error.
        let dir = temp_dir("damaged");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        for text in damaged {
            fs::write(&path, text).unwrap();
            assert_eq!(load(&path), Prefs::default(), "file text: {text:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_switch_keeps_its_default_and_unknown_keys_are_skipped() {
        assert_eq!(
            parse("{\"shot_shortcut\": false}"),
            Some(Prefs {
                shot_shortcut: false,
                shot_copy_to_clipboard: true,
                ..Prefs::default()
            })
        );
        assert_eq!(
            parse(" { \"shot_copy_to_clipboard\" : false } "),
            Some(Prefs {
                shot_shortcut: true,
                shot_copy_to_clipboard: false,
                ..Prefs::default()
            })
        );
        assert_eq!(parse("{}"), Some(Prefs::default()));
        // Unknown keys of every JSON type, including nested objects and arrays, are skipped.
        let text = r#"{
            "version": 2,
            "name": "AnyPic 中文 😀",
            "ratio": -1.5e-3,
            "flags": [true, false, null, {"a": [1, {"b": "}"}]}],
            "empty": {},
            "shot_copy_to_clipboard": false,
            "shot_shortcut": false
        }"#;
        assert_eq!(
            parse(text),
            Some(Prefs {
                shot_shortcut: false,
                shot_copy_to_clipboard: false,
                ..Prefs::default()
            })
        );
        // A byte-order mark in front is tolerated.
        assert_eq!(
            parse("\u{feff}{\"shot_shortcut\": false}"),
            Some(Prefs {
                shot_shortcut: false,
                shot_copy_to_clipboard: true,
                ..Prefs::default()
            })
        );
        // The last of two equal keys wins, as in most JSON readers.
        assert_eq!(
            parse("{\"shot_shortcut\": false, \"shot_shortcut\": true}"),
            Some(Prefs::default())
        );
    }

    #[test]
    fn escaped_keys_are_read_like_plain_ones() {
        // The key is written with its underscore as a JSON escape.
        let text = "{\"shot\\u005fshortcut\": false}";
        assert_eq!(
            parse(text),
            Some(Prefs {
                shot_shortcut: false,
                shot_copy_to_clipboard: true,
                ..Prefs::default()
            })
        );
    }

    /// A settings file shaped like the v1 AnyPic app's, which keeps its own settings in the
    /// same `settings.json` (shortened, with the same kinds of members).
    const V1_FILE: &str = "{\n  \"format\": \"auto\",\n  \"quality\": 60,\n  \"outputFolder\": \"\",\n  \"screenshotShortcut\": \"Cmd+1\",\n  \"targetSize\": 2097152,\n  \"presets\": [\n    {\n      \"id\": \"builtin-document\",\n      \"name\": \"\",\n      \"quality\": 82\n    },\n    {\n      \"id\": \"builtin-lossless\",\n      \"format\": \"png\"\n    }\n  ],\n  \"activePreset\": \"\"\n}\n";

    fn pairs(text: &str) -> Vec<(String, String)> {
        members(text)
            .unwrap()
            .into_iter()
            .map(|member| (member.key, member.raw_value.to_owned()))
            .collect()
    }

    #[test]
    fn a_v1_settings_file_gives_the_defaults() {
        assert_eq!(parse(V1_FILE), Some(Prefs::default()));
        let dir = temp_dir("v1");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        fs::write(&path, V1_FILE).unwrap();
        assert_eq!(load(&path), Prefs::default());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_keeps_the_other_members_of_a_shared_settings_file() {
        let prefs = Prefs {
            shot_shortcut: false,
            shot_copy_to_clipboard: false,
            ..Prefs::default()
        };
        let text = merged(V1_FILE, &prefs);
        assert_eq!(parse(&text), Some(prefs.clone()));

        // Every v1 member is still there with the exact text it had, and nothing else changed
        // except a comma and the managed preference lines before the closing brace.
        let before = pairs(V1_FILE);
        let after = pairs(&text);
        assert_eq!(after.len(), before.len() + 14);
        for (key, raw) in &before {
            assert!(
                after.contains(&(key.clone(), raw.clone())),
                "{key} changed:\n{text}"
            );
        }
        assert_eq!(after[before.len()].0, "shot_shortcut");
        assert_eq!(after[before.len() + 1].0, "shot_copy_to_clipboard");
        assert_eq!(after[before.len() + 2].0, "v2_shot_shortcut_binding");
        for (key, _) in &after[before.len()..] {
            assert!(is_managed(key));
            assert_eq!(after.iter().filter(|(other, _)| other == key).count(), 1);
        }
    }

    #[test]
    fn save_writes_the_switches_into_a_shared_file_and_keeps_the_rest() {
        let dir = temp_dir("shared");
        let path = dir.join("settings.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, V1_FILE).unwrap();

        let prefs = Prefs {
            shot_shortcut: true,
            shot_shortcut_binding: Shortcut::command('9').shift(),
            shot_copy_to_clipboard: false,
            ..Prefs::default()
        };
        save(&path, &prefs).unwrap();
        assert_eq!(load(&path), prefs);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, merged(V1_FILE, &prefs));
        assert!(text.contains("\"screenshotShortcut\": \"Cmd+1\""));
        assert!(text.contains("\"id\": \"builtin-lossless\""));

        // A second save replaces managed preferences instead of adding them again.
        let again = Prefs {
            shot_shortcut: false,
            shot_shortcut_binding: Shortcut::new('-').alt(),
            shot_copy_to_clipboard: true,
            ..Prefs::default()
        };
        save(&path, &again).unwrap();
        assert_eq!(load(&path), again);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("\"shot_shortcut\"").count(), 1);
        assert_eq!(text.matches("\"shot_copy_to_clipboard\"").count(), 1);
        assert_eq!(text.matches("\"v2_shot_shortcut_binding\"").count(), 1);
        assert_eq!(text.matches("\"presets\"").count(), 1);
        assert_eq!(text, merged(V1_FILE, &again));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_or_switch_only_file_is_rewritten_clean() {
        let prefs = Prefs {
            shot_shortcut: false,
            shot_copy_to_clipboard: false,
            ..Prefs::default()
        };
        assert_eq!(merged("", &prefs), to_json(&prefs));
        assert_eq!(merged("not json", &prefs), to_json(&prefs));
        assert_eq!(merged("[1, 2]", &prefs), to_json(&prefs));
        assert_eq!(merged(&to_json(&Prefs::default()), &prefs), to_json(&prefs));
        assert_eq!(merged("{\"shot_shortcut\": true}", &prefs), to_json(&prefs));
    }

    #[test]
    fn encoding_and_export_preferences_round_trip_with_escaped_paths() {
        for format in [OutputFormat::Auto, OutputFormat::Jpg, OutputFormat::Png] {
            for target_bytes in [0, 500 * 1024, 731 * 1024, u64::MAX / 1024 * 1024] {
                let prefs = Prefs {
                    format,
                    resize_edge: 1280,
                    target_bytes,
                    dest_kind: DestKind::Folder,
                    dest_folder: Some(
                        std::env::temp_dir()
                            .join("图片 😀")
                            .join("quote\"-slash\\-tab\t-newline\n"),
                    ),
                    ..Prefs::default()
                };
                let text = to_json(&prefs);
                assert_eq!(parse(&text), Some(prefs.clone()), "{text}");
                assert_eq!(parse(&merged(V1_FILE, &prefs)), Some(prefs));
            }
        }
    }

    #[test]
    fn invalid_new_fields_fall_back_without_discarding_valid_switches() {
        let text = r#"{
            "shot_shortcut": false,
            "v2_output_format": "webp",
            "v2_resize_long_edge": 999,
            "v2_target_bytes": 123,
            "v2_export_mode": "unknown",
            "v2_export_folder": "relative/path"
        }"#;
        assert_eq!(
            parse(text),
            Some(Prefs {
                shot_shortcut: false,
                ..Prefs::default()
            })
        );
        for raw in [
            "-1",
            "1.5",
            "\"500\"",
            "18446744073709551616",
            "null",
            "true",
        ] {
            let text = format!("{{\"shot_copy_to_clipboard\": false, \"v2_target_bytes\": {raw}}}");
            assert_eq!(
                parse(&text),
                Some(Prefs {
                    shot_copy_to_clipboard: false,
                    ..Prefs::default()
                })
            );
        }
    }

    #[test]
    fn card_presets_round_trip_even_while_disabled() {
        for background in [
            frame::Background::Mist,
            frame::Background::Ink,
            frame::Background::Lavender,
            frame::Background::Blue,
        ] {
            for padding in [
                frame::Padding::Compact,
                frame::Padding::Standard,
                frame::Padding::Wide,
            ] {
                for corners in [
                    frame::Corners::Off,
                    frame::Corners::Small,
                    frame::Corners::Medium,
                ] {
                    for (enabled, stroke, shadow) in [
                        (false, false, false),
                        (true, true, true),
                        (false, true, true),
                    ] {
                        let prefs = Prefs {
                            frame_enabled: enabled,
                            frame_options: frame::Options {
                                background,
                                padding,
                                corners,
                                stroke,
                                shadow,
                            },
                            ..Prefs::default()
                        };
                        assert_eq!(parse(&to_json(&prefs)), Some(prefs.clone()));
                        assert_eq!(parse(&merged(V1_FILE, &prefs)), Some(prefs));
                    }
                }
            }
        }
    }

    #[test]
    fn invalid_card_fields_default_individually_without_reading_legacy_styles() {
        let text = r#"{"shot_shortcut":false,"frameEnabled":true,"background":"photo",
            "v2_frame_enabled":"true","v2_frame_background":"gradient",
            "v2_frame_padding":99,"v2_frame_corners":null,
            "v2_frame_stroke":0,"v2_frame_shadow":[],"v2_future_frame":{"raw": [1, 2]}}"#;
        let prefs = Prefs {
            shot_shortcut: false,
            ..Prefs::default()
        };
        assert_eq!(parse(text), Some(prefs.clone()));
        let merged = merged(text, &prefs);
        assert!(merged.contains("\"frameEnabled\": true"));
        assert!(merged.contains("\"v2_future_frame\": {\"raw\": [1, 2]}"));
        assert_eq!(parse(&merged), Some(prefs));
    }

    #[test]
    fn managed_card_fields_replace_duplicates_and_keep_unknown_raw_members() {
        let text = r#"{"v2_frame_enabled":true,"v2_frame_enabled":false,
            "v2_frame_background":"ink","v2_frame_background":"blue",
            "oldFrame":{"x": 1e+2},"v2_frame_future":[true, null]}"#;
        let prefs = Prefs {
            frame_enabled: true,
            ..Prefs::default()
        };
        let merged = merged(text, &prefs);
        assert_eq!(merged.matches("\"v2_frame_enabled\"").count(), 1);
        assert_eq!(merged.matches("\"v2_frame_background\"").count(), 1);
        assert!(merged.contains("\"oldFrame\": {\"x\": 1e+2}"));
        assert!(merged.contains("\"v2_frame_future\": [true, null]"));
        assert_eq!(parse(&merged), Some(prefs));
    }

    #[test]
    fn managed_fields_replace_duplicates_and_leave_other_v2_keys_untouched() {
        let existing = r#"{"v2_output_format":"jpg","v2_output_format":"png",
            "v2_future": { "arr": [1, 2] }, "v2_export_folder":"/old"}"#;
        let prefs = Prefs {
            format: OutputFormat::Jpg,
            target_bytes: 731 * 1024,
            ..Prefs::default()
        };
        let text = merged(existing, &prefs);
        assert_eq!(parse(&text), Some(prefs));
        assert_eq!(text.matches("\"v2_output_format\"").count(), 1);
        assert!(text.contains("\"v2_future\": { \"arr\": [1, 2] }"));
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_folder_is_not_lossily_saved_over_the_settings_file() {
        use std::os::unix::ffi::OsStringExt;
        let dir = temp_dir("non-utf8");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        fs::write(&path, V1_FILE).unwrap();
        let prefs = Prefs {
            dest_folder: Some(PathBuf::from(OsString::from_vec(b"/tmp/\xff".to_vec()))),
            ..Prefs::default()
        };
        assert!(save(&path, &prefs).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), V1_FILE);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn default_path_is_application_support_on_macos() {
        let env = |key: &str| (key == "HOME").then(|| OsString::from("/Users/someone"));
        assert_eq!(
            path_in(env),
            Some(PathBuf::from(
                "/Users/someone/Library/Application Support/AnyPic/settings.json"
            ))
        );
        // XDG_CONFIG_HOME does not move it on macOS.
        let env = |key: &str| match key {
            "HOME" => Some(OsString::from("/Users/someone")),
            "XDG_CONFIG_HOME" => Some(OsString::from("/tmp/xdg")),
            _ => None,
        };
        assert_eq!(
            path_in(env),
            Some(PathBuf::from(
                "/Users/someone/Library/Application Support/AnyPic/settings.json"
            ))
        );
        assert_eq!(path_in(|_| None), None);
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    #[test]
    fn default_path_follows_xdg_on_other_systems() {
        let env = |key: &str| match key {
            "XDG_CONFIG_HOME" => Some(OsString::from("/home/someone/.xdg")),
            "HOME" => Some(OsString::from("/home/someone")),
            _ => None,
        };
        assert_eq!(
            path_in(env),
            Some(PathBuf::from("/home/someone/.xdg/anypic/settings.json"))
        );
        let env = |key: &str| (key == "HOME").then(|| OsString::from("/home/someone"));
        assert_eq!(
            path_in(env),
            Some(PathBuf::from("/home/someone/.config/anypic/settings.json"))
        );
        let env = |key: &str| (key == "XDG_CONFIG_HOME").then(|| OsString::from(""));
        assert_eq!(path_in(env), None);
    }
}
