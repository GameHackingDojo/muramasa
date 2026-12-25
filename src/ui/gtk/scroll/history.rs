use crate::ui::gtk::scroll::ScrollEntry;
use std::sync::{
  Mutex,
  atomic::{AtomicBool, Ordering},
};

const LIMIT: usize = 64;

/// Undo for the scroll list.
///
/// The list already has one writer for every change (`persist`). This owner
/// watches that writer instead of asking each mutation site to remember to
/// push a snapshot, so a new mutating path gets undo for free.
pub(crate) struct ScrollHistory {
  undo: Mutex<Vec<Vec<ScrollEntry>>>,
  last: Mutex<Option<(String, Vec<ScrollEntry>)>>,
  restoring: AtomicBool,
}

impl ScrollHistory {
  pub(crate) fn new() -> Self {
    Self { undo: Mutex::new(Vec::new()), last: Mutex::new(None), restoring: AtomicBool::new(false) }
  }

  /// Expansion is view state: it is stored in the entry, but toggling it must
  /// not create an undo step. Normalising it here keeps undo about data.
  fn signature(entries: &[ScrollEntry]) -> String {
    let normalised: Vec<ScrollEntry> = entries
      .iter()
      .cloned()
      .map(|mut e| {
        e.expanded = true;
        e
      })
      .collect();
    ron::ser::to_string(&normalised).unwrap_or_default()
  }

  pub(crate) fn observe(&self, entries: &[ScrollEntry]) {
    let signature = Self::signature(entries);
    if self.restoring.load(Ordering::Relaxed) {
      // Adopt the restored state as the new baseline without recording it.
      *self.last.lock().unwrap() = Some((signature, entries.to_vec()));
      return;
    }
    let mut last = self.last.lock().unwrap();
    if last.as_ref().is_some_and(|(old, _)| *old == signature) {
      return;
    }
    if let Some(previous) = last.replace((signature, entries.to_vec())) {
      let mut stack = self.undo.lock().unwrap();
      stack.push(previous.1);
      if stack.len() > LIMIT {
        stack.remove(0);
      }
    }
  }

  /// Take the previous entry set and suspend recording until
  /// [`Self::end_undo`], so restoring does not become a new undo step.
  pub(crate) fn begin_undo(&self) -> Option<Vec<ScrollEntry>> {
    let previous = self.undo.lock().unwrap().pop()?;
    *self.last.lock().unwrap() = Some((Self::signature(&previous), previous.clone()));
    self.restoring.store(true, Ordering::Relaxed);
    Some(previous)
  }

  pub(crate) fn end_undo(&self) {
    self.restoring.store(false, Ordering::Relaxed);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn can_undo(history: &ScrollHistory) -> bool {
    !history.undo.lock().unwrap().is_empty()
  }

  fn entry(id: u64, name: &str) -> ScrollEntry {
    let mut e = ScrollEntry::default();
    e.id = id;
    e.name = name.into();
    e
  }

  #[test]
  fn the_first_persist_is_a_baseline_not_an_undo_step() {
    let history = ScrollHistory::new();
    history.observe(&[entry(1, "one")]);
    history.observe(&[entry(1, "one")]);
    assert!(!can_undo(&history));
  }

  #[test]
  fn a_data_change_records_one_step_and_undo_restores_it() {
    let history = ScrollHistory::new();
    let before = [entry(1, "one")];
    history.observe(&before);
    history.observe(&[entry(1, "two"), entry(2, "new")]);
    assert!(can_undo(&history));
    let restored = history.begin_undo().expect("one step is available");
    history.end_undo();
    assert_eq!(restored.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["one"]);
    history.observe(&restored);
    assert!(!can_undo(&history), "undo must not record itself");
  }

  #[test]
  fn expand_collapse_does_not_create_an_undo_step() {
    let history = ScrollHistory::new();
    let mut e = entry(1, "one");
    history.observe(&[e.clone()]);
    e.expanded = false;
    history.observe(&[e]);
    assert!(!can_undo(&history));
  }

  #[test]
  fn history_is_bounded() {
    let history = ScrollHistory::new();
    history.observe(&[entry(0, "start")]);
    for i in 1..=LIMIT + 5 {
      history.observe(&[entry(i as u64, "changed")]);
    }
    assert_eq!(history.undo.lock().unwrap().len(), LIMIT);
  }
}
