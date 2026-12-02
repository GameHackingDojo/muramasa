//! The assistant's own settings file.
//!
//! Secrets do not belong in `muramasa.conf`: that file is exported, shared and
//! pasted into bug reports.  A key kept here stays with the machine, and the
//! environment overrides let a user run the assistant from a shell without
//! writing the key to disk at all.

use black_box::assistant::{Mode, catalog};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) const DEFAULT_PROVIDER_ID: &str = catalog::DEFAULT_PROVIDER_ID;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AssistantConfig {
  pub base_url: String,
  pub api_key: String,
  pub provider: String,
  pub model: String,
  pub mode: Mode,
  pub rules: String,
  pub temperature: f32,
  pub timeout_secs: u64,
  pub allow_writes: bool,
}

impl Default for AssistantConfig {
  fn default() -> Self {
    let provider = catalog::default_provider();
    let model = provider.models.first().map(|m| m.id.clone()).unwrap_or_default();
    Self { base_url: provider.base_url, api_key: String::new(), provider: provider.id, model, mode: Mode::Chat, rules: String::new(), temperature: 0.2, timeout_secs: 120, allow_writes: false }
  }
}

impl AssistantConfig {
  pub(crate) fn path() -> PathBuf {
    crate::CONSTS.conf_dir.join("assistant.conf")
  }

  /// Read the file, apply environment overrides, and fall back to defaults on
  /// anything unreadable.  A broken settings file must not stop the window from
  /// opening; it is reported and replaced by the defaults in memory.
  pub(crate) fn load() -> Self {
    let path = Self::path();
    let mut config: Self = match std::fs::read_to_string(&path) {
      Ok(text) => match ron::from_str(&text) {
        Ok(c) => c,
        Err(e) => {
          crate::log!("[ai] cannot parse {}: {e}; using defaults", path.display());
          Self::default()
        }
      },
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
      Err(e) => {
        crate::log!("[ai] cannot read {}: {e}; using defaults", path.display());
        Self::default()
      }
    };
    config.apply_env();
    let providers = crate::CONSTS.conf_dir.join("providers");
    config.reconcile(&catalog::Catalog::load(Some(providers.as_path())));
    config
  }

  /// Write the file, creating the config directory first.
  pub(crate) fn save(&self) -> Result<(), String> {
    Self::write_to(self, &Self::path())
  }

  pub(crate) fn write_to(&self, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent()
      && let Err(e) = std::fs::create_dir_all(dir)
    {
      return Err(format!("cannot create {}: {e}", dir.display()));
    }
    let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).map_err(|e| format!("cannot encode the assistant settings: {e}"))?;
    let tmp = path.with_extension("conf.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
  }

  fn reconcile(&mut self, catalog: &catalog::Catalog) {
    if catalog.provider(&self.provider).is_none() {
      let provider = catalog::default_provider();
      self.provider = provider.id;
      self.base_url = provider.base_url;
      self.model = provider.models.first().map(|m| m.id.clone()).unwrap_or_default();
    }
  }

  fn apply_env(&mut self) {
    if let Some(v) = env("MURAMASA_AI_BASE_URL") {
      self.base_url = v;
    }
    if let Some(v) = env("MURAMASA_AI_API_KEY") {
      self.api_key = v;
    }
    if let Some(v) = env("MURAMASA_AI_PROVIDER") {
      self.provider = v;
    }
    if let Some(v) = env("MURAMASA_AI_MODEL") {
      self.model = v;
    }
    if let Some(v) = env("MURAMASA_AI_MODE")
      && let Some(mode) = Mode::parse(&v)
    {
      self.mode = mode;
    }
    if let Some(v) = env("MURAMASA_AI_RULES") {
      self.rules = v;
    }
    if let Some(v) = env("MURAMASA_AI_TEMPERATURE")
      && let Ok(t) = v.parse::<f32>()
    {
      self.temperature = t;
    }
    if let Some(v) = env("MURAMASA_AI_TIMEOUT")
      && let Ok(t) = v.parse::<u64>()
    {
      self.timeout_secs = t;
    }
    if let Some(v) = env("MURAMASA_AI_ALLOW_WRITES")
      && let Ok(b) = v.parse::<bool>()
    {
      self.allow_writes = b;
    }
  }
}

fn env(name: &str) -> Option<String> {
  std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn defaults_keep_writes_off() {
    let c = AssistantConfig::default();
    assert!(!c.allow_writes);
    assert_eq!(c.provider, DEFAULT_PROVIDER_ID);
    assert_eq!(c.base_url, catalog::default_provider().base_url);
    assert_eq!(c.mode, Mode::Chat);
  }

  #[test]
  fn a_config_round_trips_through_ron() {
    let c = AssistantConfig { api_key: "secret".into(), model: "m".into(), mode: Mode::Agent, rules: "Use CE templates.\nDo not guess addresses.".into(), allow_writes: true, ..AssistantConfig::default() };
    let text = ron::ser::to_string_pretty(&c, ron::ser::PrettyConfig::default()).unwrap();
    let back: AssistantConfig = ron::from_str(&text).unwrap();
    assert_eq!(back.api_key, "secret");
    assert_eq!(back.model, "m");
    assert_eq!(back.mode, Mode::Agent);
    assert_eq!(back.rules, "Use CE templates.\nDo not guess addresses.");
    assert!(back.allow_writes);
  }

  #[test]
  fn a_partial_config_uses_defaults() {
    let c: AssistantConfig = ron::from_str("(model: \"custom\")").unwrap();
    assert_eq!(c.model, "custom");
    assert_eq!(c.base_url, catalog::default_provider().base_url);
    assert_eq!(c.timeout_secs, 120);
    assert_eq!(c.mode, Mode::Chat);
    assert_eq!(c.rules, "");
    assert!(!c.allow_writes);
  }

  #[test]
  fn a_removed_provider_is_reconciled_to_the_default() {
    let catalog = catalog::Catalog::load(None);
    let mut c = AssistantConfig { provider: "removed-provider".into(), model: "removed/model".into(), base_url: "removed".into(), ..AssistantConfig::default() };
    c.reconcile(&catalog);
    assert_eq!(c.provider, DEFAULT_PROVIDER_ID);
    assert_eq!(c.base_url, catalog::default_provider().base_url);
    assert_eq!(c.model, catalog::default_provider().models.first().unwrap().id);
  }

  #[test]
  fn an_auto_saved_config_round_trips_without_touching_the_real_file() {
    let dir = std::env::temp_dir().join(format!("muramasa-assistant-config-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("assistant.conf");
    let config = AssistantConfig { rules: "- Use CE templates.\n- Show proof of writes.".into(), mode: Mode::Agent, allow_writes: true, ..AssistantConfig::default() };
    config.write_to(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let back: AssistantConfig = ron::from_str(&text).unwrap();
    assert_eq!(back.rules, config.rules);
    assert_eq!(back.mode, Mode::Agent);
    assert!(back.allow_writes);
    assert!(!dir.join("assistant.conf.tmp").exists());
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn mode_names_are_recognised() {
    assert_eq!(Mode::parse(" act "), Some(Mode::Agent));
    assert_eq!(Mode::parse("ASK"), Some(Mode::Chat));
    assert_eq!(Mode::parse(" agent "), Some(Mode::Agent));
    assert_eq!(Mode::parse("CHAT"), Some(Mode::Chat));
    assert_eq!(Mode::parse("nonsense"), None);
  }
}
