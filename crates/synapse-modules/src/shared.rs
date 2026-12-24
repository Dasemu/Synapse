//! The set of installed modules, shared by every device of a graph.
//!
//! Each installed module has a record in the graph (module data of the reserved id
//! [`SHARED_MODULE`], keyed by module id) with the hash of its file and the permissions the
//! user accepted; the file itself is an asset in the blob store. Both sync like the rest of
//! the graph, encrypted graphs included. [`Registry::reconcile`] makes this device match the
//! records. Removing a module deletes its record.

use crate::Result;
use crate::manifest::{Manifest, Permission};
use crate::registry::Registry;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::sync::MutexGuard;
use synapse_core::Graph;

/// No module can use this id: manifests reject a leading `_`.
const SHARED_MODULE: &str = "_modules";
/// Largest module file taken from the graph.
const MAX_WASM: u64 = 16 << 20;

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    hash: String,
    granted: Vec<Permission>,
}

impl Registry {
    fn lock_graph(&self) -> MutexGuard<'_, Graph> {
        self.graph.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Stores the module file and records it as installed. Returns the file's hash.
    pub(crate) fn publish(&self, manifest: &Manifest, wasm: &[u8]) -> Result<String> {
        let g = self.lock_graph();
        let name = format!("{}.wasm", manifest.id);
        let asset = g.put_asset_reader(wasm, Some(&name), Some("application/wasm"))?;
        let record = serde_json::to_string(&Record {
            hash: asset.hash.clone(),
            granted: manifest.permissions.clone(),
        })?;
        g.set_module_data(SHARED_MODULE, &manifest.id, Some(&record))?;
        Ok(asset.hash)
    }

    pub(crate) fn unpublish(&self, id: &str) -> Result<()> {
        Ok(self.lock_graph().set_module_data(SHARED_MODULE, id, None)?)
    }

    /// Installs, updates and removes modules so that this device matches the graph. A module
    /// whose file has not arrived yet, or that cannot be installed, is left as it is and tried
    /// again next time. Modules installed before they were shared are published.
    pub fn reconcile(&self) -> Result<()> {
        let mut changed = Vec::new();
        let mut state = self.lock_state();

        // Removals first: they free macro names.
        for id in state.keys().cloned().collect::<Vec<_>>() {
            let (live, deleted) = {
                let g = self.lock_graph();
                (
                    g.module_data(SHARED_MODULE, &id)?.is_some(),
                    g.module_data_deleted(SHARED_MODULE, &id)?,
                )
            };
            if deleted {
                state.remove(&id);
                self.save(&state)?;
                let _ = std::fs::remove_file(self.wasm_path(&id));
                changed.push(id);
            } else if !live
                && let Ok(wasm) = std::fs::read(self.wasm_path(&id))
                && let Ok(manifest) = Manifest::from_wasm(&wasm)
                && manifest.id == id
            {
                let hash = self.publish(&manifest, &wasm)?;
                if let Some(e) = state.get_mut(&id) {
                    e.hash = Some(hash);
                }
                self.save(&state)?;
            }
        }

        let records = self.lock_graph().module_data_list(SHARED_MODULE, "")?;
        for (id, json) in records {
            let Ok(record) = serde_json::from_str::<Record>(&json) else {
                // Written by a newer version.
                continue;
            };
            let current = state.get(&id).and_then(|e| e.hash.as_deref());
            if current == Some(record.hash.as_str()) && self.wasm_path(&id).exists() {
                continue;
            }
            let Some(wasm) = self.read_blob(&record.hash) else {
                continue;
            };
            let Ok(manifest) = self.inspect(&wasm) else {
                continue;
            };
            if manifest.id != id
                || manifest
                    .permissions
                    .iter()
                    .any(|p| !record.granted.contains(p))
                || self.check_macros(&state, &manifest).is_err()
            {
                continue;
            }
            self.write(&mut state, &manifest, &wasm, record.hash)?;
            changed.push(id);
        }

        drop(state);
        for id in changed {
            self.stop(&id);
        }
        Ok(())
    }

    /// The content of blob `hash`, if this device has it and it is a plausible module.
    fn read_blob(&self, hash: &str) -> Option<Vec<u8>> {
        let file = self.lock_graph().blobs().open_blob(hash).ok()?;
        let mut out = Vec::new();
        file.take(MAX_WASM + 1).read_to_end(&mut out).ok()?;
        (out.len() as u64 <= MAX_WASM).then_some(out)
    }
}
