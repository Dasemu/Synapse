//! Garbage collection of blobs nothing references and of abandoned partial uploads.
//!
//! Clients upload a blob *before* pushing the `PutAsset` op that references it, so a blob
//! without a reference may just be early. Only files older than a grace period are deleted, and
//! both uploading a blob and asking whether it exists (`HEAD`) restart its age.

use crate::error::{ApiError, ApiResult};
use crate::graphs::{GraphHandle, Graphs};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use synapse_core::Graph;

/// Not right at startup: a restart loop should not spend its time here.
const FIRST_RUN: Duration = Duration::from_secs(5 * 60);
const INTERVAL: Duration = Duration::from_secs(6 * 3600);

/// What a collection deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Collected {
    pub blobs: u64,
    pub partial_uploads: u64,
    pub bytes: u64,
}

pub async fn run_periodically(graphs: Arc<Graphs>, grace: Duration) {
    tokio::time::sleep(FIRST_RUN).await;
    loop {
        collect(&graphs, grace).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Collects every graph on disk. A graph that fails is logged and left alone.
pub async fn collect(graphs: &Graphs, grace: Duration) -> Collected {
    let ids = graphs.ids().unwrap_or_else(|e| {
        tracing::error!(error = %e, "blob gc: cannot list the graphs");
        Vec::new()
    });
    let mut total = Collected::default();
    for id in ids {
        match collect_graph(graphs, &id, grace).await {
            Ok(c) => {
                if c != Collected::default() {
                    tracing::info!(graph = %id, blobs = c.blobs, partial_uploads = c.partial_uploads, bytes = c.bytes, "blob gc");
                }
                total.blobs += c.blobs;
                total.partial_uploads += c.partial_uploads;
                total.bytes += c.bytes;
            }
            Err(e) => tracing::error!(graph = %id, error = %e.message, "blob gc failed"),
        }
    }
    total
}

async fn collect_graph(graphs: &Graphs, id: &str, grace: Duration) -> ApiResult<Collected> {
    let Some(h) = graphs.get(id).await? else {
        return Ok(Collected::default());
    };
    // A grace longer than the epoch keeps everything.
    let Some(cutoff) = SystemTime::now().checked_sub(grace) else {
        return Ok(Collected::default());
    };
    tokio::task::spawn_blocking(move || sweep(&h, cutoff))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::from)
}

fn sweep(h: &GraphHandle, cutoff: SystemTime) -> synapse_core::Result<Collected> {
    let mut done = Collected::default();
    // The server cannot read the ops of an encrypted graph, so it cannot know which blobs are
    // in use: none is deleted.
    if !h.is_encrypted() {
        sweep_blobs(h, cutoff, &mut done)?;
    }
    let uploads = h.lock_uploads();
    for p in h.partial_uploads()? {
        if !uploads.in_flight.contains_key(&p.hash)
            && let Some(size) = remove_if_older(&p.path, cutoff)?
        {
            done.partial_uploads += 1;
            done.bytes += size;
        }
    }
    Ok(done)
}

fn sweep_blobs(
    h: &GraphHandle,
    cutoff: SystemTime,
    done: &mut Collected,
) -> synapse_core::Result<()> {
    let mut candidates: HashSet<String> = h
        .stored_blobs()?
        .into_iter()
        .filter(|b| b.modified < cutoff)
        .map(|b| b.hash)
        .collect();
    // Scan on a separate connection: reading the whole log must not block the clients.
    let scan = Graph::open(&h.dir)?;
    let seen = scan.last_seq()?;
    keep_assets(&scan, &mut candidates)?;
    if !candidates.is_empty() {
        keep_mentioned(&scan, 0, &mut candidates)?;
    }
    drop(scan);
    if !candidates.is_empty() {
        // With the graph locked no op can arrive: look at those logged since the scan, then
        // delete.
        let g = h.lock()?;
        keep_assets(&g, &mut candidates)?;
        keep_mentioned(&g, seen, &mut candidates)?;
        let mut uploads = h.lock_uploads();
        for hash in &candidates {
            if uploads.in_flight.contains_key(hash) {
                continue;
            }
            if let Some(size) = remove_if_older(&h.blobs.path_of(hash), cutoff)? {
                done.blobs += 1;
                done.bytes += size;
            }
        }
        uploads.stored = None;
    }
    Ok(())
}

/// Deletes the file unless it was renewed after `cutoff`. Returns its size if deleted.
fn remove_if_older(path: &Path, cutoff: SystemTime) -> std::io::Result<Option<u64>> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if meta.modified()? >= cutoff {
        return Ok(None);
    }
    std::fs::remove_file(path)?;
    Ok(Some(meta.len()))
}

fn keep_assets(g: &Graph, candidates: &mut HashSet<String>) -> synapse_core::Result<()> {
    let mut st = g.conn().prepare("SELECT hash FROM assets")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        candidates.remove(&r.get::<_, String>(0)?);
    }
    Ok(())
}

/// Drops from `candidates` every hash that appears in the ops after `since` or, for a full
/// scan (`since` 0), anywhere in the current content.
fn keep_mentioned(
    g: &Graph,
    since: i64,
    candidates: &mut HashSet<String>,
) -> synapse_core::Result<()> {
    let mut sql = "SELECT payload FROM ops WHERE seq > ?1".to_string();
    if since == 0 {
        for (table, column) in [
            ("blocks", "content"),
            ("blocks", "properties"),
            ("pages", "properties"),
            ("pages", "description"),
            ("module_data", "value"),
        ] {
            sql += &format!(" UNION ALL SELECT {column} FROM {table} WHERE {column} IS NOT NULL");
        }
    }
    let mut st = g.conn().prepare(&sql)?;
    let mut rows = st.query([since])?;
    while let Some(r) = rows.next()? {
        remove_mentioned(&r.get::<_, String>(0)?, candidates);
    }
    Ok(())
}

/// Every 64 hex digits in a row count, whatever surrounds them: better to keep a blob too many.
fn remove_mentioned(text: &str, candidates: &mut HashSet<String>) {
    for run in text.split(|c: char| !c.is_ascii_hexdigit()) {
        if run.len() >= 64 {
            let run = run.to_ascii_lowercase();
            for i in 0..=run.len() - 64 {
                candidates.remove(&run[i..i + 64]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synapse_core::hlc::encode;
    use synapse_core::{Asset, NewPage, Op, Placement};

    const DAY: Duration = Duration::from_secs(24 * 3600);

    struct Fixture {
        _dir: tempfile::TempDir,
        graphs: Graphs,
        h: Arc<GraphHandle>,
    }

    async fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let graphs = Graphs::new(dir.path().to_path_buf());
        graphs.create("main").await.unwrap();
        let h = graphs.get("main").await.unwrap().unwrap();
        Fixture {
            _dir: dir,
            graphs,
            h,
        }
    }

    fn age(path: &Path, by: Duration) {
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - by).unwrap();
    }

    impl Fixture {
        /// A blob uploaded ten days ago.
        fn old_blob(&self, content: &str) -> String {
            let (hash, _) = self.h.blobs.put_reader(content.as_bytes()).unwrap();
            age(&self.h.blobs.path_of(&hash), 10 * DAY);
            hash
        }
        fn put_asset(&self, hash: &str) {
            let asset = Asset {
                hash: hash.into(),
                size: 1,
                mime: None,
                original_name: None,
                created_at: 0,
            };
            let hlc = encode(1_700_000_000_000, 0, "phone");
            let g = self.h.lock().unwrap();
            assert!(g.apply_remote(&hlc, &Op::PutAsset { asset }).unwrap());
        }
        async fn collect(&self) -> Collected {
            collect(&self.graphs, 7 * DAY).await
        }
    }

    #[tokio::test]
    async fn deletes_only_old_blobs_nothing_mentions() {
        let f = fixture().await;
        let orphan = f.old_blob("orphan");
        let asset = f.old_blob("asset");
        f.put_asset(&asset);
        let (in_block, in_history) = (f.old_blob("in a block"), f.old_blob("in an old version"));
        let recent = f.h.blobs.put_reader(&b"recent"[..]).unwrap().0;
        {
            let g = f.h.lock().unwrap();
            let p = g.create_page(NewPage::titled("P")).unwrap();
            let add = |text: &str| {
                g.insert_block(p.id, Placement::LastChildOf(None), text)
                    .unwrap()
                    .id
            };
            add(&format!("![x](asset://{in_block})"));
            let edited = add(&format!("![y](asset://{in_history})"));
            g.update_block(edited, "gone").unwrap();
        }
        let c = f.collect().await;
        assert_eq!((c.blobs, c.bytes), (1, 6));
        assert!(!f.h.blobs.contains(&orphan));
        for kept in [&asset, &in_block, &in_history, &recent] {
            assert!(f.h.blobs.contains(kept));
        }
    }

    #[tokio::test]
    async fn content_without_an_op_also_keeps_its_blob() {
        let f = fixture().await;
        let hash = f.old_blob("x");
        {
            let g = f.h.lock().unwrap();
            let p = g.create_page(NewPage::titled("P")).unwrap();
            g.insert_block(
                p.id,
                Placement::LastChildOf(None),
                &format!("asset://{hash}"),
            )
            .unwrap();
            g.conn().execute("DELETE FROM ops", []).unwrap();
        }
        assert_eq!(f.collect().await, Collected::default());
    }

    #[tokio::test]
    async fn partial_uploads_expire_unless_in_flight() {
        let f = fixture().await;
        let dir = f.h.dir.join("uploads");
        std::fs::create_dir_all(&dir).unwrap();
        let part = |c: char| {
            let hash = c.to_string().repeat(64);
            let path = dir.join(format!("{hash}.part"));
            std::fs::write(&path, "abc").unwrap();
            (hash, path)
        };
        let ((_, stale), (busy_hash, busy), (_, fresh)) = (part('a'), part('b'), part('c'));
        age(&stale, 10 * DAY);
        age(&busy, 10 * DAY);
        f.h.lock_uploads().in_flight.insert(busy_hash, 100);
        let c = f.collect().await;
        assert_eq!((c.partial_uploads, c.bytes), (1, 3));
        assert!(!stale.exists() && busy.exists() && fresh.exists());
    }

    #[test]
    fn finds_hashes_in_any_context() {
        let h = "0123456789abcdef".repeat(4);
        for text in [
            h.clone(),
            format!(r#"{{"content":"\b{h}ab"}}"#),
            format!("asset://{}#p=2", h.to_uppercase()),
        ] {
            let mut c = HashSet::from([h.clone()]);
            remove_mentioned(&text, &mut c);
            assert!(c.is_empty(), "{text}");
        }
        let mut c = HashSet::from([h.clone()]);
        remove_mentioned(&h[1..], &mut c);
        assert_eq!(c.len(), 1);
    }
}
