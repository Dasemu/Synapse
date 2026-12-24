//! Installed modules of a graph: `<graph>/modules/<id>.wasm` plus `<graph>/modules/modules.json`
//! (enabled flag and granted permissions). Which modules are installed syncs with the graph
//! (see `shared`), as does module data (`module_data`); the enabled flag is per device.

use crate::host::{self, Running};
use crate::manifest::{Manifest, Permission};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use synapse_core::Graph;
use wasmi::{Engine, Module};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub(crate) enabled: bool,
    pub(crate) granted: Vec<Permission>,
    /// blake3 of the installed file; `None` if installed before modules were shared.
    #[serde(default)]
    pub(crate) hash: Option<String>,
}

/// An installed module as the app sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInfo {
    pub manifest: Manifest,
    pub enabled: bool,
    /// Size of the `.wasm` file in bytes.
    pub size: u64,
}

struct Loaded {
    manifest: Manifest,
    module: Module,
    running: Option<Running>,
}

pub struct Registry {
    dir: PathBuf,
    pub(crate) graph: Arc<Mutex<Graph>>,
    engine: Engine,
    /// Serialises installs and the state file.
    state: Mutex<BTreeMap<String, Entry>>,
    /// One lock per module so a slow module does not block the others.
    loaded: Mutex<HashMap<String, Arc<Mutex<Option<Loaded>>>>>,
}

fn state_path(dir: &Path) -> PathBuf {
    dir.join("modules.json")
}

impl Registry {
    /// Opens the registry of the graph directory `graph_dir` (creating `modules/` lazily).
    pub fn open(graph_dir: &Path, graph: Arc<Mutex<Graph>>) -> Self {
        let dir = graph_dir.join("modules");
        let state = std::fs::read(state_path(&dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            dir,
            graph,
            engine: host::engine(),
            state: Mutex::new(state),
            loaded: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn wasm_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.wasm"))
    }

    pub(crate) fn save(&self, state: &BTreeMap<String, Entry>) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join("modules.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(state)?)?;
        std::fs::rename(tmp, state_path(&self.dir))?;
        Ok(())
    }

    pub(crate) fn lock_state(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Entry>> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn slot(&self, id: &str) -> Arc<Mutex<Option<Loaded>>> {
        self.loaded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(id.to_string())
            .or_default()
            .clone()
    }

    /// Validates a module file without installing it: manifest and WebAssembly.
    pub fn inspect(&self, wasm: &[u8]) -> Result<Manifest> {
        let manifest = Manifest::from_wasm(wasm)?;
        host::compile(&self.engine, wasm)?;
        Ok(manifest)
    }

    /// Installs or updates a module, here and (through sync) on every device of the graph.
    /// `granted` must contain every permission the manifest asks for (the user saw and
    /// accepted them). An update keeps the enabled flag.
    pub fn install(&self, wasm: &[u8], granted: &[Permission]) -> Result<ModuleInfo> {
        let manifest = self.inspect(wasm)?;
        if let Some(p) = manifest.permissions.iter().find(|p| !granted.contains(p)) {
            return Err(Error::Denied(format!(
                "permission {} was not granted",
                p.as_str()
            )));
        }
        let mut state = self.lock_state();
        self.check_macros(&state, &manifest)?;
        let hash = self.publish(&manifest, wasm)?;
        let enabled = self.write(&mut state, &manifest, wasm, hash)?;
        // Never wait for a module slot while holding the state lock: `call` takes them in
        // the opposite order.
        drop(state);
        // Drop a running older version.
        self.stop(&manifest.id);
        Ok(ModuleInfo {
            manifest,
            enabled,
            size: wasm.len() as u64,
        })
    }

    /// A block macro belongs to one module: another installed module claiming the same name
    /// would silently receive (and could spoof) its blocks.
    pub(crate) fn check_macros(
        &self,
        state: &BTreeMap<String, Entry>,
        manifest: &Manifest,
    ) -> Result<()> {
        for other in self.list_locked(state) {
            if other.manifest.id == manifest.id {
                continue;
            }
            if let Some(m) = manifest
                .macros
                .iter()
                .find(|m| other.manifest.macros.contains(m))
            {
                return Err(Error::Invalid(format!(
                    "the macro {{{{{m}}}}} is already used by the module {}",
                    other.manifest.name
                )));
            }
        }
        Ok(())
    }

    /// Writes the module file and its state entry. Returns the enabled flag.
    pub(crate) fn write(
        &self,
        state: &mut BTreeMap<String, Entry>,
        manifest: &Manifest,
        wasm: &[u8],
        hash: String,
    ) -> Result<bool> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.wasm_path(&manifest.id);
        let tmp = path.with_extension("wasm.tmp");
        std::fs::write(&tmp, wasm)?;
        std::fs::rename(&tmp, &path)?;
        let enabled = state.get(&manifest.id).is_none_or(|e| e.enabled);
        state.insert(
            manifest.id.clone(),
            Entry {
                enabled,
                granted: manifest.permissions.clone(),
                hash: Some(hash),
            },
        );
        self.save(state)?;
        Ok(enabled)
    }

    /// Installed modules, by name. A module whose file is missing or broken is skipped.
    pub fn list(&self) -> Vec<ModuleInfo> {
        let state = self.lock_state().clone();
        self.list_locked(&state)
    }

    /// Whether the graph already holds data for module `id` (synced from another device or
    /// left by an earlier install): a module installed under that id can read it.
    pub fn has_data(&self, id: &str) -> Result<bool> {
        let g = self.graph.lock().unwrap_or_else(|p| p.into_inner());
        Ok(g.module_data_usage(id)?.0 > 0)
    }

    pub(crate) fn list_locked(&self, state: &BTreeMap<String, Entry>) -> Vec<ModuleInfo> {
        let mut out: Vec<ModuleInfo> = state
            .iter()
            .filter_map(|(id, e)| {
                let bytes = std::fs::read(self.wasm_path(id)).ok()?;
                let manifest = Manifest::from_wasm(&bytes).ok()?;
                (&manifest.id == id).then_some(ModuleInfo {
                    manifest,
                    enabled: e.enabled,
                    size: bytes.len() as u64,
                })
            })
            .collect();
        out.sort_by_key(|m| m.manifest.name.to_lowercase());
        out
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let mut state = self.lock_state();
        let e = state
            .get_mut(id)
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        e.enabled = enabled;
        self.save(&state)?;
        drop(state);
        if !enabled {
            self.stop(id);
        }
        Ok(())
    }

    /// Removes the module from every device of the graph. Its data is deleted too only when
    /// `delete_data`.
    pub fn uninstall(&self, id: &str, delete_data: bool) -> Result<()> {
        let mut state = self.lock_state();
        if !state.contains_key(id) {
            return Err(Error::NotFound(id.to_string()));
        }
        // Under the state lock, so a concurrent `reconcile` cannot bring it back.
        self.unpublish(id)?;
        state.remove(id);
        self.save(&state)?;
        drop(state);
        self.stop(id);
        let _ = std::fs::remove_file(self.wasm_path(id));
        if delete_data {
            self.graph
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear_module_data(id)?;
        }
        Ok(())
    }

    /// Drops the running instance (its in-memory state, such as unlocked keys, is lost).
    pub fn stop(&self, id: &str) {
        // Release the map before waiting for a busy module, so other modules keep working.
        let slot = self
            .loaded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
            .cloned();
        if let Some(slot) = slot {
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
    }

    /// Drops every running instance.
    pub fn stop_all(&self) {
        let slots: Vec<_> = self
            .loaded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        for s in slots {
            *s.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
    }

    /// Sends a request to an enabled module, starting it if needed. If the module traps, its
    /// instance is discarded and the error returned.
    pub fn call(&self, id: &str, request: &Value) -> Result<Value> {
        let entry = self
            .lock_state()
            .get(id)
            .cloned()
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        if !entry.enabled {
            return Err(Error::Invalid(format!("module {id} is disabled")));
        }
        let slot = self.slot(id);
        let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
        // Disabled or removed while we waited for the slot: do not start it again.
        let entry = match self.lock_state().get(id) {
            Some(e) if e.enabled => e.clone(),
            _ => {
                *guard = None;
                return Err(Error::Invalid(format!("module {id} is disabled")));
            }
        };
        if guard.is_none() {
            let bytes = std::fs::read(self.wasm_path(id))?;
            let manifest = Manifest::from_wasm(&bytes)?;
            if manifest.id != id {
                return Err(Error::Invalid("module file does not match its id".into()));
            }
            // Permissions are the ones granted at install time (a file swapped behind our back
            // cannot gain more).
            if manifest
                .permissions
                .iter()
                .any(|p| !entry.granted.contains(p))
            {
                return Err(Error::Denied(
                    "module asks for permissions not granted".into(),
                ));
            }
            let module = host::compile(&self.engine, &bytes)?;
            *guard = Some(Loaded {
                manifest,
                module,
                running: None,
            });
        }
        let loaded = guard.as_mut().expect("loaded");
        if loaded.running.is_none() {
            loaded.running = Some(Running::start(
                &self.engine,
                &loaded.module,
                loaded.manifest.clone(),
                self.graph.clone(),
            )?);
        }
        let result = loaded.running.as_mut().expect("running").request(request);
        if matches!(result, Err(Error::Module(_))) {
            loaded.running = None;
        }
        result
    }
}
