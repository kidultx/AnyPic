//! Preferences that outlive a run: the two switches in the settings card.
//!
//! `settings.json` lives in the per-user application data folder:
//!
//! - macOS: `~/Library/Application Support/AnyPic/settings.json`
//! - Windows: `%APPDATA%\AnyPic\settings.json`
//! - other (Linux, BSD, …): `$XDG_CONFIG_HOME/anypic/settings.json`, or
//!   `~/.config/anypic/settings.json` when `XDG_CONFIG_HOME` is not set
//!
//! The file is a flat JSON object with two booleans:
//!
//! ```json
//! {
//!   "shot_shortcut": true,
//!   "shot_copy_to_clipboard": true
//! }
//! ```
//!
//! It is written and read by hand on `std` alone. A missing file, an unreadable one or one that
//! is not this shape gives the defaults — both switches on — so a damaged file never keeps the
//! app from starting or from registering the screenshot hot key.
//!
//! **The v1 AnyPic app keeps its own settings in this same file** (`format`, `quality`,
//! `presets`, …). So [`save`] never writes a bare two-field object over a file that has other
//! members: the members v2 does not know are kept as they were written and only the two
//! switches are set ([`merged`]). v1 reads its struct with Go's `encoding/json`, which ignores
//! the two extra keys, so both apps can use the file. (When v1 itself saves its settings it
//! rewrites the file from its struct and the two keys are gone; v2 then starts from the
//! defaults again until a switch is flipped.)

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "settings.json";

/// The two switches of the settings card, as saved.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Prefs {
    /// 「启用截图快捷键」: hold the system-wide screenshot hot key (⌥⌘S).
    pub shot_shortcut: bool,
    /// 「截图后复制到剪贴板」: put every saved screenshot on the clipboard as PNG.
    pub shot_copy_to_clipboard: bool,
}

impl Default for Prefs {
    /// Both switches on, as on a fresh install.
    fn default() -> Self {
        Prefs {
            shot_shortcut: true,
            shot_copy_to_clipboard: true,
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

/// Writes `prefs` to `path`, creating the folder on the first save. Members of an existing
/// file that are not the two switches are kept (see [`merged`]). The text goes to a temporary
/// file next to the target first and is renamed over it, so an interrupted write leaves the
/// old settings in place.
pub fn save(path: &Path, prefs: &Prefs) -> Result<(), String> {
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

/// The file's text for a file of our own: one JSON object with the two switches.
pub fn to_json(prefs: &Prefs) -> String {
    format!(
        "{{\n  \"shot_shortcut\": {},\n  \"shot_copy_to_clipboard\": {}\n}}\n",
        prefs.shot_shortcut, prefs.shot_copy_to_clipboard
    )
}

/// The text [`save`] writes. Without a usable existing file that is [`to_json`]. When
/// `existing` is a JSON object with other members — the v1 AnyPic app keeps its settings in the
/// same file — those members are written back exactly as they were and the two switches are
/// set, so saving here never erases the other app's settings.
pub fn merged(existing: &str, prefs: &Prefs) -> String {
    let Some(members) = members(existing) else {
        return to_json(prefs);
    };
    let others: Vec<&Member<'_>> = members
        .iter()
        .filter(|member| !is_switch(&member.key))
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
    out.push_str(&format!("  \"shot_shortcut\": {},\n", prefs.shot_shortcut));
    out.push_str(&format!(
        "  \"shot_copy_to_clipboard\": {}\n",
        prefs.shot_copy_to_clipboard
    ));
    out.push_str("}\n");
    out
}

fn is_switch(key: &str) -> bool {
    matches!(key, "shot_shortcut" | "shot_copy_to_clipboard")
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
            _ => {}
        }
    }
    Some(prefs)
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

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anypic-prefs-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn defaults_are_both_switches_on() {
        assert_eq!(
            Prefs::default(),
            Prefs {
                shot_shortcut: true,
                shot_copy_to_clipboard: true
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
            };
            let text = to_json(&prefs);
            assert_eq!(parse(&text), Some(prefs), "{text}");
        }
        let text = to_json(&Prefs {
            shot_shortcut: false,
            shot_copy_to_clipboard: true,
        });
        assert_eq!(
            text,
            "{\n  \"shot_shortcut\": false,\n  \"shot_copy_to_clipboard\": true\n}\n"
        );
    }

    #[test]
    fn save_then_load_round_trips_and_creates_the_folder() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("AnyPic").join("settings.json");
        assert!(!path.exists());
        let prefs = Prefs {
            shot_shortcut: false,
            shot_copy_to_clipboard: false,
        };
        save(&path, &prefs).unwrap();
        assert_eq!(load(&path), prefs);
        assert_eq!(fs::read_to_string(&path).unwrap(), to_json(&prefs));

        // Saving again replaces the file, and the temporary file is gone.
        let again = Prefs {
            shot_shortcut: true,
            shot_copy_to_clipboard: false,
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
                shot_copy_to_clipboard: true
            })
        );
        assert_eq!(
            parse(" { \"shot_copy_to_clipboard\" : false } "),
            Some(Prefs {
                shot_shortcut: true,
                shot_copy_to_clipboard: false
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
                shot_copy_to_clipboard: false
            })
        );
        // A byte-order mark in front is tolerated.
        assert_eq!(
            parse("\u{feff}{\"shot_shortcut\": false}"),
            Some(Prefs {
                shot_shortcut: false,
                shot_copy_to_clipboard: true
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
                shot_copy_to_clipboard: true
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
        };
        let text = merged(V1_FILE, &prefs);
        assert_eq!(parse(&text), Some(prefs));

        // Every v1 member is still there with the exact text it had, and nothing else changed
        // except a comma and the two switch lines before the closing brace.
        let before = pairs(V1_FILE);
        let after = pairs(&text);
        assert_eq!(after.len(), before.len() + 2);
        for (key, raw) in &before {
            assert!(
                after.contains(&(key.clone(), raw.clone())),
                "{key} changed:\n{text}"
            );
        }
        assert_eq!(after[after.len() - 2].0, "shot_shortcut");
        assert_eq!(after[after.len() - 1].0, "shot_copy_to_clipboard");
        assert_eq!(
            text,
            V1_FILE.replace(
                "\"activePreset\": \"\"\n}\n",
                "\"activePreset\": \"\",\n  \"shot_shortcut\": false,\n  \"shot_copy_to_clipboard\": false\n}\n"
            )
        );
    }

    #[test]
    fn save_writes_the_switches_into_a_shared_file_and_keeps_the_rest() {
        let dir = temp_dir("shared");
        let path = dir.join("settings.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, V1_FILE).unwrap();

        let prefs = Prefs {
            shot_shortcut: true,
            shot_copy_to_clipboard: false,
        };
        save(&path, &prefs).unwrap();
        assert_eq!(load(&path), prefs);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, merged(V1_FILE, &prefs));
        assert!(text.contains("\"screenshotShortcut\": \"Cmd+1\""));
        assert!(text.contains("\"id\": \"builtin-lossless\""));

        // A second save sets the switches in place instead of adding them again.
        let again = Prefs {
            shot_shortcut: false,
            shot_copy_to_clipboard: true,
        };
        save(&path, &again).unwrap();
        assert_eq!(load(&path), again);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("\"shot_shortcut\"").count(), 1);
        assert_eq!(text.matches("\"shot_copy_to_clipboard\"").count(), 1);
        assert_eq!(text.matches("\"presets\"").count(), 1);
        assert_eq!(text, merged(V1_FILE, &again));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_or_switch_only_file_is_rewritten_clean() {
        let prefs = Prefs {
            shot_shortcut: false,
            shot_copy_to_clipboard: false,
        };
        assert_eq!(merged("", &prefs), to_json(&prefs));
        assert_eq!(merged("not json", &prefs), to_json(&prefs));
        assert_eq!(merged("[1, 2]", &prefs), to_json(&prefs));
        assert_eq!(merged(&to_json(&Prefs::default()), &prefs), to_json(&prefs));
        assert_eq!(merged("{\"shot_shortcut\": true}", &prefs), to_json(&prefs));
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
