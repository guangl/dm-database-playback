//! Parse a sqllog2db PARAMS row without choosing a driver or encoding a request.
use super::sql::quoted_end;
use crate::config::OmittedLob;
use anyhow::{Context, Result, bail, ensure};

pub(super) enum Value {
    Null,
    Text(String),
    BinaryHex(String),
}

pub(super) struct Parameter {
    pub value: Value,
    pub cast: Option<String>,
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

fn parameter(kind: String, value: String, quoted: bool) -> Result<Parameter> {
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
                decimal_size(&value).context("invalid or unrepresentable decimal parameter")?;
            Some(format!("DECIMAL({precision},{scale})"))
        }
        "DEC" | "DECIMAL" | "NUMERIC" | "NUMBER" => Some("DECIMAL".into()),
        _ => bail!("unsupported PARAMS type {kind}"),
    };
    let value = if binary && value.is_empty() && !quoted {
        bail!("binary payload omitted from log");
    } else if null {
        Value::Null
    } else if binary {
        let data = value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
            .context("expected hexadecimal binary parameter")?;
        ensure!(
            data.len() % 2 == 0 && data.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid binary parameter"
        );
        Value::BinaryHex(data.to_owned())
    } else {
        Value::Text(value)
    };
    Ok(Parameter { value, cast })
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

fn entry<'a>(
    body: &'a str,
    omitted: &mut Vec<(usize, String)>,
) -> Result<(usize, Parameter, &'a str)> {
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
    let parameter = if !quoted
        && value.is_empty()
        && matches!(kind.as_str(), "BLOB" | "IMAGE" | "CLOB" | "NCLOB" | "TEXT")
    {
        let value = if matches!(kind.as_str(), "BLOB" | "IMAGE") {
            Value::BinaryHex(value)
        } else {
            Value::Text(value)
        };
        omitted.push((seq, kind));
        Parameter { value, cast: None }
    } else {
        parameter(kind, value, quoted)?
    };
    let rest = rest
        .strip_prefix(')')
        .context("invalid PARAMS entry")?
        .trim();
    Ok((seq, parameter, rest))
}

pub(super) fn parse(sql: &str, policy: OmittedLob) -> Result<(Vec<Parameter>, usize)> {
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
        let (seq, parameter, rest) = entry(body, &mut omitted)?;
        entries.push((seq, parameter));
        if rest.is_empty() {
            break;
        }
        body = rest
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

#[cfg(test)]
mod tests {
    use super::*;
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
            "(0,BINARY, )",
            "(0,VARCHAR,'a'bad), (1,VARCHAR,'b')",
            "(0,INT,1) (1,INT,2)",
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
        let decimal = parameter("DEC".into(), "NULL".into(), false).unwrap();
        assert!(matches!(decimal.value, Value::Null));
        assert_eq!(decimal.cast.as_deref(), Some("DECIMAL"));
    }

    #[test]
    fn decimal_width_is_exact() {
        assert_eq!(decimal_size("-1.230E+4"), Some((5, 0)));
        assert_eq!(decimal_size(".030e-2"), Some((5, 5)));
        assert_eq!(decimal_size("1e38"), None);
        assert_eq!(decimal_size("--1"), None);
    }
}
