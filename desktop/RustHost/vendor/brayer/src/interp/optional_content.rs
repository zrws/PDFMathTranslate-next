//! One optional-content decision for both native text and OCR rasterization.
//! A membership's /VE takes precedence over /P and /OCGs (ISO 32000-1 §8.11).
//! Unknown or over-budget expressions must not expose content to a provider.

use crate::pdf::{Document, Object, ObjectId};
use std::collections::HashSet;

const MAX_NODES: usize = 4096;
const MAX_DEPTH: usize = 32;

struct Visibility<'a> {
    doc: &'a Document,
    base_off: bool,
    off: &'a HashSet<u32>,
    on: &'a HashSet<u32>,
}

impl Visibility<'_> {
    fn enabled(&self, id: ObjectId) -> bool {
        !self.off.contains(&id.0) && (!self.base_off || self.on.contains(&id.0))
    }

    fn expression(&self, obj: &Object, depth: usize, remaining: &mut usize) -> Option<bool> {
        *remaining = remaining.checked_sub(1)?;
        if depth >= MAX_DEPTH {
            return None;
        }
        let (id, obj) = self.doc.dereference(obj).ok()?;
        if let Object::Dictionary(group) = obj {
            if depth == 0 || group.get(b"Type").ok()?.as_name().ok()? != b"OCG" {
                return None;
            }
            return Some(self.enabled(id?));
        }
        let (operator, terms) = obj.as_array().ok()?.split_first()?;
        if terms.is_empty() || terms.len() > *remaining {
            return None;
        }
        match self.doc.dereference(operator).ok()?.1.as_name().ok()? {
            b"Not" if terms.len() == 1 => {
                Some(!self.expression(&terms[0], depth + 1, remaining)?)
            }
            op @ (b"And" | b"Or") => {
                // Visit all branches to reject malformed subtrees, even when
                // a short-circuit could already produce a Boolean result.
                let mut value = op == b"And";
                for item in terms {
                    let term = self.expression(item, depth + 1, remaining)?;
                    if op == b"And" {
                        value &= term;
                    } else {
                        value |= term;
                    }
                }
                Some(value)
            }
            _ => None,
        }
    }
}

pub(crate) fn hidden(
    doc: &Document,
    id: Option<ObjectId>,
    obj: &Object,
    base_off: bool,
    off: &HashSet<u32>,
    on: &HashSet<u32>,
) -> bool {
    let Object::Dictionary(dict) = obj else {
        return false;
    };
    let state = Visibility {
        doc,
        base_off,
        off,
        on,
    };
    let field = |key: &[u8]| doc.dereference(dict.get(key).ok()?).ok()?.1.as_name().ok();
    match field(b"Type") {
        Some(b"OCG") => return id.is_some_and(|id| !state.enabled(id)),
        Some(b"OCMD") => {}
        None if dict.has(b"VE") || dict.has(b"OCGs") => {}
        _ => return false,
    }
    if let Ok(ve) = dict.get(b"VE") {
        let mut remaining = MAX_NODES;
        return state.expression(ve, 0, &mut remaining) != Some(true);
    }
    let policy = field(b"P").unwrap_or(b"AnyOn");
    let wants_on = !matches!(policy, b"AllOff" | b"AnyOff");
    let all = matches!(policy, b"AllOn" | b"AllOff");
    let mut visible = all;
    match dict.get(b"OCGs").and_then(|o| doc.dereference(o)) {
        Ok((Some(single), Object::Dictionary(_))) => visible = state.enabled(single) == wants_on,
        Ok((_, Object::Array(items))) if !items.is_empty() => {
            for item in items {
                let Ok(id) = item.as_reference() else {
                    return true;
                };
                let active = state.enabled(id) == wants_on;
                if all {
                    visible &= active;
                } else {
                    visible |= active;
                }
            }
        }
        _ => return false,
    }
    !visible
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::Dictionary;

    fn op(name: &[u8], terms: Vec<Object>) -> Object {
        let mut items = vec![Object::Name(name.to_vec())];
        items.extend(terms);
        Object::Array(items)
    }

    #[test]
    fn expression_takes_precedence_and_rejects_invalid_or_cyclic_operators() {
        let mut doc = Document::new();
        let mut group = Dictionary::new();
        group.set("Type", Object::Name(b"OCG".to_vec()));
        let active = doc.add_object(group.clone());
        let disabled = doc.add_object(group);
        let off = HashSet::from([disabled.0]);
        let on = HashSet::from([active.0]);
        let mut member = Dictionary::new();
        member.set("Type", Object::Name(b"OCMD".to_vec()));
        member.set("OCGs", active);
        member.set("P", Object::Name(b"AnyOn".to_vec()));
        let cycle = doc.reserve_object_id();
        doc.set_object(cycle, op(b"Not", vec![cycle.into()]));
        let mut repeated = disabled;
        for _ in 0..16 {
            repeated = doc.add_object(op(b"Or", vec![repeated.into(), repeated.into()]));
        }
        for (ve, expected_hidden) in [
            (op(b"And", vec![active.into(), disabled.into()]), true),
            (
                op(
                    b"Or",
                    vec![disabled.into(), op(b"Not", vec![disabled.into()])],
                ),
                false,
            ),
            (op(b"Not", vec![active.into(), disabled.into()]), true),
            (op(b"Or", vec![active.into(), cycle.into()]), true),
            (op(b"Not", vec![repeated.into()]), true),
        ] {
            member.set("VE", ve);
            let obj = Object::Dictionary(member.clone());
            for base_off in [false, true] {
                assert_eq!(
                    hidden(&doc, None, &obj, base_off, &off, &on),
                    expected_hidden
                );
            }
        }
    }
}
