//! Correlate sqllog2db PARAMS records and build positional driver requests.
use crate::config::{Interface, OmittedLob};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{collections::HashMap, fmt::Write, ops::Range, rc::Rc};

#[derive(Deserialize)]
pub struct Record {
    pub sql: Option<String>,
    pub tag: Option<serde_json::Value>,
    #[serde(flatten)]
    key: BindingKey,
}

#[derive(Deserialize, Hash, PartialEq, Eq)]
struct BindingKey {
    scope: Option<String>,
    ep: Option<String>,
    sess_id: Option<String>,
    trx_id: Option<String>,
    statement: Option<String>,
}

impl Record {
    pub fn statement(&self) -> Option<&str> {
        self.key.statement.as_deref()
    }

    pub fn trx_id(&self) -> Option<&str> {
        self.key.trx_id.as_deref()
    }

    pub fn session(&self) -> crate::source::SourceSession {
        crate::source::SourceSession {
            scope: self.key.scope.clone(),
            ep: self.key.ep.clone(),
            sess_id: self.key.sess_id.clone(),
        }
    }
}

impl BindingKey {
    fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("sess_id", &self.sess_id),
            ("trx_id", &self.trx_id),
            ("statement", &self.statement),
        ] {
            ensure!(
                value.as_deref().is_some_and(|s| !s.trim().is_empty()),
                "binding key needs {name}"
            );
        }
        Ok(())
    }
}

struct Parameter {
    frame: String,
    cast: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for &byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 15)] as char);
    }
    out
}

fn quoted_end(s: &str, quote: u8) -> Option<usize> {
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

// Compute the exact fixed-point width without passing through floating point.
fn decimal_size(value: &str) -> Option<(i64, i64)> {
    let unsigned = value.strip_prefix(['+', '-']).unwrap_or(value);
    let (digits, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((digits, exponent)) => (digits, exponent.parse::<i32>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let scale = (fraction.len() as i64 - i64::from(exponent)).max(0);
    let significant = digits
        .bytes()
        .filter(|&b| b != b'.')
        .skip_while(|&b| b == b'0')
        .count();
    let int_digits = (significant as i64 - fraction.len() as i64 + i64::from(exponent)).max(0);
    let precision = (int_digits + scale).max(1);
    (precision <= 38).then_some((precision, scale))
}

fn parameter(kind: &str, value: &str, quoted: bool) -> Result<Parameter> {
    let kind = kind.to_ascii_uppercase();
    let null = !quoted && (value.is_empty() || value.eq_ignore_ascii_case("NULL"));
    let binary = matches!(kind.as_str(), "BINARY" | "VARBINARY" | "BLOB" | "IMAGE");
    let cast = match kind.as_str() {
        "CHAR" | "VARCHAR" | "VARCHAR2" | "NCHAR" | "NVARCHAR" | "NVARCHAR2" | "TEXT" | "CLOB"
        | "NCLOB" | "NULL" => None,
        _ if binary => None,
        "INT" | "INTEGER" | "BIGINT" | "SMALLINT" | "TINYINT" | "BIT" | "REAL" | "FLOAT"
        | "DOUBLE" | "DATE" | "TIME" | "TIMESTAMP" | "DATETIME" => Some(kind),
        "DEC" | "DECIMAL" | "NUMERIC" | "NUMBER" if !null => {
            let (precision, scale) =
                decimal_size(value).context("invalid or unrepresentable decimal parameter")?;
            Some(format!("DECIMAL({precision},{scale})"))
        }
        "DEC" | "DECIMAL" | "NUMERIC" | "NUMBER" => Some("DECIMAL".into()),
        _ => bail!("unsupported PARAMS type {kind}"),
    };
    let frame = if binary && value.is_empty() && !quoted {
        bail!("binary payload omitted from log");
    } else if null {
        "N".into()
    } else if binary {
        let data = value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
            .context("expected hexadecimal binary parameter")?;
        ensure!(
            data.len() % 2 == 0 && data.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid binary parameter"
        );
        format!("B{data}")
    } else {
        format!("S{}", hex(value.as_bytes()))
    };
    Ok(Parameter { frame, cast })
}

#[derive(Debug)]
pub struct OmittedValues(pub Vec<(usize, String)>);
impl std::fmt::Display for OmittedValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LOB data omitted from log at {:?}", self.0)
    }
}
impl std::error::Error for OmittedValues {}

// Some trace producers include literal, unescaped quotes inside a text value.
fn quoted_parameter(text: &str) -> Result<(String, &str)> {
    let boundary = |end: usize| {
        let Some(tail) = text[end..].trim_start().strip_prefix(')') else {
            return false;
        };
        let tail = tail.trim_start();
        if tail.is_empty() {
            return true;
        }
        let Some((seq, _)) = tail
            .strip_prefix(',')
            .and_then(|s| s.trim_start().strip_prefix('('))
            .and_then(|s| s.split_once(','))
        else {
            return false;
        };
        seq.trim().parse::<usize>().is_ok()
    };
    if let Some(end) = quoted_end(text, b'\'')
        && boundary(end)
    {
        return Ok((
            text[1..end - 1].replace("''", "'"),
            text[end..].trim_start(),
        ));
    }
    let end = text[1..]
        .match_indices('\'')
        .map(|(offset, _)| offset + 2)
        .find(|&end| boundary(end))
        .context("unterminated PARAMS string or invalid entry boundary")?;
    ensure!(
        !text[1..end - 1]
            .match_indices(')')
            .any(|(i, _)| boundary(i + 1)),
        "ambiguous PARAMS text crossing an entry boundary"
    );
    Ok((text[1..end - 1].to_owned(), text[end..].trim_start()))
}

#[derive(Debug)]
pub struct UnavailableGroups(pub Vec<(usize, u64)>);
impl std::fmt::Display for UnavailableGroups {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unavailable PARAMS for groups and input rows {:?}",
            self.0
        )
    }
}
impl std::error::Error for UnavailableGroups {}

fn parse(sql: &str, policy: OmittedLob) -> Result<(Vec<Parameter>, usize)> {
    let (header, body) = sql.split_once("={").context("invalid PARAMS header")?;
    ensure!(
        header.split_whitespace().collect::<String>() == "PARAMS(SEQNO,TYPE,DATA)",
        "invalid PARAMS fields"
    );
    let mut body = body
        .strip_suffix('}')
        .context("unterminated PARAMS")?
        .trim();
    let mut entries = Vec::new();
    let mut omitted = Vec::new();
    while !body.is_empty() {
        let (seq, rest) = body
            .strip_prefix('(')
            .and_then(|s| s.split_once(','))
            .context("invalid PARAMS sequence")?;
        let seq: usize = seq.trim().parse().context("invalid SEQNO")?;
        let (kind, rest) = rest.split_once(',').context("missing PARAMS type")?;
        let rest = rest.trim_start();
        let quoted = rest.starts_with('\'');
        let (value, rest) = if quoted {
            quoted_parameter(rest)?
        } else {
            let end = rest.find(')').context("unterminated PARAMS entry")?;
            (rest[..end].trim().to_owned(), &rest[end..])
        };
        let kind = kind.trim().to_ascii_uppercase();
        if !quoted
            && value.is_empty()
            && matches!(kind.as_str(), "BLOB" | "IMAGE" | "CLOB" | "NCLOB" | "TEXT")
        {
            let binary = matches!(kind.as_str(), "BLOB" | "IMAGE");
            entries.push((
                seq,
                Parameter {
                    frame: if binary { "B" } else { "S" }.to_owned(),
                    cast: None,
                },
            ));
            omitted.push((seq, kind));
        } else {
            entries.push((seq, parameter(&kind, &value, quoted)?));
        }
        body = rest
            .strip_prefix(')')
            .context("invalid PARAMS entry")?
            .trim();
        if body.is_empty() {
            break;
        }
        body = body
            .strip_prefix(',')
            .context("missing PARAMS separator")?
            .trim_start();
        ensure!(!body.is_empty(), "trailing PARAMS separator");
    }

    entries.sort_unstable_by_key(|(seq, _)| *seq);
    ensure!(
        entries
            .iter()
            .enumerate()
            .all(|(index, (seq, _))| index == *seq),
        "duplicate or missing SEQNO"
    );
    if policy == OmittedLob::Error && !omitted.is_empty() {
        return Err(OmittedValues(omitted).into());
    }
    Ok((entries.into_iter().map(|(_, p)| p).collect(), omitted.len()))
}

/// Skip quoted SQL and comments. Return the byte range and optional zero-based ordinal.
fn next_marker(
    sql: &str,
    cursor: &mut usize,
    comment_crs: &mut Vec<usize>,
) -> Result<Option<(std::ops::Range<usize>, Option<usize>)>> {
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
            b'-' if rest.starts_with(b"--") => {
                *cursor += rest
                    .iter()
                    .position(|&c| c == b'\n' || c == b'\r')
                    .unwrap_or(rest.len());
                if bytes.get(*cursor) == Some(&b'\r') && bytes.get(*cursor + 1) != Some(&b'\n') {
                    comment_crs.push(*cursor);
                }
            }
            b'/' if rest.starts_with(b"/*") => {
                *cursor += sql[start + 2..].find("*/").map_or(rest.len(), |n| n + 4)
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

type ParameterGroup = Result<Rc<[Parameter]>, u64>;

#[derive(Default)]
struct ParameterSets {
    pending: Vec<ParameterGroup>,
    last: Option<ParameterGroup>,
}

impl ParameterSets {
    fn for_execution(&mut self) -> Vec<ParameterGroup> {
        if let Some(last) = self.pending.last() {
            self.last = Some(last.clone());
            std::mem::take(&mut self.pending)
        } else {
            self.last.iter().cloned().collect()
        }
    }
}

pub struct Execution {
    sql: String,
    markers: Vec<(Range<usize>, usize)>,
    interface: Interface,
    groups: Vec<Rc<[Parameter]>>,
}

fn skip_trivia(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if let Some(comment) = sql.strip_prefix("--") {
            sql = comment
                .split_once(['\r', '\n'])
                .map_or("", |(_, rest)| rest);
        } else if let Some((_, rest)) = sql
            .strip_prefix("/*")
            .and_then(|comment| comment.split_once("*/"))
        {
            sql = rest;
        } else {
            return sql;
        }
    }
}

fn transaction_verb(input: &str) -> Option<(&str, &str)> {
    let mut sql = skip_trivia(input);
    while let Some(rest) = sql.strip_prefix(';') {
        sql = skip_trivia(rest);
    }
    let (verb, rest) = sql.split_at(
        sql.find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(sql.len()),
    );
    (verb.eq_ignore_ascii_case("commit") || verb.eq_ignore_ascii_case("rollback"))
        .then_some((verb, rest))
}

impl Execution {
    pub fn mode_prefix(&self, auto_commit: Option<bool>, inferred: bool) -> &'static str {
        if auto_commit.is_none() && !inferred {
            return "";
        }
        // ROLLBACK can itself be logged with trx_id=0. Preserve the old
        // transaction until the rollback completes, including ROLLBACK TO.
        if let Some((verb, rest)) = transaction_verb(&self.sql) {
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

    // Render one request at a time: a large batch retains a single SQL template.
    pub fn frames(&self) -> impl ExactSizeIterator<Item = String> + '_ {
        self.groups.iter().map(|params| {
            if self.markers.is_empty() {
                return hex(self.sql.as_bytes());
            }
            let mut query = String::new();
            let mut arguments = String::new();
            let mut start = 0;
            for (position, (range, index)) in self.markers.iter().enumerate() {
                let p = &params[*index];
                query.push_str(&self.sql[start..range.start]);
                start = range.end;
                if p.cast.is_some() {
                    query.push_str("CAST(");
                }
                if self.interface == Interface::Csharp {
                    write!(query, ":p{}", position + 1).unwrap();
                } else {
                    query.push('?');
                }
                if let Some(kind) = &p.cast {
                    write!(query, " AS {kind})").unwrap();
                }
                arguments.push('\t');
                arguments.push_str(&p.frame);
            }
            query.push_str(&self.sql[start..]);
            hex(query.as_bytes()) + &arguments
        })
    }
}

#[derive(Default)]
// Index by file/EP/session/statement, then by transaction. Auto-commit
// completion rows can carry 0 after PARAMS used the internal transaction ID.
pub struct Bindings {
    statements: HashMap<BindingKey, HashMap<String, ParameterSets>>,
    omitted_lob: OmittedLob,
    pub empty_lob_values: usize,
}

impl Bindings {
    pub fn new(omitted_lob: OmittedLob) -> Self {
        Self {
            omitted_lob,
            ..Self::default()
        }
    }
    pub fn execution(
        &mut self,
        row: Record,
        interface: Interface,
        input_row: u64,
    ) -> Result<Option<Execution>> {
        let mut sql = row
            .sql
            .filter(|s| !s.is_empty())
            .context("invalid or null SQL")?;
        // Some drivers execute transaction SQL verbatim and only recognize LF
        // as a comment terminator. Keep the original verb and any savepoint.
        let transaction = transaction_verb(&sql);
        if let Some((verb, rest)) = transaction {
            let start = sql.len() - verb.len() - rest.len();
            if sql[..start].contains(['\r', '\u{feff}']) {
                sql.drain(..start);
            }
        }
        let mut key = row.key;
        // Validate the tag here so a malformed PARAMS row still occupies its
        // batch slot instead of letting the next execution reuse older values.
        let tag = row
            .tag
            .as_ref()
            .map_or(Ok(""), |v| v.as_str().context("expected a string tag"));
        if matches!(tag, Ok("") | Err(_)) && sql.trim_start().starts_with("PARAMS(") {
            key.validate()?;
            let trx = key.trx_id.take().unwrap();
            let params = self
                .statements
                .entry(key)
                .or_default()
                .entry(trx)
                .or_default();
            match tag.and_then(|_| parse(sql.trim(), self.omitted_lob)) {
                Ok((group, omitted)) => {
                    self.empty_lob_values += omitted;
                    params.pending.push(Ok(group.into()));
                }
                Err(e) => {
                    params.pending.push(Err(input_row));
                    return Err(e);
                }
            }
            return Ok(None);
        }
        let mut cursor = 0;
        let mut comment_crs = Vec::new();
        let mut markers = Vec::new();
        let mut numbered = None;
        let mut required = 0;
        while let Some((range, ordinal)) = next_marker(&sql, &mut cursor, &mut comment_crs)? {
            let colon = ordinal.is_some();
            ensure!(
                numbered
                    .replace(colon)
                    .is_none_or(|previous| previous == colon),
                "mixed placeholder styles"
            );
            let index = ordinal.unwrap_or(markers.len());
            required = required.max(index + 1);
            markers.push((range, index));
        }
        // LF-only drivers otherwise treat the following SQL as part of the
        // comment. The scanner skips quoted values and identifiers.
        if !comment_crs.is_empty() {
            let mut bytes = sql.into_bytes();
            for offset in comment_crs {
                bytes[offset] = b'\n';
            }
            sql = String::from_utf8(bytes)?;
        }
        let groups = if markers.is_empty() {
            vec![Rc::from([])]
        } else {
            key.validate()?;
            let trx = key.trx_id.take().unwrap();
            let missing = "missing PARAMS for this file, ep, sess_id, trx_id and statement";
            let transactions = self.statements.get_mut(&key).context(missing)?;
            if trx.trim().parse::<i128>() == Ok(0)
                && !transactions
                    .get(&trx)
                    .is_some_and(|p| !p.pending.is_empty())
            {
                let mut candidates = transactions.iter().filter(|(_, p)| !p.pending.is_empty());
                if let Some((internal, _)) = candidates.next() {
                    ensure!(
                        candidates.next().is_none(),
                        "ambiguous pending PARAMS for auto-commit execution"
                    );
                    let internal = internal.clone();
                    let pending = transactions.remove(&internal).unwrap();
                    transactions.insert(trx.clone(), pending);
                }
            }
            let groups = transactions.get_mut(&trx).context(missing)?.for_execution();
            let unavailable: Vec<_> = groups
                .iter()
                .enumerate()
                .filter_map(|(i, group)| group.as_ref().err().map(|row| (i + 1, *row)))
                .collect();
            if !unavailable.is_empty() {
                return Err(UnavailableGroups(unavailable).into());
            }
            let groups: Vec<_> = groups.into_iter().flatten().collect();
            for (i, group) in groups.iter().enumerate() {
                ensure!(
                    group.len() == required,
                    "PARAMS count differs from placeholder count in group {}/{}: expected {required}, got {}",
                    i + 1,
                    groups.len(),
                    group.len()
                );
            }
            groups
        };
        // A malformed execution still consumes its pending batch during a
        // full check, including groups logged under an internal transaction ID.
        tag?;
        Ok(Some(Execution {
            sql,
            markers,
            interface,
            groups,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(sql: &str, scope: &str) -> Record {
        Record {
            sql: Some(sql.into()),
            tag: None,
            key: BindingKey {
                sess_id: Some("a".into()),
                trx_id: Some("1".into()),
                statement: Some("s".into()),
                ep: None,
                scope: Some(scope.into()),
            },
        }
    }

    #[test]
    fn validates_log_entries_and_types() {
        for input in [
            "(0,VARCHAR,'unterminated)",
            "(0,VARCHAR,'ok',)",
            "(1,INT,5)",
            "(0,INT,1),(0,INT,2)",
            "(0,BLOB,)",
            "(0,BINARY,0x1)",
            "(0,BLOB,xxxx)",
            "(0,MYSTERY,0)",
            "(0,DEC,3+5)",
            "(0,INT,0),",
        ] {
            assert!(
                parse(
                    &format!("PARAMS(SEQNO, TYPE, DATA)={{{input}}}"),
                    OmittedLob::Error
                )
                .is_err(),
                "{input}"
            );
        }
        assert_eq!(parameter("DEC", "NULL", false).unwrap().frame, "N");
        assert_eq!(decimal_size("-1.230E+4"), Some((5, 0)));
        assert_eq!(decimal_size(".030e-2"), Some((5, 5)));
        assert_eq!(decimal_size("1e38"), None);
        assert_eq!(decimal_size("--1"), None);
        assert!(
            next_marker("select q'[it''s a ? :1]'", &mut 0, &mut Vec::new())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn isolates_files_and_validates_slots() {
        let mut b = Bindings::default();
        let interface = Interface::Csharp;
        b.execution(
            row(
                "PARAMS(SEQNO, TYPE, DATA)={(0,VARCHAR,'x'),(1,INT,42)}",
                "a",
            ),
            interface,
            1,
        )
        .unwrap();
        for (scope, sql) in [
            ("b", "select ?"),
            ("a", "select ?"),
            ("a", "select :0"),
            ("a", "select :1,?"),
        ] {
            assert!(b.execution(row(sql, scope), interface, 2).is_err());
        }
        let frame = b
            .execution(row("select :2,:1 as \"?\", ':8'", "a"), interface, 3)
            .unwrap()
            .unwrap();
        assert_eq!(
            frame.frames().next().unwrap(),
            format!(
                "{}\tS3432\tS78",
                hex(b"select CAST(:p1 AS INT),:p2 as \"?\", ':8'")
            )
        );
    }
}
