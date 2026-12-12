//! Serialize validated statements to the executor wire format.
use super::Execution;
use crate::config::Interface;
use std::fmt::Write;

pub(super) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for &byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 15)] as char);
    }
    out
}

impl Execution {
    // Render just one request at a time, with no encoding work during --check.
    pub fn frames(&self, interface: Interface) -> impl Iterator<Item = String> + '_ {
        let template = &self.template;
        (0..self.count()).map(move |i| {
            if template.markers.is_empty() {
                return hex(template.sql.as_bytes());
            }
            let params = &self.groups[i];
            let mut query = String::with_capacity(template.sql.len());
            let mut start = 0;
            for (position, (range, index)) in template.markers.iter().enumerate() {
                let p = &params[*index];
                query.push_str(&template.sql[start..range.start]);
                start = range.end;
                if p.cast.is_some() {
                    query.push_str("CAST(");
                }
                if interface == Interface::Csharp {
                    write!(query, ":p{}", position + 1).unwrap();
                } else {
                    query.push('?');
                }
                if let Some(kind) = &p.cast {
                    write!(query, " AS {kind})").unwrap();
                }
            }
            query.push_str(&template.sql[start..]);
            let mut frame = hex(query.as_bytes());
            for (_, index) in &template.markers {
                frame.push('\t');
                frame.push_str(&params[*index].frame);
            }
            frame
        })
    }
}
