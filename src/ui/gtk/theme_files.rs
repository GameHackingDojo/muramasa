use crate::CONSTS;
use gtk4_themes::CustomTheme;
use parking_lot::RwLock;
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::LazyLock};

pub(crate) static THEME_FILES: LazyLock<RwLock<ThemeFiles>> = LazyLock::new(|| RwLock::new(ThemeFiles::load()));

#[derive(Debug, Clone)]
pub(crate) struct ThemeFiles {
  dir: PathBuf,
  themes: BTreeMap<String, CustomTheme>,
}

impl ThemeFiles {
  pub(crate) fn load() -> Self {
    let dir = CONSTS.conf_dir.join("themes");
    let _ = std::fs::create_dir_all(&dir);
    let mut themes = BTreeMap::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
      for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("css") {
          continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
        match CustomTheme::import_from(&path) {
          Ok(theme) => {
            themes.insert(stem, theme);
          }
          Err(e) => crate::log!("[themes] ignored {}: {e}", path.display()),
        }
      }
    }
    Self { dir, themes }
  }

  pub(crate) fn dir(&self) -> &Path { &self.dir }

  pub(crate) fn names(&self) -> Vec<String> { self.themes.keys().cloned().collect() }

  pub(crate) fn get(&self, name: &str) -> Option<&CustomTheme> { self.themes.get(name) }

  pub(crate) fn reload(&mut self) { *self = Self::load(); }

  pub(crate) fn path_for(&self, name: &str) -> PathBuf { self.dir.join(format!("{}.css", file_stem(name))) }

  pub(crate) fn save(&mut self, name: &str, theme: &CustomTheme) -> Result<String, String> {
    let stem = self.unique_name(name);
    let mut stored = theme.clone();
    stored.name = stem.clone();
    stored.export_to(&self.path_for(&stem)).map_err(|e| e.to_string())?;
    self.themes.insert(stem.clone(), stored);
    Ok(stem)
  }

  pub(crate) fn replace(&mut self, name: &str, theme: &CustomTheme) -> Result<(), String> {
    let mut stored = theme.clone();
    stored.name = name.to_string();
    stored.export_to(&self.path_for(name)).map_err(|e| e.to_string())?;
    self.themes.insert(name.to_string(), stored);
    Ok(())
  }

  pub(crate) fn cache(&mut self, name: &str, theme: &CustomTheme) {
    self.themes.insert(name.to_string(), theme.clone());
  }

  pub(crate) fn import(&mut self, path: &Path) -> Result<String, String> {
    let theme = CustomTheme::import_from(path).map_err(|e| e.to_string())?;
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Custom");
    self.save(name, &theme)
  }

  pub(crate) fn export(&self, name: &str, path: &Path) -> Result<(), String> {
    let theme = self.themes.get(name).ok_or_else(|| format!("Custom theme {name} is not loaded"))?;
    theme.export_to(path).map_err(|e| e.to_string())
  }

  pub(crate) fn create_from_theme(&mut self, name: &str, theme: CustomTheme) -> Result<String, String> { self.save(name, &theme) }

  fn unique_name(&self, name: &str) -> String {
    let base = file_stem(name);
    if !self.themes.contains_key(&base) {
      return base;
    }
    for i in 2..1000 {
      let candidate = format!("{base}-{i}");
      if !self.themes.contains_key(&candidate) {
        return candidate;
      }
    }
    format!("{base}-{}", std::process::id())
  }
}

fn file_stem(name: &str) -> String {
  let stem: String = name
    .trim()
    .chars()
    .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ') { c } else { '_' })
    .collect();
  if stem.is_empty() { "Custom".into() } else { stem }
}
