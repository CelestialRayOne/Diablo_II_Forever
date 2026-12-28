//! The mods a player turned off or moved in the load order, kept beside them. The client writes the file, and the server
//! reads it too.

use std::{collections::BTreeMap, fs, io, path::Path};

use serde_json::{Map, Value};

/// Filename inside `<mods_dir>` storing per-mod enable/disable overrides.
pub const STATE_FILE_NAME: &str = "mods-state.json";
const STATE_SCHEMA_VERSION: u64 = 1;

/// Persisted per-mod enable/disable and load-order overrides stored in `<mods_dir>/mods-state.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PersistedModsState {
    pub enabled: BTreeMap<String, bool>,
    pub load_order: BTreeMap<String, i32>,
}

impl PersistedModsState {
    /// Parses a `mods-state.json` document into [`PersistedModsState`].
    pub fn from_json_str(input: &str) -> Result<Self, String> {
        let root: Value =
            serde_json::from_str(input).map_err(|e| format!("invalid {STATE_FILE_NAME}: {e}"))?;
        let obj = root
            .as_object()
            .ok_or_else(|| format!("invalid {STATE_FILE_NAME}: root must be a JSON object"))?;
        if let Some(ver) = obj.get("version").and_then(Value::as_u64) {
            if ver != STATE_SCHEMA_VERSION {
                return Err(format!(
                    "unsupported {STATE_FILE_NAME} version {ver} (expected {STATE_SCHEMA_VERSION})"
                ));
            }
        }
        let mut enabled = BTreeMap::new();
        if let Some(map_val) = obj.get("enabled") {
            let map = map_val.as_object().ok_or_else(|| {
                format!("invalid {STATE_FILE_NAME}: 'enabled' must be an object")
            })?;
            for (k, v) in map {
                let flag = v.as_bool().ok_or_else(|| {
                    format!("invalid {STATE_FILE_NAME}: enabled['{k}'] must be a boolean")
                })?;
                enabled.insert(k.clone(), flag);
            }
        }
        let mut load_order = BTreeMap::new();
        if let Some(order_val) = obj.get("load_order") {
            let map = order_val.as_object().ok_or_else(|| {
                format!("invalid {STATE_FILE_NAME}: 'load_order' must be an object")
            })?;
            for (k, v) in map {
                let raw = v.as_i64().ok_or_else(|| {
                    format!("invalid {STATE_FILE_NAME}: load_order['{k}'] must be an integer")
                })?;
                let order = i32::try_from(raw).map_err(|_| {
                    format!("invalid {STATE_FILE_NAME}: load_order['{k}'] out of i32 range")
                })?;
                load_order.insert(k.clone(), order);
            }
        }
        Ok(Self {
            enabled,
            load_order,
        })
    }

    /// Serializes [`PersistedModsState`] as pretty-printed JSON.
    pub fn to_json_pretty(&self) -> Result<String, String> {
        let mut enabled_map = Map::new();
        for (k, v) in &self.enabled {
            enabled_map.insert(k.clone(), Value::Bool(*v));
        }
        let mut root = Map::new();
        root.insert(
            "version".to_owned(),
            Value::Number(STATE_SCHEMA_VERSION.into()),
        );
        root.insert("enabled".to_owned(), Value::Object(enabled_map));
        if !self.load_order.is_empty() {
            let mut order_map = Map::new();
            for (k, &v) in &self.load_order {
                order_map.insert(k.clone(), Value::Number(v.into()));
            }
            root.insert("load_order".to_owned(), Value::Object(order_map));
        }
        serde_json::to_string_pretty(&Value::Object(root))
            .map_err(|e| format!("failed to serialize {STATE_FILE_NAME}: {e}"))
    }
}

/// Loads `<mods_dir>/mods-state.json`, returning default empty overrides if absent.
pub fn load_state(mods_dir: &Path) -> Result<PersistedModsState, String> {
    let path = mods_dir.join(STATE_FILE_NAME);
    match fs::read_to_string(&path) {
        Ok(raw) => PersistedModsState::from_json_str(&raw),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(PersistedModsState::default()),
        Err(err) => Err(format!("failed to read {}: {err}", path.display())),
    }
}
