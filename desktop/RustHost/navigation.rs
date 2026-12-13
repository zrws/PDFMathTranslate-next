//! Rebuild navigation after Brayer's page merge. Page objects belong to the
//! output file. Never graft a source page tree or arbitrary action streams.
use brayer::pdf::{Dictionary, Document, Object, ObjectId};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
};

fn root(doc: &Document) -> Option<ObjectId> {
    doc.trailer.get(b"Root").ok()?.as_reference().ok()
}

struct Copier<'a> {
    src: &'a Document,
    dst: &'a mut Document,
    ids: HashMap<ObjectId, ObjectId>,
    pending: VecDeque<ObjectId>,
}
impl Copier<'_> {
    fn copy(&mut self, obj: &Object, depth: usize) -> Option<Object> {
        if depth > 32 {
            return None;
        }
        Some(match obj {
            Object::Reference(id) => {
                if !self.ids.contains_key(id) {
                    if self.pending.len() > 100_000 {
                        return None;
                    }
                    self.ids.insert(*id, self.dst.reserve_object_id());
                    self.pending.push_back(*id);
                }
                Object::Reference(self.ids[id])
            }
            Object::Array(items) => Object::Array(
                items
                    .iter()
                    .map(|v| self.copy(v, depth + 1))
                    .collect::<Option<Vec<_>>>()?,
            ),
            Object::Dictionary(dict) => {
                let mut out = Dictionary::new();
                if let Ok(action) = dict.get(b"S")
                    && !matches!(
                        action.as_name().ok()?,
                        b"GoTo" | b"URI" | b"S" | b"D" | b"B" | b"I" | b"U"
                    )
                {
                    return None;
                }
                for (key, val) in dict.iter() {
                    match key {
                        b"Type" | b"Subtype" | b"Rect" | b"Border" | b"BS" | b"W" | b"C" | b"H"
                        | b"F" | b"QuadPoints" | b"A" | b"S" | b"URI" | b"D" | b"Dest"
                        | b"Title" | b"Count" | b"First" | b"Last" | b"Prev" | b"Next"
                        | b"Parent" | b"Kids" | b"Limits" | b"Names" | b"T" | b"NM"
                        | b"Contents" => {
                            if key == b"Next" && dict.has(b"S") {
                                return None;
                            }
                            out.set(key.to_vec(), self.copy(val, depth + 1)?);
                        }
                        b"AA" | b"JS" | b"Launch" | b"AP" => return None,
                        _ => {}
                    }
                }
                Object::Dictionary(out)
            }
            Object::Stream(_) => return None,
            scalar => scalar.clone(),
        })
    }
}

fn restore(src: &Document, dst: &mut Document) -> Option<bool> {
    let before = src.get_pages();
    let after = dst.get_pages();
    if before.is_empty() || before.len() != after.len() {
        return None;
    }
    let catalog = src.get_dictionary(root(src)?).ok()?;
    let target = root(dst)?;
    let ids = before
        .iter()
        .map(|(p, id)| Some((*id, *after.get(p)?)))
        .collect::<Option<HashMap<_, _>>>()?;
    let mut c = Copier {
        src,
        dst,
        ids,
        pending: VecDeque::new(),
    };
    let mut changed = false;
    for (p, id) in before {
        let page = src.get_dictionary(id).ok()?;
        let Some(annots) = page.get(b"Annots").ok() else {
            continue;
        };
        let entries = src.dereference(annots).ok()?.1.as_array().ok()?;
        if entries.is_empty() {
            continue;
        }
        // Link coordinates can be reused on the original (left) half and on
        // mono pages only when the page coordinate system was not transformed.
        let (rect, rotation) = brayer::interp::page_box(src, id);
        if rotation != 0 || rect[0] != 0. || rect[1] != 0. {
            return None;
        }
        let mut links = Vec::new();
        for entry in entries {
            let dict = src.dereference(entry).ok()?.1.as_dict().ok()?;
            if dict.get(b"Subtype").ok()?.as_name().ok()? != b"Link" {
                return None;
            }
            let link = c.copy(entry, 0)?;
            links.push(if matches!(link, Object::Reference(_)) {
                link
            } else {
                Object::Reference(c.dst.add_object(link))
            });
        }
        c.dst
            .get_dictionary_mut(after[&p])
            .ok()?
            .set("Annots", Object::Array(links));
        changed = true;
    }
    if let Ok(outlines) = catalog.get(b"Outlines") {
        let obj = c.copy(outlines, 0)?;
        c.dst.get_dictionary_mut(target).ok()?.set("Outlines", obj);
        changed = true;
    }
    if let Ok(names) = catalog.get(b"Names") {
        let names = src.dereference(names).ok()?.1.as_dict().ok()?;
        if let Ok(dests) = names.get(b"Dests") {
            let mut new_names = Dictionary::new();
            new_names.set("Dests", c.copy(dests, 0)?);
            c.dst
                .get_dictionary_mut(target)
                .ok()?
                .set("Names", Object::Dictionary(new_names));
            changed = true;
        }
    }
    if let Ok(dests) = catalog.get(b"Dests") {
        let mut entries = Dictionary::new();
        for (k, v) in src.dereference(dests).ok()?.1.as_dict().ok()?.iter() {
            entries.set(k.to_vec(), c.copy(v, 0)?);
        }
        c.dst
            .get_dictionary_mut(target)
            .ok()?
            .set("Dests", Object::Dictionary(entries));
        changed = true;
    }
    while let Some(old) = c.pending.pop_front() {
        let obj = c.copy(c.src.get_object(old).ok()?, 0)?;
        c.dst.set_object(c.ids[&old], obj);
    }
    Some(changed)
}

// Validate navigation before the first provider call, not after a paid job.
pub fn preflight(src: &Document) -> Option<()> {
    let mut blank = Document::new();
    let count = src.get_pages().len();
    for _ in 0..count {
        brayer::pdf::edit::new_page(&mut blank, 1., 1.).ok()?;
    }
    restore(src, &mut blank)?;
    Some(())
}

pub fn finish(src: &Document, input: &Path, output: &Path, dual: bool) -> Option<()> {
    let mut doc = Document::load(input).ok()?;
    let pages = doc.get_pages();
    for (n, id) in src.get_pages() {
        let (a, rot) = brayer::interp::page_box(src, id);
        let (b, out_rot) = brayer::interp::page_box(&doc, *pages.get(&n)?);
        let (mut w, mut h) = (a[2] - a[0], a[3] - a[1]);
        if rot.rem_euclid(180) == 90 {
            std::mem::swap(&mut w, &mut h);
        }
        if dual {
            w *= 2.;
        }
        if !(out_rot == 0
            && w > 0.
            && h > 0.
            && (w - (b[2] - b[0])).abs() < 0.02
            && (h - (b[3] - b[1])).abs() < 0.02)
        {
            return None;
        }
    }
    let changed = restore(src, &mut doc)?;
    let mut file = std::fs::File::create_new(output).ok()?;
    if changed {
        doc.save_compact_to(&mut file).ok()?
    } else {
        std::io::copy(&mut std::fs::File::open(input).ok()?, &mut file).ok()?;
    }
    file.sync_all().ok()?;
    Some(())
}
