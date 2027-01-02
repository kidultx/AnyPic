//! Shared screenshot-shortcut validation and config text, without system registration.

use cpui::{Key, KeyCode, Shortcut};

// The base-layer punctuation supported by cpui-desktop 0.4.3.
const PUNCTUATION: &str = "`-=[]\\;',./";

pub(crate) fn default_shortcut() -> Shortcut {
    Shortcut::command('s').alt()
}

/// Applies the recorder policy and returns the exact key that config text can preserve.
pub(crate) fn normalize(mut shortcut: Shortcut) -> Result<Shortcut, String> {
    if shortcut.mods.cmd && !cfg!(target_vendor = "apple") {
        return Err("此平台不支持 Command 快捷键".to_owned());
    }
    let function_key = match shortcut.key {
        KeyCode::Char(key) => {
            let key = key.to_ascii_lowercase();
            if !(key.is_ascii_alphanumeric() || PUNCTUATION.contains(key)) {
                return Err("不支持此字符键，请使用字母、数字或支持的标点".to_owned());
            }
            shortcut.key = KeyCode::Char(key);
            false
        }
        KeyCode::Named(Key::Escape | Key::Tab) => {
            return Err("Esc / Tab 用于取消录入，不能用作截图快捷键".to_owned());
        }
        KeyCode::Named(
            Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12,
        ) => true,
        KeyCode::Named(
            Key::Backspace
            | Key::Delete
            | Key::Insert
            | Key::Left
            | Key::Right
            | Key::Up
            | Key::Down
            | Key::Home
            | Key::End
            | Key::Enter
            | Key::Space
            | Key::PageUp
            | Key::PageDown,
        ) => false,
        KeyCode::Named(_) => return Err("不支持此按键作为截图快捷键".to_owned()),
    };
    let mods = shortcut.mods;
    let has_modifier = mods.cmd || mods.ctrl || mods.alt;
    if !has_modifier && mods.shift {
        return Err("不支持仅含 Shift 的组合键，请加入 Command、Ctrl 或 Alt".to_owned());
    }
    if !has_modifier && !function_key {
        return Err("请加入 Command、Ctrl 或 Alt；F1–F12 可直接使用".to_owned());
    }
    let text = shortcut
        .to_text()
        .ok_or_else(|| "此快捷键无法保存为配置".to_owned())?;
    if Shortcut::parse(&text) != Some(shortcut) {
        return Err("此快捷键无法无损保存为配置".to_owned());
    }
    Ok(shortcut)
}

pub(crate) fn parse_config(text: &str) -> Option<Shortcut> {
    Shortcut::parse(text).and_then(|shortcut| normalize(shortcut).ok())
}

/// Uses CPUI's config spelling, never the platform-specific `Display` label.
pub(crate) fn to_config(shortcut: Shortcut) -> Result<String, String> {
    normalize(shortcut)?
        .to_text()
        .ok_or_else(|| "此快捷键无法保存为配置".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Mods;

    #[test]
    fn default_is_the_existing_mod_alt_s() {
        let shortcut = default_shortcut();
        assert_eq!(shortcut, Shortcut::command('s').alt());
        assert_eq!(shortcut.mods.cmd, cfg!(target_vendor = "apple"));
        assert_eq!(shortcut.mods.ctrl, !cfg!(target_vendor = "apple"));
        assert_eq!(normalize(shortcut), Ok(shortcut));
        assert_eq!(to_config(shortcut).unwrap(), "mod-alt-s");
        assert_eq!(parse_config("mod-alt-s"), Some(shortcut));
    }

    #[test]
    fn ascii_letters_and_digits_are_canonical_lowercase() {
        for key in ('a'..='z').chain('A'..='Z').chain('0'..='9') {
            // Construct the raw event directly: Shortcut::new already lowercases characters.
            let shortcut = Shortcut {
                key: KeyCode::Char(key),
                mods: Mods {
                    ctrl: true,
                    ..Mods::default()
                },
            };
            let normalized = normalize(shortcut).unwrap();
            assert_eq!(normalized.key, KeyCode::Char(key.to_ascii_lowercase()));
            assert_eq!(normalized.mods, shortcut.mods);
            assert_eq!(normalize(normalized), Ok(normalized));
            let text = to_config(shortcut).unwrap();
            assert_eq!(Some(text.clone()), normalized.to_text());
            assert_eq!(parse_config(&text), Some(normalized));
        }
    }

    #[test]
    fn every_supported_punctuation_key_round_trips() {
        for key in "`-=[]\\;',./".chars() {
            let shortcut = Shortcut::command(key).alt();
            let text = to_config(shortcut).unwrap();
            assert_eq!(text, format!("mod-alt-{key}"));
            assert_eq!(parse_config(&text), Some(shortcut), "{key:?}");
        }
        assert_eq!(to_config(Shortcut::command('-')).unwrap(), "mod--");
        assert_eq!(parse_config("mod--"), Some(Shortcut::command('-')));
    }

    #[test]
    fn supported_editing_keys_need_modifiers_and_use_named_config_text() {
        for (key, name) in [
            (Key::Backspace, "backspace"),
            (Key::Delete, "delete"),
            (Key::Insert, "insert"),
            (Key::Left, "left"),
            (Key::Right, "right"),
            (Key::Up, "up"),
            (Key::Down, "down"),
            (Key::Home, "home"),
            (Key::End, "end"),
            (Key::Enter, "enter"),
            (Key::Space, "space"),
            (Key::PageUp, "pageup"),
            (Key::PageDown, "pagedown"),
        ] {
            assert!(normalize(Shortcut::new(key)).is_err(), "{key:?}");
            assert!(normalize(Shortcut::new(key).shift()).is_err(), "{key:?}");
            let shortcut = Shortcut::command(key).shift();
            let text = to_config(shortcut).unwrap();
            assert_eq!(text, format!("mod-shift-{name}"));
            assert_eq!(parse_config(&text), Some(shortcut));
        }
    }

    #[test]
    fn all_twelve_function_keys_allow_bare_but_not_shift_only_bindings() {
        for (index, key) in [
            Key::F1,
            Key::F2,
            Key::F3,
            Key::F4,
            Key::F5,
            Key::F6,
            Key::F7,
            Key::F8,
            Key::F9,
            Key::F10,
            Key::F11,
            Key::F12,
        ]
        .into_iter()
        .enumerate()
        {
            let shortcut = Shortcut::new(key);
            let text = to_config(shortcut).unwrap();
            assert_eq!(text, format!("f{}", index + 1));
            assert_eq!(parse_config(&text), Some(shortcut));
            assert!(normalize(shortcut.shift()).is_err());
            assert!(to_config(shortcut.shift()).is_err());
            assert_eq!(
                parse_config(&to_config(shortcut.ctrl().shift()).unwrap()),
                Some(shortcut.ctrl().shift())
            );
        }
    }

    #[test]
    fn every_modifier_combination_obeys_the_same_policy() {
        for bits in 0_u8..16 {
            let mods = Mods {
                cmd: bits & 1 != 0,
                ctrl: bits & 2 != 0,
                alt: bits & 4 != 0,
                shift: bits & 8 != 0,
            };
            for key in [
                KeyCode::Char('s'),
                KeyCode::Char('7'),
                KeyCode::Char('`'),
                KeyCode::Named(Key::Space),
                KeyCode::Named(Key::F5),
            ] {
                let shortcut = Shortcut { mods, key };
                let available = cfg!(target_vendor = "apple") || !mods.cmd;
                let has_modifier = mods.cmd || mods.ctrl || mods.alt;
                let bare_function = key == KeyCode::Named(Key::F5) && !mods.shift;
                let accepted = available && (has_modifier || bare_function);
                assert_eq!(normalize(shortcut).is_ok(), accepted, "{shortcut:?}");
                assert_eq!(to_config(shortcut).is_ok(), accepted, "{shortcut:?}");
                if accepted {
                    assert_eq!(parse_config(&to_config(shortcut).unwrap()), Some(shortcut));
                }
            }
        }
    }

    #[test]
    fn unicode_whitespace_and_shifted_punctuation_are_unsupported() {
        for key in [
            'é', '界', '😀', ' ', '\t', '\n', '\0', '\u{7f}', '!', '@', '#', '$', '%', '^', '&',
            '*', '(', ')', '_', '+', '{', '}', '|', ':', '"', '<', '>', '?', '~',
        ] {
            let shortcut = Shortcut::command(key);
            assert!(normalize(shortcut).is_err(), "{key:?}");
            assert!(to_config(shortcut).is_err(), "{key:?}");
            assert_eq!(parse_config(&format!("mod-{key}")), None, "{key:?}");
        }
    }

    #[test]
    fn cancel_keys_and_pseudo_editing_actions_are_never_bindings() {
        for key in [
            Key::Escape,
            Key::Tab,
            Key::WordLeft,
            Key::WordRight,
            Key::SelectAll,
            Key::Copy,
            Key::Cut,
            Key::Undo,
            Key::Redo,
        ] {
            for shortcut in [
                Shortcut::new(key),
                Shortcut::new(key).ctrl(),
                Shortcut::command(key).alt().shift(),
            ] {
                assert!(normalize(shortcut).is_err(), "{shortcut:?}");
                assert!(to_config(shortcut).is_err(), "{shortcut:?}");
            }
        }
    }

    #[test]
    fn config_accepts_cpui_aliases_and_canonicalizes_their_spelling() {
        for (text, expected) in [
            (" MOD-ALT-S ", default_shortcut()),
            ("alt-mod-mod-S", default_shortcut()),
            ("Ctrl-Alt-S", Shortcut::new('s').ctrl().alt()),
            ("mod-return", Shortcut::command(Key::Enter)),
            ("ALT-PAGEUP", Shortcut::new(Key::PageUp).alt()),
            ("CTRL--", Shortcut::new('-').ctrl()),
            ("F12", Shortcut::new(Key::F12)),
        ] {
            assert_eq!(parse_config(text), Some(expected), "{text}");
            assert_eq!(to_config(expected).unwrap(), expected.to_text().unwrap());
        }
    }

    #[test]
    fn malformed_display_and_modifier_only_text_do_not_create_bindings() {
        for text in [
            "",
            " ",
            "mod",
            "cmd",
            "ctrl",
            "alt",
            "shift",
            "ctrl-alt",
            "ctrl-shift",
            "hyper-s",
            "Ctrl+Alt+S",
            "⌥⌘S",
            "s",
            "7",
            "-",
            "space",
            "enter",
            "shift-s",
            "shift-f5",
            "ctrl-escape",
            "mod-esc",
            "alt-tab",
            "f0",
            "f13",
            "ctrl-copy",
            "mod-selectall",
            "mod-wordleft",
        ] {
            assert_eq!(parse_config(text), None, "{text:?}");
        }
    }

    #[test]
    fn explicit_command_is_only_supported_on_apple() {
        let shortcut = Shortcut {
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
            key: KeyCode::Char('s'),
        };
        if cfg!(target_vendor = "apple") {
            assert_eq!(normalize(shortcut), Ok(shortcut));
            assert_eq!(parse_config("cmd-s"), Some(shortcut));
            assert_eq!(to_config(shortcut).unwrap(), "mod-s");
            assert_eq!(to_config(shortcut.ctrl()).unwrap(), "mod-ctrl-s");
        } else {
            assert!(normalize(shortcut).is_err());
            assert!(to_config(shortcut).is_err());
            assert_eq!(parse_config("cmd-s"), None);
            assert_eq!(parse_config("cmd-f5"), None);
            assert_eq!(parse_config("cmd-ctrl-s"), None);
        }
    }
}
