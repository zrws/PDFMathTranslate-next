//! Reuse identical resources after independent page groups have been grafted.
//! The output is a fresh, unsigned document. Never edit an input in place.
use std::collections::{HashMap, hash_map::Entry};

use super::{Dictionary, Document, Object, ObjectId};

impl Document {
    /// Repoint repeated streams in an assembled output to the first equivalent
    /// object. Comparing the complete dictionary is necessary: the same image
    /// bytes may be used with different color spaces, masks or transformations.
    pub fn reuse_identical_streams(&mut self) -> usize {
        let mut reused = 0;
        // The second pass picks up images with matching soft masks or profiles
        // whose references only became identical after the first pass.
        for _ in 0..2 {
            let mut owners = HashMap::new();
            let mut aliases = HashMap::new();
            for (&num, &(generation, ref obj)) in &self.objects {
                let Object::Stream(stm) = obj else { continue };
                let data = &stm.content;
                let len = data.len();
                if len < 128
                    || stm.dict.get(b"StructParent").is_ok()
                    || stm.dict.get(b"StructParents").is_ok()
                    || stm.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form")
                {
                    continue;
                }
                // This index only filters candidates. It bounds work to one
                // comparison per stream, even on documents with many common
                // prefixes. Collisions never determine stream equality.
                let sample = (
                    len,
                    &data[..48],
                    &data[len / 2..len / 2 + 32],
                    &data[len - 48..],
                );
                let id = (num, generation);
                match owners.entry(sample) {
                    Entry::Vacant(key) => {
                        key.insert((id, stm));
                    }
                    Entry::Occupied(key) => {
                        let &(first, other) = key.get();
                        if stm.dict == other.dict
                            && (std::ptr::eq(data.as_ptr(), other.content.as_ptr())
                                || data == &other.content)
                        {
                            aliases.insert(id, first);
                        }
                    }
                }
            }
            if aliases.is_empty() {
                break;
            }
            reused += aliases.len();
            for &(num, _) in aliases.keys() {
                self.objects.remove(&num);
            }
            for (_, value) in self.objects.values_mut() {
                remap(value, &aliases);
            }
            remap_dict(&mut self.trailer, &aliases);
            self.bump_epoch();
        }
        reused
    }
}

fn remap_dict(dict: &mut Dictionary, ids: &HashMap<ObjectId, ObjectId>) {
    for (_, child) in dict.iter_mut() {
        remap(child, ids);
    }
}

fn remap(obj: &mut Object, ids: &HashMap<ObjectId, ObjectId>) {
    match obj {
        Object::Reference(id) => {
            if let Some(&target) = ids.get(id) {
                *id = target;
            }
        }
        Object::Array(items) => {
            for child in items {
                remap(child, ids);
            }
        }
        Object::Dictionary(dict) => remap_dict(dict, ids),
        Object::Stream(stream) => remap_dict(&mut stream.dict, ids),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::{Stream, edit};

    #[test]
    fn identical_images_share_masks_but_different_colors_and_bytes_survive() {
        let mut doc = Document::new();
        let page = edit::new_page(&mut doc, 100., 100.).unwrap();
        let mask = Stream::new(Dictionary::new(), vec![0xff; 512]);
        let a = doc.add_object(mask.clone());
        let b = doc.add_object(mask);
        let picture = |mask: ObjectId, rgb: bool, different: bool| {
            let mut dict = Dictionary::new();
            dict.set("Subtype", Object::Name(b"Image".to_vec()));
            let color = if rgb {
                b"DeviceRGB".to_vec()
            } else {
                b"DeviceGray".to_vec()
            };
            dict.set("ColorSpace", Object::Name(color));
            dict.set("SMask", mask);
            let mut data = vec![0x10; 1024];
            if different {
                data[100] = 8; // outside all samples
            }
            Stream::new(dict, data)
        };
        let ids = [
            doc.add_object(picture(a, true, false)),
            doc.add_object(picture(b, true, false)),
            doc.add_object(picture(b, false, false)),
            doc.add_object(picture(a, true, true)),
        ];
        doc.get_dictionary_mut(page).unwrap().set(
            "Pictures",
            Object::Array(ids.into_iter().map(Object::Reference).collect()),
        );
        assert_eq!(doc.reuse_identical_streams(), 2);
        assert_eq!(doc.reuse_identical_streams(), 0);
        let checked = Document::load_mem(&doc.save_to_bytes().unwrap()).unwrap();
        let refs = checked
            .get_dictionary(page)
            .unwrap()
            .get(b"Pictures")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(refs[0], refs[1]);
        assert_ne!(refs[0], refs[2]);
        assert_ne!(refs[0], refs[3]);
        for obj in refs {
            let stream = checked
                .get_object(obj.as_reference().unwrap())
                .unwrap()
                .as_stream()
                .unwrap();
            assert_eq!(
                stream.dict.get(b"SMask").unwrap().as_reference().unwrap(),
                a
            );
        }
    }
}
