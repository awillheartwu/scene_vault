const UNIX_ROOTS: &[&str] = &[
    "/home/",
    "/Users/",
    "/mnt/",
    "/var/",
    "/tmp/",
    "/Volumes/",
    "/opt/",
    "/etc/",
    "/root/",
    "/usr/",
    "/srv/",
    "/media/",
    "/run/",
];

fn warning(warnings: &mut Vec<String>, message: &str) {
    if !warnings.iter().any(|value| value == message) {
        warnings.push(message.into());
    }
}

fn hard_delimiter(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r'
            | '\t'
            | '"'
            | '\''
            | '`'
            | '<'
            | '>'
            | ')'
            | ']'
            | '}'
            | ','
            | ';'
            | '，'
            | '。'
            | '；'
            | '！'
            | '？'
            | '（'
            | '）'
            | '【'
            | '】'
    )
}

fn span_end(text: &str) -> usize {
    text.char_indices()
        .find(|(_, c)| c.is_whitespace() || hard_delimiter(*c))
        .map_or(text.len(), |(index, _)| index)
}

fn data_uri_end(text: &str) -> usize {
    text.char_indices()
        .find(|(_, c)| {
            c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '`' | '<' | '>' | ']' | '}')
        })
        .map_or(text.len(), |(index, _)| index)
}

fn looks_like_posix_abs_path(rest: &str) -> bool {
    if let Some(unc) = rest.strip_prefix("//") {
        return unc[..span_end(unc)]
            .split_once('/')
            .is_some_and(|(host, share)| {
                !host.is_empty() && !share.is_empty() && !share.starts_with('/')
            });
    }
    if UNIX_ROOTS.iter().any(|prefix| rest.starts_with(prefix)) {
        return true;
    }
    let Some(after_root) = rest.strip_prefix('/') else {
        return false;
    };
    let Some((first, tail)) = after_root.split_once('/') else {
        return false;
    };
    if first.is_empty()
        || first.len() > 32
        || !first.as_bytes()[0].is_ascii_alphabetic()
        || !first
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return false;
    }
    tail.chars()
        .next()
        .is_some_and(|c| !c.is_whitespace() && !hard_delimiter(c) && c != '/')
}

fn ends_with_scheme(prefix: &str) -> bool {
    let Some(before_colon) = prefix.strip_suffix(':') else {
        return false;
    };
    let scheme = before_colon
        .rsplit(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
        .next()
        .unwrap_or_default();
    scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
}

fn starts_new_path_or_uri(text: &str) -> bool {
    let bytes = text.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\'))
        || text.starts_with("\\\\")
        || looks_like_posix_abs_path(text)
        || text[..span_end(text)].contains("://")
}

fn path_span_end(rest: &str, sep: char) -> usize {
    let mut end = span_end(rest);
    while rest.as_bytes().get(end) == Some(&b' ') {
        let start = end + rest[end..].bytes().take_while(|b| *b == b' ').count();
        let mut limit = start;
        // Never cross into a separate path, URI, or score while extending a path.
        while limit < rest.len() {
            let tail = &rest[limit..];
            let c = tail.chars().next().expect("nonempty fragment");
            if hard_delimiter(c) {
                break;
            }
            if limit == start || rest.as_bytes()[limit - 1] == b' ' {
                let token = &tail[..span_end(tail)];
                let score = token.split_once('/').is_some_and(|(a, b)| {
                    !a.is_empty()
                        && !b.is_empty()
                        && a.bytes().all(|c| c.is_ascii_digit())
                        && b.bytes().all(|c| c.is_ascii_digit())
                });
                if starts_new_path_or_uri(tail) || score {
                    break;
                }
            }
            limit += c.len_utf8();
        }
        let fragment = &rest[start..limit];
        if let Some(index) = fragment.find(sep).filter(|index| start + index - end < 80) {
            let after_sep = start + index + sep.len_utf8();
            end = (after_sep + span_end(&rest[after_sep..])).min(limit);
            continue;
        }
        if rest[..end].contains(sep) {
            let mut token_start = start;
            // A filename may have up to two further space-separated words.
            for _ in 0..3 {
                let token_end = (token_start + span_end(&rest[token_start..])).min(limit);
                let token = &rest[token_start..token_end];
                if token.is_empty() || token.contains(':') || token.chars().any(hard_delimiter) {
                    break;
                }
                let filename = token.rsplit_once('.').is_some_and(|(stem, ext)| {
                    !stem.is_empty()
                        && (1..=6).contains(&ext.len())
                        && ext.bytes().all(|c| c.is_ascii_alphanumeric())
                });
                if filename {
                    end = token_end;
                    break;
                }
                if rest.as_bytes().get(token_end) != Some(&b' ') {
                    break;
                }
                token_start =
                    token_end + rest[token_end..].bytes().take_while(|b| *b == b' ').count();
                if token_start >= limit {
                    break;
                }
            }
        }
        break;
    }
    end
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
            cursor += data_uri_end(rest);
            warning(warnings, "已移除随记中的内嵌图片");
            continue;
        }
        let previous = filtered[..cursor].chars().next_back();
        let boundary = previous.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        let unix_boundary = boundary
            && !matches!(previous, Some('/' | '.' | '-' | '~'))
            && !(rest.starts_with("//") && ends_with_scheme(&filtered[..cursor]));
        let bytes = rest.as_bytes();
        let drive = boundary
            && bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\');
        let file_uri = boundary
            && rest
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"));
        let smb_uri = boundary
            && rest
                .get(..6)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("smb://"));
        let local = drive
            || file_uri
            || smb_uri
            || (unix_boundary && (rest.starts_with("\\\\") || looks_like_posix_abs_path(rest)));
        if local {
            output.push_str("[本地路径已脱敏]");
            let length = if previous.is_some_and(|c| matches!(c, '\'' | '"' | '`')) {
                rest.char_indices()
                    .find(|(_, c)| Some(*c) == previous || matches!(c, '\n' | '\r'))
                    .map_or(rest.len(), |(index, _)| index)
            } else {
                path_span_end(
                    rest,
                    if (drive && bytes[2] == b'\\') || rest.starts_with("\\\\") {
                        '\\'
                    } else {
                        '/'
                    },
                )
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
