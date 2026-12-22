//! Notes on regions of an image. An annotation is an ordinary block, child of the block that
//! shows the image: its text is the note, and two properties say what it points at:
//! `annotation` (`x y width height`, fractions of the image size) and `annotation-image` (the
//! image's address as written in the parent). It syncs, exports and is searched like any
//! other block.

use super::graph::{SynapseGraph, parse_id};
use anyhow::{Result, bail};
use serde_json::Value;
use synapse_core::{Block, Placement};

const REGION: &str = "annotation";
const IMAGE: &str = "annotation-image";
/// Smallest side of a region, as a fraction of the image.
const MIN_SIDE: f64 = 0.002;

/// A rectangle in fractions of the image (0 to 1, from the top left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageRegion {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageAnnotation {
    /// The annotation's own block and the block showing the image.
    pub block_id: String,
    pub image_block_id: String,
    pub image: String,
    pub region: ImageRegion,
    pub note: String,
}

impl ImageRegion {
    /// Clipped to the image; `None` when nothing (or a sliver) is left of it.
    fn clipped(self) -> Option<Self> {
        let all = [self.x, self.y, self.width, self.height];
        if all.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let (x, y) = (self.x.clamp(0.0, 1.0), self.y.clamp(0.0, 1.0));
        let width = (self.width + self.x.min(0.0)).min(1.0 - x);
        let height = (self.height + self.y.min(0.0)).min(1.0 - y);
        (width >= MIN_SIDE && height >= MIN_SIDE).then_some(Self {
            x,
            y,
            width,
            height,
        })
    }

    fn encode(self) -> String {
        format!(
            "{:.4} {:.4} {:.4} {:.4}",
            self.x, self.y, self.width, self.height
        )
    }

    fn decode(s: &str) -> Option<Self> {
        let v: Vec<f64> = s
            .split_whitespace()
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?;
        match v[..] {
            [x, y, width, height] => Self {
                x,
                y,
                width,
                height,
            }
            .clipped(),
            _ => None,
        }
    }
}

fn annotation(b: &Block) -> Option<ImageAnnotation> {
    let text = |k: &str| b.properties.get(k).and_then(Value::as_str);
    Some(ImageAnnotation {
        block_id: b.id.to_string(),
        image_block_id: b.parent_id?.to_string(),
        image: text(IMAGE)?.to_string(),
        region: ImageRegion::decode(text(REGION)?)?,
        note: b.content.clone(),
    })
}

impl SynapseGraph {
    /// Annotations of every image on a page, in outline order.
    pub fn page_annotations(&self, page_id: String) -> Result<Vec<ImageAnnotation>> {
        Ok(self
            .lock()
            .page_tree(parse_id(&page_id)?)?
            .iter()
            .filter_map(|(_, b)| annotation(b))
            .collect())
    }

    /// Adds a note on `region` of `image`, shown by block `block_id`.
    pub fn add_annotation(
        &self,
        block_id: String,
        image: String,
        region: ImageRegion,
        note: String,
    ) -> Result<ImageAnnotation> {
        let Some(region) = region.clipped() else {
            bail!("the region is outside the image or too small");
        };
        let parent = parse_id(&block_id)?;
        let g = self.lock();
        let Some(shown) = g.get_block(parent)? else {
            bail!("block {block_id} not found");
        };
        if !shown.content.contains(&image) {
            bail!("block {block_id} does not show this image");
        }
        let block = g.transaction(|g| {
            let at = Placement::LastChildOf(Some(parent));
            let b = g.insert_block(shown.page_id, at, note.trim())?;
            let mut props = b.properties;
            props.insert(REGION.into(), Value::String(region.encode()));
            props.insert(IMAGE.into(), Value::String(image));
            g.set_block_properties(b.id, props)
        })?;
        match annotation(&block) {
            Some(a) => Ok(a),
            None => bail!("invalid annotation"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::dto::{Place, PlaceKind};
    use super::*;

    fn region(x: f64, y: f64, width: f64, height: f64) -> ImageRegion {
        ImageRegion {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn regions_are_clipped_and_round_trip() {
        let r = region(-0.5, 0.25, 0.75, 2.0).clipped().unwrap();
        assert_eq!(r, region(0.0, 0.25, 0.25, 0.75));
        assert_eq!(ImageRegion::decode(&r.encode()), Some(r));
        for bad in [region(1.2, 0.0, 0.5, 0.5), region(0.1, 0.1, 0.0, 0.5)] {
            assert_eq!(bad.clipped(), None);
        }
        assert_eq!(region(f64::NAN, 0.0, 1.0, 1.0).clipped(), None);
        for bad in ["", "1 2 3", "a b c d", "0 0 1 1 1"] {
            assert_eq!(ImageRegion::decode(bad), None);
        }
    }

    #[test]
    fn annotations_are_child_blocks_of_the_image() {
        let dir = tempfile::tempdir().unwrap();
        let g = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
        let p = g.open_page("P".into()).unwrap().page.id;
        let place = Place {
            kind: PlaceKind::LastChildOf,
            anchor: None,
        };
        let img = "https://example.com/a.png";
        let b = g
            .insert_block(p.clone(), place, format!("![a]({img})"))
            .unwrap()
            .id;
        let r = region(0.1, 0.2, 0.3, 0.4);
        let a = g
            .add_annotation(b.clone(), img.into(), r, " See [[Detail]] ".into())
            .unwrap();
        assert_eq!((a.region, a.note.as_str()), (r, "See [[Detail]]"));
        assert_eq!(g.page_annotations(p.clone()).unwrap(), vec![a.clone()]);
        let rows = g.outline(p.clone()).unwrap();
        assert_eq!((rows[1].depth, &rows[1].id), (1, &a.block_id));
        assert!(
            g.add_annotation(b.clone(), "other.png".into(), r, "".into())
                .is_err()
        );
        // The note is edited like any block and keeps its region.
        g.update_block(a.block_id, "new".into()).unwrap();
        assert_eq!(g.page_annotations(p.clone()).unwrap()[0].region, r);
        g.undo().unwrap();
        g.undo().unwrap();
        assert!(g.page_annotations(p).unwrap().is_empty(), "one undo step");
    }
}
