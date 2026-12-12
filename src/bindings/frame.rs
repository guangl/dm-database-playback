//! Encode one validated group at a time for the executor protocol.
use super::{
    Group,
    params::{Parameter, Value},
    sql::{self, Marker},
};
use crate::config::Interface;
use std::fmt::Write;

pub struct Execution {
    pub(super) sql: String,
    pub(super) markers: Vec<Marker>,
    pub(super) groups: Vec<Group>,
}

fn append_hex(out: &mut String, text: &str) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    out.reserve(text.len() * 2);
    for byte in text.bytes() {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 15)] as char);
    }
}

fn append_value(frame: &mut String, value: &Value) {
    frame.push('\t');
    match value {
        Value::Null => frame.push('N'),
        Value::Text(text) => {
            frame.push('S');
            append_hex(frame, text);
        }
        Value::BinaryHex(hex) => {
            frame.push('B');
            frame.push_str(hex);
        }
    }
}

impl Execution {
    pub fn mode_prefix(&self, auto_commit: Option<bool>, inferred: bool) -> &'static str {
        sql::mode_prefix(&self.sql, auto_commit, inferred)
    }

    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    fn query(&self, interface: Interface, params: &[Parameter]) -> String {
        let mut query = String::with_capacity(self.sql.len());
        let mut start = 0;
        for (position, marker) in self.markers.iter().enumerate() {
            query.push_str(&self.sql[start..marker.range.start]);
            start = marker.range.end;
            let cast = params[marker.index].cast.as_ref();
            if cast.is_some() {
                query.push_str("CAST(");
            }
            if interface == Interface::Csharp {
                write!(query, ":p{}", position + 1).unwrap();
            } else {
                query.push('?');
            }
            if let Some(kind) = cast {
                write!(query, " AS {kind})").unwrap();
            }
        }
        query.push_str(&self.sql[start..]);
        query
    }

    pub fn frames(&self, interface: Interface) -> impl ExactSizeIterator<Item = String> + '_ {
        self.groups.iter().map(move |params| {
            let mut frame = String::new();
            if self.markers.is_empty() {
                append_hex(&mut frame, &self.sql);
            } else {
                append_hex(&mut frame, &self.query(interface, params));
                for marker in &self.markers {
                    append_value(&mut frame, &params[marker.index].value);
                }
            }
            frame
        })
    }
}
