//! Preserve ISO 32000 optional-content groups before copying any resources.
//! Both extraction and rendering consult the catalog's default visibility.
//! Dropping the catalog while keeping /OC references makes hidden text visible.
//! Copy only layer metadata; never traverse arbitrary catalog or action graphs.

use super::{Dictionary, Document, Grafter, Object, ObjectId, PdfError};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

const MAX_GROUPS: usize = 65_536;

fn invalid(reason: &str) -> PdfError {
    PdfError::InvalidPage(format!("invalid PDF optional content: {reason}"))
}

fn properties(doc: &Document) -> Result<Option<&Dictionary>, PdfError> {
    let root = doc.dereference(doc.trailer.get(b"Root")?)?.1.as_dict()?;
    let Ok(value) = root.get(b"OCProperties") else {
        return Ok(None);
    };
    match doc.dereference(value)?.1 {
        Object::Null => Ok(None),
        Object::Dictionary(dict) => Ok(Some(dict)),
        _ => Err(invalid("/OCProperties is not a dictionary")),
    }
}

/// OCGs must be indirect. Preserve order, including distinct groups with
/// identical names. A display name is never a safe identifier for a layer.
fn group_ids(doc: &Document, props: &Dictionary) -> Result<Vec<ObjectId>, PdfError> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(groups) = props.get(b"OCGs") {
        let entries = doc.dereference(groups)?.1.as_array()?;
        if entries.len() > MAX_GROUPS {
            return Err(invalid("too many groups"));
        }
        for entry in entries {
            let (id, group) = doc.dereference(entry)?;
            let id = id.ok_or_else(|| invalid("group is not an indirect object"))?;
            let kind = doc.dereference(group.as_dict()?.get(b"Type")?)?.1;
            if kind.as_name()? != b"OCG" {
                return Err(invalid("not an /OCG"));
            }
            if seen.insert(id.0) {
                ids.push(id);
            }
        }
    }
    Ok(ids)
}

#[derive(Clone, Copy)]
enum Kind {
    Group,
    Configuration,
    Application,
    Usage,
    UsageEntry,
    Value,
}

impl Kind {
    fn field(self, key: &[u8]) -> Option<Self> {
        use Kind::*;
        Some(match (self, key) {
            (Group, b"Usage") => Usage,
            (Group, b"Type" | b"Name" | b"Intent") => Value,
            (Configuration, b"AS") => Application,
            (
                Configuration,
                b"Name" | b"Creator" | b"BaseState" | b"ON" | b"OFF" | b"Intent" | b"Order"
                | b"ListMode" | b"RBGroups" | b"Locked",
            ) => Value,
            (Application, b"Event" | b"OCGs" | b"Category") => Value,
            (
                Usage,
                b"CreatorInfo" | b"Language" | b"Export" | b"Zoom" | b"Print" | b"View" | b"User"
                | b"PageElement",
            ) => UsageEntry,
            (
                UsageEntry,
                b"Creator" | b"Subtype" | b"Lang" | b"Preferred" | b"ExportState" | b"min" | b"max"
                | b"PrintState" | b"ViewState" | b"Type" | b"Name",
            ) => Value,
            _ => return None,
        })
    }
}

/// Bound both recursive references (including cyclic /Order arrays) and
/// repeated dereferences of a large string. Only group references survive.
struct LayerCopy<'a> {
    src: &'a Document,
    groups: &'a HashMap<u32, ObjectId>,
    nodes: usize,
    bytes: usize,
}

impl LayerCopy<'_> {
    fn dict(
        &mut self,
        dict: &Dictionary,
        kind: Kind,
        depth: usize,
    ) -> Result<Dictionary, PdfError> {
        let mut out = Dictionary::new();
        for (key, value) in dict.iter() {
            if let Some(field) = kind.field(key) {
                out.set(key.to_vec(), self.value(value, field, depth + 1)?);
            }
        }
        Ok(out)
    }

    fn value(&mut self, value: &Object, kind: Kind, depth: usize) -> Result<Object, PdfError> {
        if depth > 48 || self.nodes == 0 {
            return Err(invalid("configuration too large or cyclic"));
        }
        self.nodes -= 1;
        let (reference, value) = self.src.dereference(value)?;
        if let Some(mapped) = reference.and_then(|id| self.groups.get(&id.0)) {
            return Ok(Object::Reference(*mapped));
        }
        match value {
            Object::Dictionary(dict) => {
                if matches!(kind, Kind::Value) {
                    return Err(invalid("unlisted layer or unexpected dictionary"));
                }
                Ok(Object::Dictionary(self.dict(dict, kind, depth)?))
            }
            Object::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.push(self.value(item, kind, depth + 1)?);
                }
                Ok(Object::Array(out))
            }
            Object::Name(bytes) | Object::String(bytes, _) => {
                self.bytes = self
                    .bytes
                    .checked_sub(bytes.len())
                    .ok_or_else(|| invalid("layer metadata too large"))?;
                Ok(value.clone())
            }
            Object::Null | Object::Integer(_) | Object::Real(_) | Object::Boolean(_) => {
                Ok(value.clone())
            }
            _ => Err(invalid("unexpected stream in layer metadata")),
        }
    }

    fn properties(&mut self, props: &Dictionary, ids: &[ObjectId]) -> Result<Dictionary, PdfError> {
        let mut out = Dictionary::new();
        let groups = ids
            .iter()
            .map(|id| Object::Reference(self.groups[&id.0]))
            .collect();
        out.set("OCGs", Object::Array(groups));
        let default = match props.get(b"D") {
            Ok(d) => self.value(d, Kind::Configuration, 0)?,
            Err(_) => Object::Dictionary(Dictionary::new()),
        };
        default.as_dict()?;
        out.set("D", default);
        if let Ok(configs) = props.get(b"Configs") {
            out.set("Configs", self.value(configs, Kind::Configuration, 0)?);
        }
        Ok(out)
    }
}

fn array(dict: &Dictionary, key: &[u8]) -> Vec<Object> {
    dict.get(key)
        .and_then(Object::as_array)
        .unwrap_or_default()
        .to_vec()
}

/// Used only for a general merge of *different* source PDFs. Normalize the
/// two independent base states before combining their default configurations.
/// Alternative configurations of one document cannot control the other's groups.
fn merge_defaults(old: &Dictionary, new: &Dictionary) -> Result<Dictionary, PdfError> {
    let mut groups = Vec::new();
    let mut off = Vec::new();
    let mut merged = Dictionary::new();
    merged.set("BaseState", Object::Name(b"ON".to_vec()));
    for props in [old, new] {
        let config = props.get(b"D")?.as_dict()?;
        let base_off = config.get(b"BaseState").and_then(Object::as_name).ok() == Some(b"OFF");
        let exceptions: HashSet<_> = array(config, if base_off { b"ON" } else { b"OFF" })
            .iter()
            .filter_map(|v| v.as_reference().ok())
            .collect();
        let entries = array(props, b"OCGs");
        for entry in &entries {
            if base_off != exceptions.contains(&entry.as_reference()?) {
                off.push(entry.clone());
            }
        }
        for key in [b"Order".as_slice(), b"Locked", b"RBGroups", b"AS"] {
            let mut values = array(&merged, key);
            if key == b"Order" && !config.has(key) {
                values.extend_from_slice(&entries);
            } else {
                values.extend(array(config, key));
            }
            if !values.is_empty() {
                merged.set(key.to_vec(), Object::Array(values));
            }
        }
        groups.extend(entries);
    }
    merged.set("OFF", Object::Array(off));
    let mut out = Dictionary::new();
    out.set("OCGs", Object::Array(groups));
    out.set("D", merged);
    Ok(out)
}

impl Grafter {
    pub(super) fn prepare_layers(
        &mut self,
        src: &Document,
        dst: &mut Document,
    ) -> Result<(), PdfError> {
        if self.layers_ready {
            return Ok(());
        }
        let Some(props) = properties(src)? else {
            self.layers_ready = true;
            return Ok(());
        };
        let ids = group_ids(src, props)?;
        let existing = properties(dst)?;
        if let Some(old) = existing
            && Arc::ptr_eq(&src.layer_origin, &dst.layer_origin)
        {
            // The same source group may be reached through a skipped page,
            // a translated segment, or either half of a dual page.
            let targets = group_ids(dst, old)?;
            if ids.len() != targets.len() {
                return Err(invalid("inconsistent layer list across pages"));
            }
            self.map
                .extend(ids.iter().zip(targets).map(|(id, target)| (id.0, target)));
        } else {
            let previous = if let Some(old) = existing {
                let targets = group_ids(dst, old)?;
                let groups = targets.iter().map(|id| (id.0, *id)).collect();
                Some(
                    LayerCopy {
                        src: dst,
                        groups: &groups,
                        nodes: 524_288,
                        bytes: 8 * 1024 * 1024,
                    }
                    .properties(old, &targets)?,
                )
            } else {
                None
            };
            for id in &ids {
                self.map.insert(id.0, dst.reserve_object_id());
            }
            let mut copy = LayerCopy {
                src,
                groups: &self.map,
                nodes: 524_288,
                bytes: 8 * 1024 * 1024,
            };
            for id in &ids {
                let group = copy.dict(src.get_dictionary(*id)?, Kind::Group, 0)?;
                dst.set_object(self.map[&id.0], group);
            }
            let mut result = copy.properties(props, &ids)?;
            if let Some(old) = previous {
                result = merge_defaults(&old, &result)?;
                dst.layer_origin = Arc::new(());
            } else {
                dst.layer_origin = Arc::clone(&src.layer_origin);
            }
            let root = dst.trailer.get(b"Root")?.as_reference()?;
            dst.get_dictionary_mut(root)?.set("OCProperties", result);
            dst.ensure_min_version(1, 5);
        }
        self.layers_ready = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::Tracer;
    use crate::pdf::edit::new_page;

    fn layered(base_off: bool) -> Result<(Document, ObjectId), PdfError> {
        let mut doc = Document::new();
        let id = new_page(&mut doc, 200., 160.)?;
        let mut layer = Dictionary::new();
        layer.set("Type", Object::Name(b"OCG".to_vec()));
        layer.set("Name", Object::string_literal(b"shared name"));
        // Non-layer keys must not import a page, even through an OCG resource.
        layer.set("Attach", id);
        let hidden = doc.add_object(layer.clone());
        let active = doc.add_object(layer);
        let groups = Object::Array(vec![hidden.into(), active.into()]);
        let mut default = Dictionary::new();
        default.set(
            "BaseState",
            Object::Name(if base_off {
                b"OFF".to_vec()
            } else {
                b"ON".to_vec()
            }),
        );
        if base_off {
            default.set("ON", Object::Array(vec![active.into()]));
        } else {
            default.set("OFF", Object::Array(vec![hidden.into()]));
        }
        default.set(
            "Order",
            Object::Array(vec![Object::Array(vec![
                Object::string_literal(b"Folder"),
                hidden.into(),
                active.into(),
            ])]),
        );
        let mut props = Dictionary::new();
        props.set("OCGs", groups.clone());
        props.set("D", doc.add_object(default));
        props.set("AA", id);
        let props = doc.add_object(props);
        let root = doc.trailer.get(b"Root")?.as_reference()?;
        doc.get_dictionary_mut(root)?.set("OCProperties", props);
        let mut membership = Dictionary::new();
        membership.set("Type", Object::Name(b"OCMD".to_vec()));
        membership.set("P", Object::Name(b"AllOn".to_vec()));
        membership.set("OCGs", groups);
        let mut properties = Dictionary::new();
        properties.set("H", hidden);
        properties.set("V", active);
        properties.set("M", doc.add_object(membership));
        let mut font = Dictionary::new();
        font.set("Type", Object::Name(b"Font".to_vec()));
        font.set("Subtype", Object::Name(b"Type1".to_vec()));
        font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        let mut fonts = Dictionary::new();
        fonts.set("F", font);
        let mut resources = Dictionary::new();
        resources.set("Font", fonts);
        resources.set("Properties", properties);
        doc.get_dictionary_mut(id)?.set("Resources", resources);
        doc.change_page_content(
            id,
            b"BT /F 10 Tf 10 120 Td (A) Tj \
            /OC /V BDC (B) Tj /OC /H BDC (secret) Tj EMC (C) Tj EMC \
            /OC /M BDC (also hidden) Tj EMC ET"
                .to_vec(),
        )?;
        Ok((doc, id))
    }

    fn text(doc: &Document, id: ObjectId) -> String {
        Tracer::new(doc)
            .page(id)
            .glyphs
            .iter()
            .filter_map(|glyph| char::from_u32(glyph.code))
            .collect()
    }

    #[test]
    fn groups_keep_identity_across_import_stamp_and_serialization() -> Result<(), PdfError> {
        for base_off in [false, true] {
            let (src, page) = layered(base_off)?;
            assert_eq!(text(&src, page), "ABC");
            let mut chunk = Document::new();
            let chunk_page = Grafter::new(&src).import_page(&src, page, &mut chunk)?;
            assert_eq!(text(&chunk, chunk_page), "ABC");
            let mut mixed = Document::new();
            Grafter::new(&chunk).import_page(&chunk, chunk_page, &mut mixed)?;
            Grafter::new(&src).import_page(&src, page, &mut mixed)?;
            let spread = new_page(&mut mixed, 400., 160.)?;
            Grafter::new(&src).stamp_page(
                &mut mixed,
                spread,
                [0., 0., 200., 160.],
                &src,
                page,
                None,
                true,
            )?;
            Grafter::new(&chunk).stamp_page(
                &mut mixed,
                spread,
                [200., 0., 400., 160.],
                &chunk,
                chunk_page,
                None,
                true,
            )?;
            let mut bytes = Vec::new();
            mixed.save_compact_to(&mut bytes)?;
            let doc = Document::load_mem(&bytes)?;
            let props = properties(&doc)?.unwrap();
            assert!(!props.has(b"AA"));
            let ids = group_ids(&doc, props)?;
            assert_eq!(ids.len(), 2);
            assert!(!doc.get_dictionary(ids[0])?.has(b"Attach"));
            let order = props.get(b"D")?.as_dict()?.get(b"Order")?.as_array()?;
            assert_eq!(order[0].as_array()?[1].as_reference()?, ids[0]);
            let pages: Vec<_> = doc
                .get_pages()
                .into_values()
                .map(|page| text(&doc, page))
                .collect();
            assert_eq!(pages, ["ABC", "ABC", "ABCABC"]);
        }
        Ok(())
    }

    #[test]
    fn independent_documents_with_identically_named_layers_use_distinct_switches()
    -> Result<(), PdfError> {
        let mut merged = Document::new();
        for off in [true, false] {
            let (src, page) = layered(off)?;
            Grafter::new(&src).import_page(&src, page, &mut merged)?;
        }
        assert_eq!(group_ids(&merged, properties(&merged)?.unwrap())?.len(), 4);
        for page in merged.get_pages().into_values() {
            assert_eq!(text(&merged, page), "ABC");
        }
        Ok(())
    }

    #[test]
    fn cyclic_order_cannot_drop_visibility_or_overflow_the_stack() -> Result<(), PdfError> {
        let (mut src, id) = layered(false)?;
        let d = properties(&src)?.unwrap().get(b"D")?.as_reference()?;
        let cycle = src.reserve_object_id();
        src.set_object(cycle, Object::Array(vec![cycle.into()]));
        src.get_dictionary_mut(d)?.set("Order", cycle);
        let mut dst = Document::new();
        assert!(Grafter::new(&src).import_page(&src, id, &mut dst).is_err());
        assert!(dst.get_pages().is_empty());
        Ok(())
    }
}
