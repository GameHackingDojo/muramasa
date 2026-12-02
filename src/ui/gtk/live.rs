//! Shared live-refresh plumbing for value views (scan list, scroll list, dbg).
//!
//! Every live view follows the same two-phase pattern:
//!   1. The GTK timer tick collects the rows that need values and sends ONE
//!      batched read task to a dedicated worker thread (never the shared `wt`).
//!   2. The worker runs `mm::read_multi` (one `process_vm_readv`), formats the
//!      results, and stashes them for the next tick to apply on the main thread.
//!
//! The worker is panic-proof (`catch_unwind`) and the busy flag is an RAII
//! guard, so a bad read or a buggy formatter can never permanently freeze a
//! view's refresh — the two failure modes that previously took the scan and
//! scroll lists down with `-` / frozen values.

use gtk4::prelude::{AdjustmentExt, ListBoxRowExt};

pub use kutility::threads::{BusyGuard, Task as WorkerTask, spawn_worker};

/// Index range of rows worth refreshing within a loaded model: the rows the
/// viewport actually shows, plus `PREFETCH_ADD_ROWS` on either side.
///
/// Visibility is read from the list's own geometry rather than estimated from
/// the pixel adjustment. An adjustment only says where the viewport sits
/// relative to the content, which is not the same as which rows are on screen:
/// rows vary in height (a scroll row with an open dropdown), and a model can
/// hold one window of a much longer list (virtual scrolling) whose viewport is
/// pinned to the window top. `row_at_y` answers the question directly, so a
/// caller never has to know which kind of list it is refreshing.
///
/// Falls back to the leading rows when the list has not been allocated yet
/// (`row_at_y` has nothing to hit), where nothing is on screen anyway.
pub fn visible_model_range(model_len: usize, listbox: &gtk4::ListBox, vadj: &gtk4::Adjustment) -> (usize, usize) {
  let top = (vadj.value() - vadj.lower()).max(0.0);
  let bottom = (top + vadj.page_size()).max(top + 1.0) - 1.0;
  let edge = |y: f64| listbox.row_at_y(y as i32).and_then(|row| usize::try_from(row.index()).ok());
  visible_range_from_edges(model_len, edge(top), edge(bottom))
}

/// Turn the viewport's first and last row into the range worth refreshing, with
/// the prefetch margin on either side and the clamp to the model. Separated
/// from the widget query so the policy is testable without a laid-out list.
fn visible_range_from_edges(model_len: usize, first: Option<usize>, last: Option<usize>) -> (usize, usize) {
  use crate::ui::gtk::widgets::lb::model::{PREFETCH_ADD_ROWS, VISIBLE_ROWS};
  match (first, last) {
    (Some(first), Some(last)) => {
      let first = first.min(model_len.saturating_sub(1));
      let last = last.clamp(first, model_len.saturating_sub(1));
      (first.saturating_sub(PREFETCH_ADD_ROWS), (last + 1 + PREFETCH_ADD_ROWS).min(model_len))
    }
    _ => (0, (VISIBLE_ROWS + PREFETCH_ADD_ROWS).min(model_len)),
  }
}

#[cfg(test)]
mod tests {
  use super::{visible_model_range, visible_range_from_edges};
  use crate::ui::gtk::widgets::lb::model::{PREFETCH_ADD_ROWS, VISIBLE_ROWS};

  /// The range must always contain the rows the viewport reports, whatever the
  /// scroll position — the bug this guards against silently dropped the top of
  /// the viewport as the list scrolled and left only the last row refreshed.
  #[test]
  fn the_range_always_covers_the_viewport() {
    for model_len in [1usize, 5, 31, 32, 60, 61, 10_000] {
      for first in 0..model_len {
        let last = (first + VISIBLE_ROWS).min(model_len - 1);
        let (r0, r1) = visible_range_from_edges(model_len, Some(first), Some(last));
        assert!(r0 <= first, "len={model_len} first={first}: range starts at {r0}, above the viewport");
        assert!(r1 > last, "len={model_len} last={last}: range ends at {r1}, inside the viewport");
        assert!(r1 <= model_len, "len={model_len}: range ends past the model at {r1}");
      }
    }
  }

  /// Scrolled to the bottom of a short list, the last page is still refreshed
  /// (the old estimate collapsed to the final row here).
  #[test]
  fn the_bottom_page_is_refreshed_whole() {
    assert_eq!(visible_range_from_edges(32, Some(22), Some(31)), (12, 32));
    assert_eq!(visible_range_from_edges(32, Some(0), Some(9)), (0, 20));
  }

  /// A list shorter than the prefetch margin is refreshed whole, and a list
  /// that has not been laid out yet falls back to the leading rows.
  #[test]
  fn short_and_unlaid_out_lists_fall_back_to_the_leading_rows() {
    assert_eq!(visible_range_from_edges(5, Some(0), Some(4)), (0, 5));
    assert_eq!(visible_range_from_edges(100, None, None), (0, VISIBLE_ROWS + PREFETCH_ADD_ROWS));
    assert_eq!(visible_range_from_edges(3, None, None), (0, 3));
  }

  /// A stale row index from a list mid-rebuild must not widen the range past
  /// the model (the slice indexes the model, so an overrun is a panic).
  #[test]
  fn stale_edges_are_clamped_to_the_model() {
    assert_eq!(visible_range_from_edges(10, Some(40), Some(50)), (0, 10));
    assert_eq!(visible_range_from_edges(10, Some(9), Some(0)), (0, 10));
    assert_eq!(visible_range_from_edges(0, Some(0), Some(0)), (0, 0));
  }

  /// The widget half: a laid-out list reports the rows its viewport really
  /// shows, at the top and scrolled all the way down.
  #[test]
  fn a_laid_out_list_reports_the_rows_its_viewport_shows() {
    use crate::ui::gtk::test_support::run_gtk;
    use gtk4::prelude::*;
    run_gtk(|| {
      let listbox = gtk4::ListBox::new();
      for i in 0..32 {
        let lbl = gtk4::Label::new(Some(&format!("row {i}")));
        lbl.set_size_request(-1, 20);
        listbox.append(&lbl);
      }
      let sw = gtk4::ScrolledWindow::new();
      sw.set_child(Some(&listbox));
      sw.allocate(200, 200, -1, None);
      let vadj = sw.vadjustment();
      assert!(vadj.upper() > vadj.page_size(), "the test list must be scrollable: upper={} page={}", vadj.upper(), vadj.page_size());

      let first = listbox.row_at_y(vadj.value() as i32).unwrap().index() as usize;
      let (r0, r1) = visible_model_range(32, &listbox, &vadj);
      assert!(r0 <= first, "the viewport top row {first} was left out of {r0}..{r1}");

      vadj.set_value(vadj.upper() - vadj.page_size());
      let first = listbox.row_at_y(vadj.value() as i32).unwrap().index() as usize;
      let (r0, r1) = visible_model_range(32, &listbox, &vadj);
      assert_eq!(r1, 32, "the list end was left out of {r0}..{r1}");
      assert!(r0 <= first, "the bottom viewport top row {first} was left out of {r0}..{r1}");
    });
  }
}
