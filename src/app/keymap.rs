use slint::platform::Key;

/// Converts a Slint KeyEvent payload into a canonical Rime key name.
pub fn format_rime_key(
    text: &str,
    control: bool,
    shift: bool,
    alt: bool,
    meta: bool,
) -> Option<String> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }

    let modifier_chars = [
        char::from(Key::Shift),
        char::from(Key::ShiftR),
        char::from(Key::Control),
        char::from(Key::ControlR),
        char::from(Key::Alt),
        char::from(Key::AltGr),
        char::from(Key::Meta),
        char::from(Key::MetaR),
        char::from(Key::CapsLock),
    ];
    if modifier_chars.contains(&ch) {
        return None;
    }

    let mut effective_shift = shift;
    let key_name: String = if ch == char::from(Key::Backtab) {
        effective_shift = true;
        "Tab".to_string()
    } else if ch == char::from(Key::Backspace) {
        "BackSpace".to_string()
    } else if ch == char::from(Key::Tab) {
        "Tab".to_string()
    } else if ch == char::from(Key::Return) {
        "Return".to_string()
    } else if ch == char::from(Key::Escape) {
        "Escape".to_string()
    } else if ch == char::from(Key::Delete) {
        "Delete".to_string()
    } else if ch == char::from(Key::Space) {
        "space".to_string()
    } else if ch == char::from(Key::UpArrow) {
        "Up".to_string()
    } else if ch == char::from(Key::DownArrow) {
        "Down".to_string()
    } else if ch == char::from(Key::LeftArrow) {
        "Left".to_string()
    } else if ch == char::from(Key::RightArrow) {
        "Right".to_string()
    } else if ch == char::from(Key::PageUp) {
        "Page_Up".to_string()
    } else if ch == char::from(Key::PageDown) {
        "Page_Down".to_string()
    } else if ch == char::from(Key::Home) {
        "Home".to_string()
    } else if ch == char::from(Key::End) {
        "End".to_string()
    } else if ch == char::from(Key::Insert) {
        "Insert".to_string()
    } else if ch == char::from(Key::F1) {
        "F1".to_string()
    } else if ch == char::from(Key::F2) {
        "F2".to_string()
    } else if ch == char::from(Key::F3) {
        "F3".to_string()
    } else if ch == char::from(Key::F4) {
        "F4".to_string()
    } else if ch == char::from(Key::F5) {
        "F5".to_string()
    } else if ch == char::from(Key::F6) {
        "F6".to_string()
    } else if ch == char::from(Key::F7) {
        "F7".to_string()
    } else if ch == char::from(Key::F8) {
        "F8".to_string()
    } else if ch == char::from(Key::F9) {
        "F9".to_string()
    } else if ch == char::from(Key::F10) {
        "F10".to_string()
    } else if ch == char::from(Key::F11) {
        "F11".to_string()
    } else if ch == char::from(Key::F12) {
        "F12".to_string()
    } else {
        match ch {
            'a'..='z' => ch.to_string(),
            'A'..='Z' => {
                if control || alt || meta || effective_shift {
                    ch.to_ascii_lowercase().to_string()
                } else {
                    ch.to_string()
                }
            }
            '0'..='9' => ch.to_string(),
            '-' => "minus".to_string(),
            '=' => "equal".to_string(),
            ',' => "comma".to_string(),
            '.' => "period".to_string(),
            '/' => "slash".to_string(),
            '\\' => "backslash".to_string(),
            ';' => "semicolon".to_string(),
            '\'' => "apostrophe".to_string(),
            '[' => "bracketleft".to_string(),
            ']' => "bracketright".to_string(),
            '`' => "grave".to_string(),
            '!' => "exclam".to_string(),
            '@' => "at".to_string(),
            '#' => "numbersign".to_string(),
            '$' => "dollar".to_string(),
            '%' => "percent".to_string(),
            '^' => "asciicircum".to_string(),
            '&' => "ampersand".to_string(),
            '*' => "asterisk".to_string(),
            '(' => "parenleft".to_string(),
            ')' => "parenright".to_string(),
            '_' => "underscore".to_string(),
            '+' => "plus".to_string(),
            '<' => "less".to_string(),
            '>' => "greater".to_string(),
            '?' => "question".to_string(),
            ':' => "colon".to_string(),
            '"' => "quotedbl".to_string(),
            '{' => "braceleft".to_string(),
            '}' => "braceright".to_string(),
            '|' => "bar".to_string(),
            '~' => "asciitilde".to_string(),
            _ => return None,
        }
    };

    let mut parts = Vec::new();
    if control {
        parts.push("Control");
    }
    if effective_shift {
        parts.push("Shift");
    }
    if alt {
        parts.push("Alt");
    }
    if meta {
        parts.push("Super");
    }
    parts.push(&key_name);
    Some(parts.join("+"))
}

#[cfg(test)]
mod key_capture_tests {
    use super::*;

    #[test]
    fn maps_modifiers_and_special_keys_to_rime_names() {
        assert_eq!(
            format_rime_key("n", true, false, false, false).as_deref(),
            Some("Control+n")
        );
        assert_eq!(
            format_rime_key("-", false, false, false, false).as_deref(),
            Some("minus")
        );
        assert_eq!(
            format_rime_key(
                &char::from(Key::PageDown).to_string(),
                false,
                false,
                false,
                false
            )
            .as_deref(),
            Some("Page_Down")
        );
        assert_eq!(
            format_rime_key(
                &char::from(Key::Control).to_string(),
                true,
                false,
                false,
                false
            ),
            None
        );
    }
}
