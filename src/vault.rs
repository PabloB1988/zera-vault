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
            let (target_part, alias) = match raw.split_once('|') {
                Some((target, alias)) => (target, Some(alias)),
                None => (raw, None),
            };
            let (target, section) = match target_part.split_once('#') {
                Some((target, section)) => (target, Some(section.trim())),
                None => (target_part, None),
            };
            let target_name = target.trim().to_string();
            if target_name.is_empty() {
                return None;
            }
            let label = alias
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(raw)
                .trim()
                .to_string();
            let section = section
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            Some(WikiLink {
                target_name,
                label,
                section,
            })
        })
        .collect()
}

/// Reemplaza los enlaces `[[viejo]]` por `[[nuevo]]`, conservando alias y sección.
pub fn rename_wiki_links(
    regex: &Regex,
    content: &str,
    old_target: &str,
    new_target: &str,
) -> (String, usize) {
    let mut changed = 0usize;
    let updated = regex.replace_all(content, |caps: &regex::Captures| {
        let original = caps
            .get(0)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let Some(raw) = caps.get(1) else {
            return original;
        };
        let (target_part, alias) = match raw.as_str().split_once('|') {
            Some((target, alias)) => (target, Some(alias)),
            None => (raw.as_str(), None),
        };
        let (target, section) = match target_part.split_once('#') {
            Some((target, section)) => (target, Some(section.trim())),
            None => (target_part, None),
        };
        if target.trim() != old_target {
            return original;
        }
        changed += 1;
        let mut result = new_target.to_string();
        if let Some(section) = section.filter(|value| !value.is_empty()) {
            result.push('#');
            result.push_str(section);
        }
        if let Some(alias) = alias {
            result.push('|');
            result.push_str(alias);
        }
        format!("[[{}]]", result)
    });
    (updated.into_owned(), changed)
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

/// Devuelve el inicio (byte) y el texto del enlace incompleto `[[...` antes del cursor.
pub fn wiki_query_at(content: &str, cursor_char: usize) -> Option<(usize, String)> {
    let cursor_byte = content
        .char_indices()
        .nth(cursor_char)
        .map(|(index, _)| index)
        .unwrap_or(content.len());
    let prefix = &content[..cursor_byte];
    let start = prefix.rfind("[[")?;
    let after = &prefix[start + 2..];
    if after.contains("]]") || after.contains('\n') || after.contains('[') || after.contains(']') {
        return None;
    }
    let query = after
        .split(['|', '#'])
        .next()
        .unwrap_or(after)
        .trim()
        .to_string();
    Some((start, query))
}

/// Reemplaza el `[[consulta` por `[[nombre]]` y devuelve el contenido y el cursor nuevo.
pub fn replace_wiki_query(
    content: &str,
    start: usize,
    cursor_byte: usize,
    name: &str,
) -> (String, usize) {
    let mut end = cursor_byte;
    if content[end..].starts_with("]]") {
        end += 2;
    }
    let insertion = format!("[[{}]]", name);
    let mut updated = String::with_capacity(content.len() + insertion.len());
    updated.push_str(&content[..start]);
    updated.push_str(&insertion);
    updated.push_str(&content[end..]);
    let cursor = updated[..start + insertion.len()].chars().count();
    (updated, cursor)
}

/// Busca una palabra completa, sin distinguir mayúsculas.
pub fn contains_word(content: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let haystack = content.to_lowercase();
    let needle = needle.to_lowercase();
    let mut offset = 0;
    while let Some(found) = haystack[offset..].find(&needle) {
        let start = offset + found;
        let end = start + needle.len();
        let before_ok = haystack[..start]
            .chars()
            .next_back()
            .map(|c| !c.is_alphanumeric() && c != '_')
            .unwrap_or(true);
        let after_ok = haystack[end..]
            .chars()
            .next()
            .map(|c| !c.is_alphanumeric() && c != '_')
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        offset = end;
    }
    false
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

fn normalize_tag(raw: &str) -> Option<String> {
    let tag = raw
        .trim()
        .trim_start_matches('#')
        .trim_matches(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .to_lowercase();
    (!tag.is_empty()).then_some(tag)
}

/// Extrae etiquetas tipo `#tag` o de una línea `tags:` / `etiquetas:`.
pub fn extract_tags(content: &str) -> Vec<String> {
    let mut tags = Vec::new();
    for line in content.lines() {
        let lower = line.trim().to_lowercase();
        if lower.starts_with("tags:") || lower.starts_with("etiquetas:") {
            let rest = line
                .trim()
                .split_once(':')
                .map(|(_, value)| value)
                .unwrap_or("");
            for token in rest.split(|c: char| c == ',' || c.is_whitespace()) {
                if let Some(tag) = normalize_tag(token) {
                    tags.push(tag);
                }
            }
        }
    }
    for word in content.split_whitespace() {
        if let Some(raw) = word.strip_prefix('#')
            && let Some(tag) = normalize_tag(raw)
        {
            tags.push(tag);
        }
    }
    tags.sort();
    tags.dedup();
    tags
}

/// Reemplaza (o agrega) la línea de etiquetas de una nota.
pub fn apply_tags(content: &str, tags: &[String]) -> String {
    let cleaned: Vec<String> = tags.iter().filter_map(|tag| normalize_tag(tag)).collect();
    if has_frontmatter(content) {
        let value = cleaned
            .iter()
            .map(|tag| format!("#{tag}"))
            .collect::<Vec<_>>()
            .join(" ");
        return write_frontmatter(content, &[("tags", value)]);
    }
    let mut lines: Vec<String> = content
        .lines()
        .filter(|line| {
            let lower = line.trim().to_lowercase();
            !(lower.starts_with("tags:") || lower.starts_with("etiquetas:"))
        })
        .map(str::to_string)
        .collect();
    if !cleaned.is_empty() {
        let line = format!(
            "tags: {}",
            cleaned
                .iter()
                .map(|tag| format!("#{tag}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let at = if lines
            .first()
            .is_some_and(|line| line.trim_start().starts_with('#'))
        {
            1
        } else {
            0
        };
        lines.insert(at, line);
    }
    let mut result = lines.join("\n");
    if content.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Parsea etiquetas sugeridas por IA desde una línea `ETIQUETAS:`.
pub fn parse_ai_tags(text: &str) -> Vec<String> {
    for line in text.lines() {
        let lower = line.trim().to_lowercase();
        if lower.starts_with("etiquetas:") || lower.starts_with("tags:") {
            let rest = line
                .trim()
                .split_once(':')
                .map(|(_, value)| value)
                .unwrap_or("");
            let tags: Vec<String> = rest
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter_map(normalize_tag)
                .take(8)
                .collect();
            if !tags.is_empty() {
                return tags;
            }
        }
    }
    Vec::new()
}

/// Indica si el contenido comienza con un bloque de frontmatter YAML.
pub fn has_frontmatter(content: &str) -> bool {
    content.starts_with("---\n") || content.starts_with("---\r\n")
}

/// Parsea el frontmatter YAML de una nota.
/// Devuelve los campos y el contenido restante sin el bloque.
pub fn parse_frontmatter(content: &str) -> (Vec<(String, String)>, &str) {
    if !has_frontmatter(content) {
        return (Vec::new(), content);
    }
    let mut fields = Vec::new();
    let mut consumed = 0usize;
    for (index, line) in content.split_inclusive('\n').enumerate() {
        consumed += line.len();
        if index == 0 {
            continue;
        }
        let trimmed = line.trim();
        if trimmed == "---" {
            return (fields, &content[consumed..]);
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim().to_string();
            let value = value
                .trim()
                .trim_matches(|c: char| c == '"' || c == '\'')
                .to_string();
            if !key.is_empty() {
                fields.push((key, value));
            }
        }
    }
    (Vec::new(), content)
}

/// Agrega o actualiza campos del frontmatter YAML, conservando el cuerpo.
pub fn write_frontmatter(content: &str, updates: &[(&str, String)]) -> String {
    let (mut fields, body) = parse_frontmatter(content);
    for (key, value) in updates {
        if let Some(existing) = fields.iter_mut().find(|(k, _)| k == key) {
            existing.1 = value.clone();
        } else {
            fields.push((key.to_string(), value.clone()));
        }
    }
    if fields.is_empty() {
        return body.to_string();
    }
    let mut out = String::from("---\n");
    for (key, value) in fields {
        out.push_str(&format!("{}: {}\n", key, value));
    }
    out.push_str("---\n");
    out.push_str(body);
    out
}

/// Renderiza una plantilla reemplazando `{{variable}}` por los valores dados.
/// Las variables desconocidas se reemplazan por una cadena vacía.
pub fn render_template(template: &str, vars: &[(&str, String)]) -> String {
    let re = Regex::new(r"\{\{\s*(\w+)\s*\}\}").unwrap();
    re.replace_all(template, |caps: &regex::Captures| {
        let key = &caps[1];
        vars.iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.as_str())
            .unwrap_or("")
            .to_string()
    })
    .into_owned()
}

/// Parsea un título sugerido por IA desde una línea `TÍTULO:`.
pub fn parse_ai_title(text: &str) -> Option<String> {
    for line in text.lines() {
        let lower = line.trim().to_lowercase();
        if lower.starts_with("título:")
            || lower.starts_with("titulo:")
            || lower.starts_with("title:")
        {
            let rest = line
                .trim()
                .split_once(':')
                .map(|(_, value)| value)
                .unwrap_or("");
            let title: String = rest
                .trim()
                .trim_matches(|c: char| c == '#' || c == '"' || c == '\'' || c == '`')
                .trim()
                .chars()
                .take(80)
                .collect();
            if !title.is_empty() {
                return Some(title);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiki_query_detects_open_link_and_replaces_it() {
        let content = "Hola [[Fe";
        let (start, query) = wiki_query_at(content, content.chars().count()).unwrap();
        assert_eq!(start, 5);
        assert_eq!(query, "Fe");
        assert!(wiki_query_at("[[Fe]]", 6).is_none());

        let (updated, cursor) = replace_wiki_query("[[Fe]]", 0, 4, "Fe");
        assert_eq!(updated, "[[Fe]]");
        assert_eq!(cursor, 6);
    }

    #[test]
    fn contains_word_respects_boundaries() {
        assert!(contains_word("La fe mueve montañas", "fe"));
        assert!(contains_word("FE", "fe"));
        assert!(!contains_word("fiesta", "fe"));
        assert!(!contains_word("fe_extra", "fe"));
    }

    #[test]
    fn extract_tags_ignores_headings_and_deduplicates() {
        let tags = extract_tags("# Título\n\n#Fe y #oracion, otra vez #fe.\n");
        assert_eq!(tags, vec!["fe".to_string(), "oracion".to_string()]);
    }

    #[test]
    fn extract_tags_reads_tags_line() {
        let tags = extract_tags("# Predica\ntags: #fe, #Gracia #oracion\n");
        assert_eq!(
            tags,
            vec![
                "fe".to_string(),
                "gracia".to_string(),
                "oracion".to_string()
            ]
        );
    }

    #[test]
    fn apply_tags_replaces_existing_tags_line() {
        let content = "# Predica\n\ntags: #viejo\n\nCuerpo #fe\n";
        let updated = apply_tags(content, &["gracia".to_string(), "oracion".to_string()]);
        assert!(updated.starts_with("# Predica\ntags: #gracia #oracion\n"));
        assert!(updated.contains("Cuerpo #fe"));
        assert!(!updated.contains("#viejo"));
    }

    #[test]
    fn parse_ai_tags_and_title() {
        let text = "TÍTULO: La gracia que sostiene\nETIQUETAS: #Fe, #gracia #oración\n";
        assert_eq!(
            parse_ai_title(text).as_deref(),
            Some("La gracia que sostiene")
        );
        assert_eq!(
            parse_ai_tags(text),
            vec![
                "fe".to_string(),
                "gracia".to_string(),
                "oración".to_string()
            ]
        );
    }

    #[test]
    fn parse_and_write_frontmatter_preserves_body() {
        let content = "---\ntipo: predica\nfecha: 2026-12-09\n---\n\n# Predica\n\nCuerpo.\n";
        let (fields, body) = parse_frontmatter(content);
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].0, "tipo");
        assert_eq!(fields[1].1, "2026-12-09");
        assert!(body.starts_with("\n# Predica"));

        let updated = write_frontmatter(content, &[("tags", "#fe #gracia".to_string())]);
        assert!(updated.contains("tags: #fe #gracia\n"));
        assert!(updated.ends_with("Cuerpo.\n"));
    }

    #[test]
    fn render_template_replaces_known_and_removes_unknown_variables() {
        let template = "# {{titulo}}\n\nFecha: {{ fecha }} · Autor: {{autor}}\n";
        let rendered = render_template(
            template,
            &[
                ("titulo", "La gracia".to_string()),
                ("fecha", "2026-12-09".to_string()),
            ],
        );
        assert_eq!(rendered, "# La gracia\n\nFecha: 2026-12-09 · Autor: \n");
    }

    #[test]
    fn apply_tags_writes_into_frontmatter_when_present() {
        let content = "---\ntipo: predica\ntags: #viejo\n---\n\n# Nota\n";
        let updated = apply_tags(content, &["fe".to_string(), "gracia".to_string()]);
        assert!(updated.contains("tags: #fe #gracia\n"));
        assert!(!updated.contains("#viejo"));
        assert!(updated.ends_with("\n# Nota\n"));
    }

    #[test]
    fn rename_wiki_links_preserves_alias_and_section() {
        let regex = Regex::new(r"\[\[([^\]]+)\]\]").unwrap();
        let content = "Ver [[Fe]], [[Fe#punto]] y [[Fe|regalo]]; no [[Gracia]].";
        let (updated, count) = rename_wiki_links(&regex, content, "Fe", "Fe2");
        assert_eq!(count, 3);
        assert_eq!(
            updated,
            "Ver [[Fe2]], [[Fe2#punto]] y [[Fe2|regalo]]; no [[Gracia]]."
        );
    }

    #[test]
    fn parse_wiki_links_keeps_section() {
        let regex = Regex::new(r"\[\[([^\]]+)\]\]").unwrap();
        let links = parse_wiki_links(&regex, "[[Fe#punto|regalo]]");
        assert_eq!(links[0].target_name, "Fe");
        assert_eq!(links[0].section.as_deref(), Some("punto"));
        assert_eq!(links[0].label, "regalo");
    }
}
