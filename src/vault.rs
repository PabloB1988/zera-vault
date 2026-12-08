use crate::model::WikiLink;
use regex::Regex;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn parse_wiki_links(regex: &Regex, content: &str) -> Vec<WikiLink> {
    regex
        .captures_iter(content)
        .filter_map(|cap| cap.get(1).map(|m| m.as_str()))
        .filter_map(|raw| {
            let (before_pipe, alias) = match raw.split_once('|') {
                Some((target, alias)) => (target, Some(alias)),
                None => (raw, None),
            };
            let target_name = before_pipe
                .split('#')
                .next()
                .unwrap_or(before_pipe)
                .trim()
                .to_string();
            if target_name.is_empty() {
                return None;
            }
            let label = alias
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(raw)
                .trim()
                .to_string();
            Some(WikiLink { target_name, label })
        })
        .collect()
}

pub fn parse_links(regex: &Regex, content: &str) -> Vec<String> {
    parse_wiki_links(regex, content)
        .into_iter()
        .map(|link| link.target_name)
        .collect()
}

pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((y + if m <= 2 { 1 } else { 0 }) as i32, m as u32, d as u32)
}

pub fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn today_ymd() -> (i32, u32, u32) {
    civil_from_days(now_seconds() / 86400)
}

pub fn timestamp_slug() -> String {
    let secs = now_seconds();
    let (y, m, d) = civil_from_days(secs / 86400);
    let sod = secs % 86400;
    format!(
        "{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        y,
        m,
        d,
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

pub fn sanitize_note_name(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.');
    if cleaned.is_empty() {
        "Nota".to_string()
    } else {
        cleaned.to_string()
    }
}

pub fn collect_markdown(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }

        let path = entry.path();
        if file_type.is_dir() {
            collect_markdown(&path, out);
        } else if file_type.is_file() && path.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push(path);
        }
    }
}

/// Extrae etiquetas tipo `#tag` del contenido de una nota.
pub fn extract_tags(content: &str) -> Vec<String> {
    let mut tags = Vec::new();
    for word in content.split_whitespace() {
        if let Some(raw) = word.strip_prefix('#') {
            let tag = raw.trim_matches(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'));
            if !tag.is_empty() {
                tags.push(tag.to_lowercase());
            }
        }
    }
    tags.sort();
    tags.dedup();
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_tags_ignores_headings_and_deduplicates() {
        let tags = extract_tags("# Título\n\n#Fe y #oracion, otra vez #fe.\n");
        assert_eq!(tags, vec!["fe".to_string(), "oracion".to_string()]);
    }
}
