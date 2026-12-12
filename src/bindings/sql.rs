//! SQL scanning for placeholders and transaction statements.
use anyhow::{Context, Result, ensure};
use std::ops::Range;

pub(super) struct Marker {
    pub range: Range<usize>,
    pub index: usize,
}

pub(super) fn quoted_end(s: &str, quote: u8) -> Option<usize> {
    let mut pos = 1;
    while let Some(n) = s.as_bytes()[pos..].iter().position(|&c| c == quote) {
        pos += n + 1;
        if s.as_bytes().get(pos) != Some(&quote) {
            return Some(pos);
        }
        pos += 1;
    }
    None
}

fn comment_len(sql: &str) -> Option<usize> {
    if sql.starts_with("--") {
        return Some(sql.find(['\r', '\n']).unwrap_or(sql.len()));
    }
    sql.strip_prefix("/*")?.find("*/").map(|n| n + 4)
}

/// Skip quoted SQL and comments. Return the byte range and optional zero-based ordinal.
fn next_marker(
    sql: &str,
    cursor: &mut usize,
    comment_crs: &mut Vec<usize>,
) -> Result<Option<(Range<usize>, Option<usize>)>> {
    let bytes = sql.as_bytes();
    while *cursor < bytes.len() {
        let start = *cursor;
        let rest = &bytes[start..];
        match rest[0] {
            b'q' | b'Q' if rest.get(1) == Some(&b'\'') && rest.len() >= 4 => {
                let quoted = &sql[start + 2..];
                let delimiter = quoted.chars().next().unwrap();
                let end = match delimiter {
                    '[' => ']',
                    '(' => ')',
                    '{' => '}',
                    '<' => '>',
                    other => other,
                };
                let body = &quoted[delimiter.len_utf8()..];
                *cursor = body
                    .split_once(&format!("{end}'"))
                    .map_or(bytes.len(), |(_, tail)| bytes.len() - tail.len());
            }
            q @ (b'\'' | b'"') => *cursor += quoted_end(&sql[start..], q).unwrap_or(rest.len()),
            b'-' | b'/' if rest.starts_with(b"--") || rest.starts_with(b"/*") => {
                *cursor += comment_len(&sql[start..]).unwrap_or(rest.len());
                if rest.starts_with(b"--")
                    && bytes.get(*cursor) == Some(&b'\r')
                    && bytes.get(*cursor + 1) != Some(&b'\n')
                {
                    comment_crs.push(*cursor);
                }
            }
            b'?' => {
                *cursor += 1;
                return Ok(Some((start..*cursor, None)));
            }
            b':' if rest.get(1).is_some_and(u8::is_ascii_digit) => {
                *cursor += 1 + rest[1..].iter().take_while(|c| c.is_ascii_digit()).count();
                let ordinal = sql[start + 1..*cursor]
                    .parse::<usize>()?
                    .checked_sub(1)
                    .context("invalid :0 placeholder")?;
                return Ok(Some((start..*cursor, Some(ordinal))));
            }
            _ => *cursor += 1,
        }
    }
    Ok(None)
}

/// Numbered slots may be repeated or out of order. The highest ordinal
/// determines the required parameter count, not the number of occurrences.
fn markers(sql: &str, comment_crs: &mut Vec<usize>) -> Result<(Vec<Marker>, usize)> {
    let mut cursor = 0;
    let mut markers = Vec::new();
    let mut numbered = None;
    let mut required = 0;
    while let Some((range, ordinal)) = next_marker(sql, &mut cursor, comment_crs)? {
        let colon = ordinal.is_some();
        ensure!(
            numbered
                .replace(colon)
                .is_none_or(|previous| previous == colon),
            "mixed placeholder styles"
        );
        let index = ordinal.unwrap_or(markers.len());
        required = required.max(index + 1);
        markers.push(Marker { range, index });
    }
    Ok((markers, required))
}

fn skip_trivia(mut sql: &str) -> &str {
    sql = sql.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    while let Some(len) = comment_len(sql) {
        sql = sql[len..].trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    }
    sql
}

fn skip_separators(mut sql: &str) -> &str {
    sql = skip_trivia(sql);
    while let Some(rest) = sql.strip_prefix(';') {
        sql = skip_trivia(rest);
    }
    sql
}

fn keyword(sql: &str) -> (&str, &str) {
    let end = sql
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '#')))
        .unwrap_or(sql.len());
    sql.split_at(end)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Control {
    Statement,
    Commit,
    Rollback,
    Savepoint,
    Preserve,
}

impl Control {
    fn classify(sql: &str) -> Self {
        let (verb, rest) = keyword(skip_separators(sql));
        if verb.eq_ignore_ascii_case("savepoint") {
            return Self::Savepoint;
        }
        if verb.eq_ignore_ascii_case("release") {
            return Self::Preserve;
        }
        let control = if verb.eq_ignore_ascii_case("commit") {
            Self::Commit
        } else if verb.eq_ignore_ascii_case("rollback") {
            Self::Rollback
        } else {
            return Self::Statement;
        };
        let tail = skip_trivia(rest);
        let (word, rest) = keyword(tail);
        let tail = if word.eq_ignore_ascii_case("work") {
            rest
        } else {
            tail
        };
        if skip_separators(tail).is_empty() {
            control
        } else {
            // ROLLBACK TO and other extended forms must reach the driver intact.
            Self::Preserve
        }
    }
}

pub(super) struct Template {
    pub sql: String,
    pub markers: Vec<Marker>,
    pub required: usize,
    pub control: Control,
}

impl Template {
    pub fn parse(mut sql: String) -> Result<Self> {
        // NUL is legal in bound binary data but cannot cross a C SQL API.
        ensure!(!sql.contains('\0'), "SQL contains a NUL byte");
        let mut comment_crs = Vec::new();
        let (markers, required) = markers(&sql, &mut comment_crs)?;
        // Some drivers only end line comments at LF. Keep literals and marker offsets intact.
        for pos in comment_crs {
            sql.replace_range(pos..pos + 1, "\n");
        }
        Ok(Self {
            control: Control::classify(&sql),
            sql,
            markers,
            required,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transaction_controls_require_complete_keywords() {
        for (sql, expected) in [
            (
                "; -- trace\r; /* c */ RollBack WORK ; ; -- ok",
                Control::Rollback,
            ),
            ("COMMIT /* end */ work;", Control::Commit),
            ("ROLLBACK WORK TO SAVEPOINT x", Control::Preserve),
            ("ROLLBACK; SELECT 1", Control::Preserve),
            ("commit_foo", Control::Statement),
            ("rollback2", Control::Statement),
            ("SAVEPOINT foo", Control::Savepoint),
            ("release savepoint foo", Control::Preserve),
        ] {
            assert_eq!(Control::classify(sql), expected, "{sql}");
        }
    }

    #[test]
    fn ignores_markers_in_comments_and_quoted_text() {
        let sql = "select q'界? :2界', q'[it''s a ? :1]', \"?\", ':8' /* :3 */ -- ?\r, :1, :1";
        let template = Template::parse(sql.into()).unwrap();
        assert_eq!(template.required, 1);
        assert_eq!(template.markers.len(), 2);
        for sql in ["select :0", "select :1, ?"] {
            assert!(Template::parse(sql.into()).is_err());
        }
    }

    #[test]
    fn supports_alternate_quote_delimiters_and_line_endings() {
        let sql = r#"select q'[it''s a ? :1]', Q'(? :2)', q'{?}', q'<?>', q'!? !', "?", '?:2' /* ? */ -- ?"#;
        assert!(markers(sql, &mut Vec::new()).unwrap().0.is_empty());
        for end in ["\n", "\r", "\r\n"] {
            let query = format!("-- ignored :1{end}select ? /* :2 */");
            let (markers, required) = markers(&query, &mut Vec::new()).unwrap();
            assert_eq!(required, 1);
            assert_eq!(&query[markers[0].range.clone()], "?");
            let rollback = format!("; -- trace{end}rollback work; -- done");
            assert_eq!(Control::classify(&rollback), Control::Rollback);
        }
    }
}
