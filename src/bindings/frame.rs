//! Encode one validated group at a time for the executor protocol.
use super::{
    Execution,
    params::{Parameter, Value},
    sql::Template,
};
use crate::config::Interface;
use std::fmt::Write;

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

impl Template {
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
}

impl Execution {
    pub fn frames(&self, interface: Interface) -> impl ExactSizeIterator<Item = String> + '_ {
        let template = &self.template;
        (0..self.count()).map(move |index| {
            let mut frame = String::new();
            if template.markers.is_empty() {
                append_hex(&mut frame, &template.sql);
            } else {
                let params = &self.groups[index];
                append_hex(&mut frame, &template.query(interface, params));
                for marker in &template.markers {
                    append_value(&mut frame, &params[marker.index].value);
                }
            }
            frame
        })
    }
}
