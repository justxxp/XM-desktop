//! JSON key/value files for lists, settings, queue and history.

use lx_core::{bail, Result};
use serde_json::Value;
use std::path::PathBuf;

pub struct Store {
    dir: PathBuf,
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 64 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl Store {
    pub fn new(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn get(&self, key: &str) -> Result<Value> {
        if !valid_key(key) {
            bail!("bad store key");
        }
        match std::fs::read(self.dir.join(format!("{key}.json"))) {
            Ok(b) => Ok(serde_json::from_slice(&b).unwrap_or(Value::Null)),
            Err(_) => Ok(Value::Null),
        }
    }

    /// Writes atomically (temp file + rename).
    pub fn set(&self, key: &str, value: &Value) -> Result<()> {
        if !valid_key(key) {
            bail!("bad store key");
        }
        let path = self.dir.join(format!("{key}.json"));
        let tmp = self.dir.join(format!(".{key}.json.tmp"));
        std::fs::write(&tmp, serde_json::to_vec(value)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    /// All persisted keys (skips temp files). Used by export/import of user data.
    pub fn keys(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.ends_with(".json") || name.starts_with('.') {
                continue;
            }
            out.push(name.trim_end_matches(".json").to_string());
        }
        out.sort();
        Ok(out)
    }
}
