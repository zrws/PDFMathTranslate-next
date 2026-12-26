//! Share exact copies of large font width arrays in assembled documents.
//! A page group has its own object numbers. Stream bytes already use Arc,
//! but an indirect /W, /W2 or /Widths array carries a full Vec<Object>.

use super::{Document, Grafter, HashMap, Object, ObjectId};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Bound::{Excluded, Unbounded};

/// Local to one output. No source objects, fonts or stream bytes are retained.
#[derive(Default)]
pub struct FontWidthIndex {
    seen: HashMap<u64, ObjectId>,
    through: u32,
}

impl FontWidthIndex {
    /// Append-only destination. Inspect only objects added by the previous
    /// group. Don't import a table until a page actually references it.
    pub fn grafter(&mut self, src: &Document, dst: &Document) -> Grafter {
        const LIMIT: usize = 128;
        let mut graft = Grafter::new(src);
        if self.seen.len() < LIMIT {
            for (hash, id) in width_tables(dst, self.through) {
                self.seen.entry(hash).or_insert(id);
                if self.seen.len() == LIMIT {
                    break;
                }
            }
            self.through = dst.objects().last_key_value().map_or(0, |(&id, _)| id);
        }
        if !self.seen.is_empty() {
            for (hash, id) in width_tables(src, 0) {
                if let Some(&owner) = self.seen.get(&hash)
                    && let (Ok(left), Ok(right)) = (src.get_object(id), dst.get_object(owner))
                    && left == right
                {
                    graft.map.insert(id.0, owner);
                }
            }
        }
        graft
    }
}

fn width_tables(doc: &Document, after: u32) -> impl Iterator<Item = (u64, ObjectId)> + '_ {
    doc.objects()
        .range((Excluded(after), Unbounded))
        .filter_map(|(_, (_, obj))| {
            let Object::Dictionary(dict) = obj else {
                return None;
            };
            (dict.get(b"Type").ok()?.as_name().ok()? == b"Font").then_some(dict)
        })
        .flat_map(move |font| {
            [b"W".as_slice(), b"W2", b"Widths"]
                .into_iter()
                .filter_map(move |key| {
                    let id = font.get(key).ok()?.as_reference().ok()?;
                    // Later fonts can already point at a previously shared table.
                    if id.0 <= after {
                        return None;
                    }
                    Some((numeric_signature(doc.get_object(id).ok()?)?, id))
                })
        })
}

/// Hashes are only lookup hints. Reject references even when they have
/// the same number: across two groups they can resolve to different data.
fn numeric_signature(value: &Object) -> Option<u64> {
    let Object::Array(items) = value else {
        return None;
    };
    let mut hash = DefaultHasher::new();
    let mut count = 0usize;
    for item in items {
        let group = match item {
            Object::Array(inner) => inner.as_slice(),
            _ => std::slice::from_ref(item),
        };
        group.len().hash(&mut hash);
        for n in group {
            match n {
                Object::Integer(v) => v.hash(&mut hash),
                Object::Real(v) if v.is_finite() => v.to_bits().hash(&mut hash),
                _ => return None,
            }
            count += 1;
        }
    }
    (count >= 128).then(|| hash.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::Dictionary;

    fn widths(last: Object) -> Object {
        let mut list = vec![Object::Integer(500); 256];
        list.push(last);
        Object::Array(vec![Object::Integer(0), Object::Array(list)])
    }

    fn append(index: &mut FontWidthIndex, dst: &mut Document, table: Object) -> ObjectId {
        let mut src = Document::new();
        let mut font = Dictionary::new();
        font.set("Type", Object::Name(b"Font".to_vec()));
        font.set("Subtype", Object::Name(b"CIDFontType2".to_vec()));
        font.set("W", src.add_object(table));
        let font_id = src.add_object(font);
        let mut graft = index.grafter(&src, dst);
        let alias = graft
            .graft_object(&src, dst, &Object::Reference(font_id))
            .unwrap();
        let imported = dst.get_dictionary(alias.as_reference().unwrap()).unwrap();
        imported.get(b"W").unwrap().as_reference().unwrap()
    }

    #[test]
    fn same_widths_across_groups_share_only_after_full_equality() {
        let mut output = Document::new();
        let mut index = FontWidthIndex::default();
        let table = widths(Object::Real(451.25));
        let first = append(&mut index, &mut output, table.clone());
        assert_eq!(first, append(&mut index, &mut output, table));
        let other = widths(Object::Real(452.25));
        // Force a collision. Equality still needs to inspect the last value.
        index.seen.insert(numeric_signature(&other).unwrap(), first);
        let second = append(&mut index, &mut output, other.clone());
        assert_ne!(first, second);
        assert_eq!(output.get_object(second).unwrap(), &other);
        assert_eq!(
            output.get_object(first).unwrap(),
            &widths(Object::Real(451.25))
        );
    }

    #[test]
    fn referenced_or_invalid_widths_use_normal_grafting() {
        for value in [
            Object::Reference((8, 0)),
            Object::Real(f32::INFINITY),
            Object::Array(vec![Object::Integer(500)]),
            Object::Null,
        ] {
            assert!(numeric_signature(&widths(value)).is_none());
        }
        assert!(numeric_signature(&Object::Array(vec![Object::Integer(1); 8])).is_none());
    }
}
