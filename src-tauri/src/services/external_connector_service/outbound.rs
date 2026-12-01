fn warning(warnings: &mut Vec<String>, message: &str) {
    if !warnings.iter().any(|value| value == message) {
        warnings.push(message.into());
    }
}

fn span_end(text: &str) -> usize {
    text.char_indices()
        .find(|(_, c)| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '<' | '>' | ']' | '}'))
        .map_or(text.len(), |(index, _)| index)
}

pub fn sanitize_outbound_notes(text: &str, warnings: &mut Vec<String>) -> Option<String> {
    let filtered: String = text
        .chars()
        .filter(|c| !matches!(*c as u32, 0..=8 | 11 | 12 | 14..=31 | 127))
        .collect();
    if filtered != text {
        warning(warnings, "已移除文本中的控制字符");
    }
    let mut output = String::new();
    let mut cursor = 0;
    while cursor < filtered.len() {
        let rest = &filtered[cursor..];
        if rest
            .get(..11)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:image/"))
        {
            output.push_str("[已移除内嵌图片]");
            cursor += span_end(rest);
            warning(warnings, "已移除随记中的内嵌图片");
            continue;
        }
        let previous = filtered[..cursor].chars().next_back();
        let boundary = previous.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        let unix_boundary = boundary && !matches!(previous, Some('/' | ':' | '.' | '-' | '~'));
        let bytes = rest.as_bytes();
        let drive = boundary
            && bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\');
        let file_uri = boundary
            && rest
                .get(..8)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:///"));
        let local = drive
            || file_uri
            || (unix_boundary
                && (rest.starts_with("\\\\")
                    || ["/home/", "/Users/", "/mnt/", "/var/", "/tmp/"]
                        .iter()
                        .any(|prefix| rest.starts_with(prefix))));
        if local {
            output.push_str("[本地路径已脱敏]");
            let length = if previous.is_some_and(|c| matches!(c, '\'' | '"' | '`')) {
                rest.char_indices()
                    .find(|(_, c)| Some(*c) == previous || matches!(c, '\n' | '\r'))
                    .map_or(rest.len(), |(index, _)| index)
            } else {
                span_end(rest)
            };
            cursor += length;
            warning(warnings, "已脱敏文本中的本地绝对路径");
            continue;
        }
        let c = rest.chars().next().expect("nonempty text");
        output.push(c);
        cursor += c.len_utf8();
    }
    if let Some((index, _)) = output.char_indices().nth(100_000) {
        output.truncate(index);
        warning(warnings, "文本超过 100000 字符，已截断");
    }
    if output.trim().is_empty() {
        None
    } else {
        Some(output)
    }
}

pub fn sanitize_directory_name(text: Option<&str>, warnings: &mut Vec<String>) -> Option<String> {
    let text = text?.trim();
    if text.is_empty()
        || matches!(text, "." | "..")
        || text.chars().count() > 255
        || text
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':') || c.is_control())
    {
        warning(warnings, "来源目录名不是有效的单层目录名，已省略");
        None
    } else {
        Some(text.into())
    }
}

pub(super) fn label(text: Option<&str>, warnings: &mut Vec<String>) -> Option<String> {
    let text = sanitize_outbound_notes(text?, warnings)?;
    let text = text.trim();
    let shortened: String = text.chars().take(160).collect();
    if shortened.len() < text.len() {
        warning(warnings, "版本或脚本标签超过 160 字符，已截断");
    }
    (!shortened.is_empty()).then_some(shortened)
}
