//! Reuse only verified CPU predictions. Model boxes are in *raster* pixels,
//! not PDF points, so differently sized pages with identical pixels can share.
use crate::files;
use brayer::{
    engine::{errors::BridgeError, shared},
    vision::{ImageView, LayoutBox, doclayout::DEFAULT_NAMES},
};
use pdfmath_core::cache;
use std::{
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

static HITS: AtomicUsize = AtomicUsize::new(0);

pub(super) fn hits() -> usize {
    HITS.load(Ordering::Relaxed)
}

fn directory() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("PDF2ZH_HOME")?);
    let dir = files::owned(&home, &home.join(".cache/pdf2zh/layout-v3")).ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

pub(super) fn cached(view: ImageView<'_>) -> Result<Vec<LayoutBox>, BridgeError> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    let predict = || Ok(shared::layout_model()?.predict(view, 0.25)?);
    let Some(dir) = DIR.get_or_init(directory) else {
        return predict();
    };
    let (detections, reused) = lookup(view, dir, predict)?;
    if reused {
        HITS.fetch_add(1, Ordering::Relaxed);
    }
    Ok(detections)
}

fn lookup(
    view: ImageView<'_>,
    dir: &Path,
    predict: impl FnOnce() -> Result<Vec<LayoutBox>, BridgeError>,
) -> Result<(Vec<LayoutBox>, bool), BridgeError> {
    let classes = DEFAULT_NAMES.len() as u32;
    let key = cache::native_fingerprint(view.width as u32, view.height as u32, classes, view.data);
    let mut data = vec![0.; cache::MAX_ROWS * 6];
    if let Some(n) = cache::load(dir, &key, &mut data, classes) {
        let mut out = Vec::with_capacity(n);
        for row in data[..n * 6].as_chunks::<6>().0 {
            let class_id = row[5] as usize;
            out.push(LayoutBox {
                label: DEFAULT_NAMES[class_id].to_owned(),
                class_id,
                conf: row[4],
                xyxy: [row[0], row[1], row[2], row[3]],
            });
        }
        return Ok((out, true));
    }
    let boxes = predict()?;
    if boxes.len() <= cache::MAX_ROWS
        && boxes
            .iter()
            .all(|b| DEFAULT_NAMES.get(b.class_id).copied() == Some(b.label.as_str()))
    {
        data.clear();
        for item in &boxes {
            data.extend(item.xyxy);
            data.push(item.conf);
            data.push(item.class_id as f32);
        }
        // Read-only caches, a full disk or simultaneous evictions must not
        // turn a successful prediction into a failed translation.
        let _ = cache::save(dir, &key, &data, classes);
    }
    Ok((boxes, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn layout_hit_avoids_model_and_damaged_entry_recomputes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let image = ImageView::new(&[128; 18], 3, 2)?;
        let predict = || {
            Ok(vec![LayoutBox {
                label: "isolate_formula".to_owned(),
                class_id: 8,
                xyxy: [0., 0., 2., 2.],
                conf: 0.91,
            }])
        };
        assert!(!lookup(image, dir.path(), predict)?.1);
        let (boxes, hit) = lookup(image, dir.path(), || {
            panic!("model was loaded on cache hit")
        })?;
        assert!(hit);
        assert_eq!(boxes[0].label, "isolate_formula");
        assert_eq!(boxes[0].xyxy, [0., 0., 2., 2.]);
        let slot = std::fs::read_dir(dir.path())?.next().unwrap()?.path();
        std::fs::write(slot, b"damaged")?;
        assert!(!lookup(image, dir.path(), predict)?.1);
        let other = ImageView::new(&[127; 18], 3, 2)?;
        assert!(!lookup(other, dir.path(), predict)?.1);
        Ok(())
    }
}
