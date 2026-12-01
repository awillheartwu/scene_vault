use crate::models::version::VersionLabelSuggestion;

fn normalize_char(c: char) -> char {
    match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        '\u{3000}' => ' ',
        '—' | '–' => '-',
        '。' | '﹒' => '.',
        '﹕' => ':',
        '﹐' => ',',
        '﹙' => '(',
        '﹚' => ')',
        _ => c,
    }
}

fn edge(c: char) -> bool {
    c.is_whitespace() || matches!(c, ':' | ',' | '/' | '|' | '·' | '-')
}

pub fn strip_version_status(value: &str) -> String {
    let mut value: String = value.chars().map(normalize_char).collect();
    for status in [
        "未完结",
        "已完结",
        "连载中",
        "开发中",
        "已停更",
        "停止更新",
        "弃坑",
        "已放弃",
    ] {
        value = value.replace(status, "");
    }
    value
        .trim_matches(edge)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn extract_version_label(value: &str) -> String {
    let value = strip_version_status(value);
    for prefix in ["评价时最新版本", "最新版本"] {
        if let Some(rest) = value.strip_prefix(prefix) {
            return rest
                .trim_start_matches(|c: char| c == ':' || c.is_whitespace())
                .split(',')
                .next()
                .unwrap_or("")
                .trim_matches(edge)
                .to_owned();
        }
    }
    value
}

fn separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, ':' | '–' | '—' | '_' | '(' | ')' | '-')
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// Return the abbreviated section and the byte offset of its first digit.
fn section(value: &str) -> Option<(&'static str, usize)> {
    for (word, short) in [
        ("season", "s"),
        ("chapters", "ch"),
        ("chapter", "ch"),
        ("ch.", "ch"),
        ("episodes", "ep"),
        ("episode", "ep"),
        ("ep.", "ep"),
        ("updates", "up"),
        ("update", "up"),
        ("up.", "up"),
        ("parts", "p"),
        ("part", "p"),
        ("pt.", "p"),
        ("p.", "p"),
        ("ch", "ch"),
        ("ep", "ep"),
        ("up", "up"),
        ("s", "s"),
        ("p", "p"),
    ] {
        if let Some(rest) = value.strip_prefix(word) {
            let rest = rest.trim_start_matches(char::is_whitespace);
            if rest.starts_with(|c: char| c.is_ascii_digit()) {
                return Some((short, value.len() - rest.len()));
            }
        }
    }
    None
}

pub fn normalize_version_identity(value: &str) -> String {
    let value = extract_version_label(value).to_lowercase();
    let mut abbreviated = String::new();
    let mut offset = 0;
    while offset < value.len() {
        let rest = &value[offset..];
        let previous = value[..offset].chars().next_back();
        if previous.is_none_or(|c| !word_char(c)) {
            if let Some((short, digit_offset)) = section(rest) {
                abbreviated.push_str(short);
                offset += digit_offset;
                continue;
            }
        }
        let c = rest.chars().next().unwrap();
        if c == 'v'
            && previous.is_none_or(separator)
            && rest[1..].starts_with(|c: char| c.is_ascii_digit())
        {
            offset += 1;
            continue;
        }
        abbreviated.push(c);
        offset += c.len_utf8();
    }

    let mut result = String::new();
    let mut chars = abbreviated.chars().peekable();
    while let Some(c) = chars.next() {
        if separator(c) {
            while chars.peek().is_some_and(|c| separator(*c)) {
                chars.next();
            }
            let rest: String = chars.clone().collect();
            if result.ends_with(|c: char| c.is_ascii_digit())
                && (rest.starts_with(|c: char| c.is_ascii_digit()) || section(&rest).is_some())
            {
                result.push('|');
            }
        } else if c == 'v'
            && result.ends_with(|c: char| c.is_ascii_digit())
            && chars.peek().is_some_and(char::is_ascii_digit)
        {
            result.push('|');
        } else {
            result.push(c);
        }
    }
    result
}

fn trim_packaging(mut value: &str) -> &str {
    loop {
        value = value.trim_end_matches(|c: char| c.is_whitespace() || c == '-' || c == '_');
        if value.ends_with(']') {
            if let Some(start) = value.rfind('[') {
                value = &value[..start];
                continue;
            }
        }
        let lower = value.to_ascii_lowercase();
        let mut stripped = false;
        for tag in [
            "pc",
            "win",
            "win64",
            "win32",
            "windows",
            "linux",
            "mac",
            "market",
            "compressed",
            "repack",
            "steam",
            "itch",
        ] {
            if let Some(prefix) = lower.strip_suffix(tag) {
                if prefix.ends_with(|c: char| c.is_whitespace() || c == '-' || c == '_') {
                    value = &value[..prefix.len()];
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped {
            return value;
        }
    }
}

fn directory_candidate(value: &str) -> Option<String> {
    // Accept a leaf only, so a path cannot leak into a suggested label.
    if value.contains(['/', '\\']) {
        return None;
    }
    let value = strip_version_status(value);
    let value = trim_packaging(&value);
    // Scan the original string's offsets: Unicode case folding can change length.
    for (offset, c) in value.char_indices() {
        let previous = value[..offset].chars().next_back();
        if previous.is_some_and(|c| c.is_alphanumeric()) {
            continue;
        }
        let rest = &value[offset..];
        let folded = rest.to_lowercase();
        if section(&folded).is_some()
            || (c.eq_ignore_ascii_case(&'v') && rest[1..].starts_with(|c: char| c.is_ascii_digit()))
        {
            return Some(rest.trim_matches(|c: char| edge(c) || c == '_').to_owned());
        }
    }
    for (offset, c) in value.char_indices() {
        if !c.is_ascii_digit() {
            continue;
        }
        let previous = value[..offset].chars().next_back();
        if previous.is_some_and(|c| c.is_alphanumeric() || c == '.') {
            continue;
        }
        let rest = &value[offset..];
        let dotted = rest.find('.').is_some_and(|dot| {
            rest[..dot].chars().all(|c| c.is_ascii_digit())
                && rest[dot + 1..].starts_with(|c: char| c.is_ascii_digit())
        });
        if dotted || rest.chars().all(|c| c.is_ascii_digit()) {
            return Some(value[offset..].trim_matches(edge).to_owned());
        }
    }
    None
}

fn release_core(value: &str) -> &str {
    for suffix in ["public", "release", "demo", "beta", "alpha"] {
        if let Some(core) = value.strip_suffix(suffix) {
            if core.ends_with(|c: char| c.is_ascii_digit()) {
                return core;
            }
        }
    }
    value
}

fn identities_match(directory: &str, script: &str) -> bool {
    let directory = release_core(directory);
    let script = release_core(script);
    if directory == script {
        return true;
    }
    let core = directory.rsplit('|').next().unwrap_or(directory);
    core.starts_with(|c: char| c.is_ascii_digit()) && core == script
}

pub fn suggest_version_label(
    directory_name: Option<&str>,
    script_version: Option<&str>,
) -> VersionLabelSuggestion {
    let directory_candidate = directory_name.and_then(directory_candidate);
    let script_candidate = script_version
        .map(extract_version_label)
        .filter(|value| !normalize_version_identity(value).is_empty());
    let (suggested_label, source, confidence, conflict) =
        match (&directory_candidate, &script_candidate) {
            (Some(directory), Some(script)) => {
                let matches = identities_match(
                    &normalize_version_identity(directory),
                    &normalize_version_identity(script),
                );
                (
                    Some(directory.clone()),
                    Some("directory"),
                    if matches { "high" } else { "low" },
                    !matches,
                )
            }
            (Some(directory), None) => {
                (Some(directory.clone()), Some("directory"), "medium", false)
            }
            (None, Some(script)) => (
                Some(script.clone()),
                Some("script_version"),
                "medium",
                false,
            ),
            (None, None) => (None, None, "low", false),
        };
    VersionLabelSuggestion {
        suggested_label,
        label_source: source.map(str::to_owned),
        confidence: confidence.to_owned(),
        conflict,
        directory_candidate,
        script_candidate,
    }
}
