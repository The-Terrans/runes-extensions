//! Persisted UI settings under the `"tui"` key of `~/.runes/config.json`.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiConfig {
    pub show_thinking: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            show_thinking: true,
        }
    }
}

pub fn path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".runes").join("config.json")
}

/// Read `"tui"` settings from `path`. Missing or unreadable files fall back to defaults.
pub fn load(path: &Path) -> UiConfig {
    let Ok(raw) = fs::read_to_string(path) else {
        return UiConfig::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return UiConfig::default();
    };
    UiConfig {
        show_thinking: v["tui"]["show_thinking"].as_bool().unwrap_or(true),
    }
}

/// Update only `"tui"` inside `path`, keeping every other key intact.
pub fn save(path: &Path, cfg: &UiConfig) -> Result<()> {
    let mut root: Value = match fs::read_to_string(path) {
        Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
            .with_context(|| format!("parsing {}", path.display()))?,
        Ok(_) => Value::Object(Map::new()),
        Err(e) if e.kind() == ErrorKind::NotFound => Value::Object(Map::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let Some(obj) = root.as_object_mut() else {
        bail!("{} must contain a JSON object", path.display());
    };
    let tui = obj
        .entry("tui")
        .or_insert_with(|| Value::Object(Map::new()));
    if !tui.is_object() {
        *tui = Value::Object(Map::new());
    }
    tui["show_thinking"] = json!(cfg.show_thinking);

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let body = format!("{}\n", serde_json::to_string_pretty(&root)?);
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    fs::write(&tmp, body).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("updating {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_show_thinking_and_preserves_other_keys_on_save() {
        let dir = std::env::temp_dir().join(format!("runes-tui-cfg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let p = dir.join("config.json");

        assert!(load(&p).show_thinking);

        fs::create_dir_all(&dir).unwrap();
        fs::write(&p, r#"{"ui":["runes-tui"],"model":"openrouter/free"}"#).unwrap();
        assert!(load(&p).show_thinking);

        save(&p, &UiConfig { show_thinking: false }).unwrap();
        assert!(!load(&p).show_thinking);

        let saved: Value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(saved["ui"], json!(["runes-tui"]));
        assert_eq!(saved["model"], "openrouter/free");
        assert_eq!(saved["tui"]["show_thinking"], false);

        save(&p, &UiConfig { show_thinking: true }).unwrap();
        assert!(load(&p).show_thinking);

        let _ = fs::remove_dir_all(&dir);
    }
}
