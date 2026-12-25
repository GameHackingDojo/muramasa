#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
  Added,
  Changed,
  Fixed,
  Removed,
  Security,
}

impl Category {
  #[allow(dead_code)]
  pub(crate) const ALL: [Category; 5] = [Category::Added, Category::Changed, Category::Fixed, Category::Removed, Category::Security];

  pub(crate) fn label(self) -> &'static str {
    match self {
      Category::Added => "Added",
      Category::Changed => "Changed",
      Category::Fixed => "Fixed",
      Category::Removed => "Removed",
      Category::Security => "Security",
    }
  }

  pub(crate) fn css_class(self) -> &'static str {
    match self {
      Category::Added => "changelog-chip-added",
      Category::Changed => "changelog-chip-changed",
      Category::Fixed => "changelog-chip-fixed",
      Category::Removed => "changelog-chip-removed",
      Category::Security => "changelog-chip-security",
    }
  }
}

pub(crate) struct Change {
  pub category: Category,
  pub text: &'static str,
}

pub(crate) struct Release {
  pub version: &'static str,
  pub date: &'static str,
  pub headline: &'static str,
  pub changes: &'static [Change],
}

static RELEASES: &[Release] = &[];

pub(crate) fn releases() -> &'static [Release] {
  RELEASES
}

pub(crate) fn current_version() -> &'static str {
  &crate::CONSTS.version
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::HashSet;

  #[test]
  fn category_labels_and_classes_are_unique() {
    let labels: HashSet<_> = Category::ALL.iter().map(|c| c.label()).collect();
    let classes: HashSet<_> = Category::ALL.iter().map(|c| c.css_class()).collect();
    assert_eq!(labels.len(), Category::ALL.len());
    assert_eq!(classes.len(), Category::ALL.len());
  }

  #[test]
  fn releases_are_well_formed() {
    for release in releases() {
      assert!(!release.version.trim().is_empty());
      assert!(!release.date.trim().is_empty());
      assert!(!release.changes.is_empty(), "release {} has no changes", release.version);
      for change in release.changes {
        assert!(!change.text.trim().is_empty(), "release {} has an empty change", release.version);
      }
    }
  }

  #[test]
  fn releases_are_unique_and_newest_first() {
    let mut seen = HashSet::new();
    for release in releases() {
      assert!(seen.insert(release.version), "duplicate release version {}", release.version);
    }
    for pair in releases().windows(2) {
      assert!(pair[0].date >= pair[1].date, "release {} is older than {} but listed first", pair[0].version, pair[1].version);
    }
  }

  #[test]
  fn current_version_is_known() {
    assert!(!current_version().trim().is_empty());
  }
}
