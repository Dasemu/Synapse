//! Logseq whiteboards (`whiteboards/*.edn`) and Excalidraw drawings (`draws/*.excalidraw`)
//! as pages: one block per text shape, page or block reference and image. The canvas layout is
//! not reproduced; the caller attaches the original file.

use crate::edn::{self, Edn};
use crate::outline::PBlock;
use base64::Engine;
use serde_json::Value;
use synapse_core::Properties;
use synapse_core::position::between;
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct Board {
    /// The whiteboard's own name, when the file records one.
    pub title: Option<String>,
    pub blocks: Vec<(Option<Uuid>, String)>,
}

impl Board {
    fn push(&mut self, id: Option<Uuid>, text: &str) {
        let text = text.trim();
        if !text.is_empty() {
            self.blocks.push((id, text.to_string()));
        }
    }

    /// Flat outline: the attachment first, then what was on the canvas.
    pub fn into_blocks(self, attachment: Option<String>) -> Vec<PBlock> {
        let mut prev: Option<String> = None;
        attachment
            .map(|a| (None, a))
            .into_iter()
            .chain(self.blocks)
            .map(|(explicit_id, content)| {
                let position = between(prev.as_deref(), None);
                prev = Some(position.clone());
                PBlock {
                    explicit_id,
                    parent: None,
                    position,
                    content,
                    properties: Properties::new(),
                    collapsed: false,
                }
            })
            .collect()
    }
}

/// Reads a Logseq whiteboard. `None` if the file is not valid EDN.
pub fn whiteboard(text: &str) -> Option<Board> {
    let root = edn::parse(text)?;
    let mut board = Board::default();
    let mut assets: Vec<(String, String)> = Vec::new();
    for page in root.get("pages").map(Edn::items).unwrap_or_default() {
        board.title = page
            .get("block/original-name")
            .or_else(|| page.get("block/name"))
            .and_then(Edn::str)
            .map(str::to_string);
        let tldraw = page
            .get("block/properties")
            .and_then(|p| p.get("logseq.tldraw.page"));
        for a in tldraw
            .and_then(|t| t.get("assets"))
            .map(Edn::items)
            .unwrap_or_default()
        {
            if let (Some(id), Some(src)) = (
                a.get("id").and_then(Edn::str),
                a.get("src").and_then(Edn::str),
            ) {
                assets.push((id.to_string(), src.to_string()));
            }
        }
    }
    // Reading order: top to bottom, left to right.
    let mut shapes: Vec<(f64, f64, Option<Uuid>, String)> = Vec::new();
    for block in root.get("blocks")?.items() {
        let id = block
            .get("block/uuid")
            .and_then(Edn::str)
            .and_then(|s| Uuid::parse_str(s).ok());
        let shape = block
            .get("block/properties")
            .and_then(|p| p.get("logseq.tldraw.shape"));
        let content = block.get("block/content").and_then(Edn::str).unwrap_or("");
        let point = |i: usize| {
            shape
                .and_then(|s| s.get("point"))
                .and_then(|p| p.items().get(i))
                .and_then(Edn::num)
                .unwrap_or(0.0)
        };
        let text = match shape {
            Some(s) => shape_text(s, &assets),
            None => None,
        };
        let text = text.unwrap_or_else(|| content.to_string());
        shapes.push((point(1), point(0), id, text));
    }
    shapes.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    for (_, _, id, text) in shapes {
        board.push(id, &text);
    }
    Some(board)
}

fn shape_text(shape: &Edn, assets: &[(String, String)]) -> Option<String> {
    let field = |k: &str| {
        shape
            .get(k)
            .and_then(Edn::str)
            .filter(|s| !s.trim().is_empty())
    };
    match field("type")? {
        "logseq-portal" => {
            let target = field("pageId")?;
            Some(match Uuid::parse_str(target) {
                Ok(id) => format!("(({id}))"),
                Err(_) => format!("[[{target}]]"),
            })
        }
        "image" | "video" => {
            let id = field("assetId")?;
            let src = &assets.iter().find(|(a, _)| a == id)?.1;
            Some(format!("![image]({})", src.replace(' ', "%20")))
        }
        _ => field("text")
            .or_else(|| field("url"))
            .or_else(|| field("label"))
            .or_else(|| field("html"))
            .map(str::to_string),
    }
}

/// An image embedded in a drawing.
pub struct Embedded {
    pub file_id: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Images stored as data URLs inside an Excalidraw file.
pub fn excalidraw_images(json: &Value) -> Vec<Embedded> {
    let Some(files) = json.get("files").and_then(Value::as_object) else {
        return Vec::new();
    };
    files
        .iter()
        .filter_map(|(id, f)| {
            let url = f.get("dataURL")?.as_str()?;
            let (mime, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
            Some(Embedded {
                file_id: id.clone(),
                mime: mime.to_string(),
                bytes: base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .ok()?,
            })
        })
        .collect()
}

/// `image` maps an Excalidraw file id to the hash of its stored asset.
pub fn excalidraw(json: &Value, image: impl Fn(&str) -> Option<String>) -> Board {
    let mut elements: Vec<&Value> = json
        .get("elements")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    elements.retain(|e| !e["isDeleted"].as_bool().unwrap_or(false));
    let at = |e: &Value, k: &str| e[k].as_f64().unwrap_or(0.0);
    elements.sort_by(|a, b| {
        at(a, "y")
            .total_cmp(&at(b, "y"))
            .then(at(a, "x").total_cmp(&at(b, "x")))
    });
    let mut board = Board::default();
    for e in elements {
        match e["type"].as_str() {
            Some("text") => {
                let text = e["originalText"].as_str().or_else(|| e["text"].as_str());
                board.push(None, text.unwrap_or(""));
            }
            Some("image") => {
                if let Some(hash) = e["fileId"].as_str().and_then(&image) {
                    board.push(None, &format!("![image](asset://{hash})"));
                }
            }
            _ => {}
        }
        // Element links are page references (`[[Page]]`) or URLs.
        if let Some(link) = e["link"].as_str() {
            board.push(None, link);
        }
    }
    board
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_whiteboard() {
        let b = whiteboard(
            r#"{:blocks ({:block/uuid #uuid "11111111-1111-4111-8111-111111111111"
                 :block/properties {:logseq.tldraw.shape {:type "logseq-portal" :pageId "My Page" :point [0 50]}}}
                {:block/properties {:logseq.tldraw.shape {:type "text" :text "Hello" :point [0 0]}}}
                {:block/properties {:logseq.tldraw.shape {:type "image" :assetId "a1" :point [0 90]}}}
                {:block/properties {:logseq.tldraw.shape {:type "line" :point [0 99]}}})
               :pages ({:block/original-name "Plan" :block/properties
                 {:logseq.tldraw.page {:assets [{:id "a1" :src "../assets/x y.png"}]}}})}"#,
        )
        .unwrap();
        assert_eq!(b.title.as_deref(), Some("Plan"));
        let texts: Vec<_> = b.blocks.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(
            texts,
            ["Hello", "[[My Page]]", "![image](../assets/x%20y.png)"]
        );
        assert!(b.blocks[1].0.is_some());
        assert!(whiteboard("{:blocks").is_none());
    }

    #[test]
    fn reads_a_drawing() {
        let json: Value = serde_json::from_str(
            r#"{"elements":[
                {"type":"image","fileId":"f","x":0,"y":9},
                {"type":"text","text":"wrapped\ntext","originalText":"wrapped text","x":0,"y":1,"link":"[[A]]"},
                {"type":"text","text":"gone","isDeleted":true}],
              "files":{"f":{"dataURL":"data:image/png;base64,UE5H"}}}"#,
        )
        .unwrap();
        let images = excalidraw_images(&json);
        assert_eq!(
            (images[0].mime.as_str(), &images[0].bytes[..]),
            ("image/png", &b"PNG"[..])
        );
        let b = excalidraw(&json, |id| (id == "f").then(|| "h".into()));
        let texts: Vec<_> = b.blocks.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(texts, ["wrapped text", "[[A]]", "![image](asset://h)"]);
    }
}
