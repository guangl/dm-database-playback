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
fn next_marker(sql: &str, cursor: &mut usize) -> Result<Option<(Range<usize>, Option<usize>)>> {
    let bytes = sql.as_bytes();
    while *cursor < bytes.len() {
        let start = *cursor;
        let rest = &bytes[start..];
        match rest[0] {
            b'q' | b'Q' if rest.get(1) == Some(&b'\'') && rest.len() >= 4 => {
                let end = match rest[2] {
                    b'[' => b']',
                    b'(' => b')',
                    b'{' => b'}',
                    b'<' => b'>',
                    other => other,
                };
                *cursor += rest[3..]
                    .windows(2)
                    .position(|p| p == [end, b'\''])
                    .map_or(rest.len(), |n| n + 5);
            }
            q @ (b'\'' | b'"') => *cursor += quoted_end(&sql[start..], q).unwrap_or(rest.len()),
            b'-' | b'/' if rest.starts_with(b"--") || rest.starts_with(b"/*") => {
                *cursor += comment_len(&sql[start..]).unwrap_or(rest.len());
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
pub(super) fn markers(sql: &str) -> Result<(Vec<Marker>, usize)> {
    let mut cursor = 0;
    let mut markers = Vec::new();
    let mut numbered = None;
    let mut required = 0;
    while let Some((range, ordinal)) = next_marker(sql, &mut cursor)? {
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
    sql = sql.trim_start();
    while let Some(len) = comment_len(sql) {
        sql = sql[len..].trim_start();
    }
    sql
}

pub(super) fn mode_prefix(sql: &str, auto_commit: Option<bool>, inferred: bool) -> &'static str {
    if auto_commit.is_none() && !inferred {
        return "";
    }
    // ROLLBACK can itself be logged with trx_id=0. Preserve the old
    // transaction until the rollback completes, including ROLLBACK TO.
    let mut sql = skip_trivia(sql);
    while let Some(rest) = sql.strip_prefix(';') {
        sql = skip_trivia(rest);
    }
    let (verb, rest) = sql.split_at(
        sql.find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(sql.len()),
    );
    if verb.eq_ignore_ascii_case("commit") || verb.eq_ignore_ascii_case("rollback") {
        let mut tail = skip_trivia(rest);
        if tail
            .get(..4)
            .is_some_and(|word| word.eq_ignore_ascii_case("work"))
        {
            tail = skip_trivia(&tail[4..]);
        }
        tail = skip_trivia(tail.strip_prefix(';').unwrap_or(tail));
        if !tail.is_empty() {
            return "";
        }
        return if verb.eq_ignore_ascii_case("commit") {
            "C:"
        } else {
            "R:"
        };
    }
    match auto_commit {
        Some(true) => "A:",
        Some(false) => "M:",
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_quotes_and_comments() {
        let sql = r#"select q'[it''s a ? :1]', Q'(? :2)', q'{?}', q'<?>', q'!? !', "?", '?:2' /* ? */ -- ?"#;
        assert!(markers(sql).unwrap().0.is_empty());
        for end in ["\n", "\r", "\r\n"] {
            let query = format!("-- ignored :1{end}select ? /* :2 */");
            let (markers, required) = markers(&query).unwrap();
            assert_eq!(required, 1);
            assert_eq!(&query[markers[0].range.clone()], "?");
        }
    }

    #[test]
    fn transaction_statements_preserve_the_existing_mode() {
        for end in ["\n", "\r", "\r\n"] {
            let rollback = format!("; -- trace{end}rollback work; -- done");
            assert_eq!(mode_prefix(&rollback, Some(true), false), "R:");
        }
        assert_eq!(mode_prefix("rollback to sv", Some(true), true), "");
        assert_eq!(mode_prefix("commit", None, false), "");
        assert_eq!(mode_prefix("commit /* ok */; ", None, true), "C:");
        assert_eq!(mode_prefix("select 1", None, true), "");
        assert_eq!(mode_prefix("select 1", Some(true), false), "A:");
        assert_eq!(mode_prefix("select 1", Some(false), false), "M:");
    }
}
