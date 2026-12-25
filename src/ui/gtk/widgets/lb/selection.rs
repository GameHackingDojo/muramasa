//! Shared multi-select handling for virtual-scrolling listbox views.
//!
//! Selection is tracked by a unique per-row key (address, id, ...) so it
//! survives window swaps: whenever the model changes (a virtual window slides
//! in or out, a refresh re-loads rows, ...) [`ListSelection`] re-applies the
//! `SELECTED` state flag to every loaded row whose key is selected — the row is
//! remembered no matter how far the user scrolls. The GtkListBox stays in
//! `SelectionMode::None` and all selection input is handled by this component:
//! plain click selects, Ctrl+click toggles, Shift+click extends from the
//! anchor, and optional keyboard navigation (Up/Down/Shift+Up/Down, PageUp/
//! PageDown, Ctrl+A when `allow_select_all`).

use super::model::{Model, VISIBLE_ROWS};
use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;
use std::{cell::RefCell, collections::HashSet, rc::Rc};

/// Selection mode for a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelectMode {
  /// No selection at all.
  None,
  /// At most one row selected.
  #[allow(dead_code)] // used by later list migrations (modules, symbols, ...)
  Single,
  /// Multiple rows selected (Ctrl/Shift aware).
  Multi,
}

/// Per-list configuration for selection handling.
pub struct ListSetup {
  pub mode: SelectMode,
  /// Unique key of a row: `(model_index, row_object) -> Some(key)`.
  /// Return `None` for rows that cannot participate in selection.
  pub key_of: Rc<dyn Fn(usize, &glib::Object) -> Option<u64>>,
  /// Enable keyboard navigation (Up/Down/Shift+Up/Down/PageUp/PageDown/Ctrl+A).
  pub keyboard: bool,
  /// Allow Ctrl+A to select every currently loaded row.
  pub allow_select_all: bool,
}

/// A handle that ties selection behaviour to a listbox+model pair.
///
/// Callers keep the returned `Rc` alive and can query/clear the selection.
/// GTK signal handlers hold their own strong references, so the component
/// lives as long as the list is in use even if the caller drops its handle.
pub struct ListSelection {
  setup: ListSetup,
  model: Model,
  listbox: gtk::ListBox,
  keys: RefCell<Vec<u64>>,
  anchor: RefCell<Option<u64>>,
  cursor: RefCell<Option<u64>>,
  scroll_by_rows: Option<Rc<dyn Fn(i64) -> bool>>,
  changed: RefCell<Vec<Rc<dyn Fn()>>>,
  activated: RefCell<Vec<Rc<dyn Fn(u64)>>>,
}

impl ListSelection {
  /// Attach selection behaviour to `listbox`/`model`.
  ///
  /// `scroll_by_rows` — optional callback that scrolls the underlying list by a
  /// signed row delta and returns `true` if the position actually moved. Used by
  /// keyboard navigation to slide the virtual window when the cursor reaches its
  /// edge. When absent, keyboard navigation is confined to the loaded window.
  pub fn attach(
    listbox: &gtk::ListBox,
    model: &Model,
    setup: ListSetup,
    scroll_by_rows: Option<Rc<dyn Fn(i64) -> bool>>,
  ) -> Rc<ListSelection> {
    let mode = setup.mode;
    let keyboard = setup.keyboard;

    let this = Rc::new(ListSelection {
      setup,
      model: model.clone(),
      listbox: listbox.clone(),
      keys: RefCell::new(Vec::new()),
      anchor: RefCell::new(None),
      cursor: RefCell::new(None),
      scroll_by_rows,
      changed: RefCell::new(Vec::new()),
      activated: RefCell::new(Vec::new()),
    });
    this.listbox.set_can_focus(true);
    // This component owns all selection (see module docs); the ListBox must
    // not keep a native selection that would re-highlight window rows on
    // virtual-scroll model swaps.
    this.listbox.set_selection_mode(gtk::SelectionMode::None);

    if mode != SelectMode::None {
      let t = Rc::clone(&this);
      let click = gtk::GestureClick::new();
      click.set_button(gtk::gdk::BUTTON_PRIMARY);
      click.connect_pressed(move |g, n_press, _x, y| t.on_click(g, n_press, y));
      this.listbox.add_controller(click);

      if keyboard {
        let t = Rc::clone(&this);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_k, keyval, _code, state| t.on_key(keyval, state));
        this.listbox.add_controller(keys);
      }
    }

    // Re-sync the SELECTED flags whenever the model changes (window slides,
    // refresh, new result set) — the selection keys survive the change, so a
    // previously selected row re-highlights as soon as it re-enters the window.
    let t = Rc::clone(&this);
    model.connect_items_changed(move |_, _, _, _| t.sync());

    this
  }

  /// Currently selected keys (in selection order).
  #[allow(dead_code)] // consumed by later list migrations (e.g. select-all ops)
  pub fn selected_keys(&self) -> Vec<u64> {
    self.keys.borrow().clone()
  }

  /// Drop the whole selection.
  pub fn clear(&self) {
    self.keys.borrow_mut().clear();
    *self.anchor.borrow_mut() = None;
    *self.cursor.borrow_mut() = None;
    self.sync();
  }

  /// Select exactly one row by key.
  #[allow(dead_code)] // used by later list migrations (jump-to / single-select)
  pub fn set_selected(&self, key: u64) {
    self.select_key(key, false);
  }

  pub fn connect_changed(&self, callback: Rc<dyn Fn()>) {
    self.changed.borrow_mut().push(callback);
  }

  pub fn connect_activate(&self, callback: Rc<dyn Fn(u64)>) {
    self.activated.borrow_mut().push(callback);
  }

  pub fn set_selection(&self, keys: &[u64]) {
    *self.keys.borrow_mut() = keys.to_vec();
    *self.anchor.borrow_mut() = keys.last().copied();
    *self.cursor.borrow_mut() = keys.last().copied();
    self.sync();
  }

  /// Apply the `SELECTED` state flag to every loaded row whose key is selected.
  fn sync(&self) {
    let set: HashSet<u64> = self.keys.borrow().iter().copied().collect();
    let n = self.model.len();
    for i in 0..n {
      let selected = self
        .model
        .item(i as u32)
        .and_then(|item| (self.setup.key_of)(i, &item))
        .is_some_and(|k| set.contains(&k));
      if let Some(row) = self.listbox.row_at_index(i as i32) {
        // Rows must never take keyboard focus themselves: navigation lives on
        // the listbox-level EventControllerKey, and a focused row would draw a
        // stray focus highlight after grab_focus()/window swaps.
        row.set_can_focus(false);
        if selected {
          row.set_state_flags(gtk::StateFlags::SELECTED, false);
        } else {
          row.unset_state_flags(gtk::StateFlags::SELECTED);
        }
      }
    }
    let callbacks = self.changed.borrow().clone();
    for callback in callbacks {
      callback();
    }
  }

  /// Key of the row at `idx`, if any.
  fn row_key(&self, idx: usize) -> Option<u64> {
    self.model.item(idx as u32).and_then(|item| (self.setup.key_of)(idx, &item))
  }

  pub fn key_at(&self, idx: usize) -> Option<u64> {
    self.row_key(idx)
  }

  /// Index of the first loaded row whose key matches `key`.
  fn key_index(&self, key: u64) -> Option<usize> {
    (0..self.model.len()).find(|&i| self.row_key(i) == Some(key))
  }

  /// Primary-button click handling: plain/Ctrl/Shift, ignoring double-clicks
  /// (those are handled by the caller's `row-activated`).
  fn on_click(&self, g: &gtk::GestureClick, n_press: i32, y: f64) {
    if n_press == 2 {
      let Some(row) = self.listbox.row_at_y(y as i32) else { return };
      let Some(key) = self.row_key(row.index() as usize) else { return };
      let callbacks = self.activated.borrow().clone();
      for callback in callbacks {
        callback(key);
      }
      return;
    }
    if n_press != 1 || self.setup.mode == SelectMode::None {
      return;
    }
    let Some(row) = self.listbox.row_at_y(y as i32) else { return };
    let idx = row.index() as usize;
    let Some(key) = self.row_key(idx) else { return };
    self.listbox.grab_focus();
    let shift = g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
    let ctrl = g.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK);

    let mut keys = self.keys.borrow_mut();
    match self.setup.mode {
      SelectMode::None => return,
      SelectMode::Single => {
        *keys = vec![key];
        *self.anchor.borrow_mut() = Some(key);
      }
      SelectMode::Multi if shift => {
        // Extend from the anchor to the clicked row by list order. The anchor
        // must still be in the loaded window; otherwise fall back to plain.
        let mut sel = Vec::new();
        if let Some(a_key) = *self.anchor.borrow()
          && let Some(a_idx) = self.key_index(a_key)
        {
          let (lo, hi) = if a_idx <= idx { (a_idx, idx) } else { (idx, a_idx) };
          for j in lo..=hi {
            if let Some(k) = self.row_key(j) {
              sel.push(k);
            }
          }
        } else {
          sel.push(key);
        }
        *keys = sel;
        *self.anchor.borrow_mut() = Some(key);
      }
      SelectMode::Multi if ctrl => {
        if let Some(pos) = keys.iter().position(|k| *k == key) {
          keys.remove(pos);
        } else {
          keys.push(key);
        }
        *self.anchor.borrow_mut() = Some(key);
      }
      SelectMode::Multi => {
        *keys = vec![key];
        *self.anchor.borrow_mut() = Some(key);
      }
    }
    *self.cursor.borrow_mut() = Some(key);
    drop(keys);
    self.sync();
  }

  /// Keyboard navigation entry point.
  fn on_key(&self, keyval: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> gtk::glib::Propagation {
    use gtk::gdk::Key;
    if self.setup.mode == SelectMode::None {
      return gtk::glib::Propagation::Proceed;
    }
    let ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
    let shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
    match keyval {
      Key::Up => {
        self.move_cursor(-1, shift);
        gtk::glib::Propagation::Stop
      }
      Key::Down => {
        self.move_cursor(1, shift);
        gtk::glib::Propagation::Stop
      }
      Key::Page_Up => {
        self.move_page(-1, shift);
        gtk::glib::Propagation::Stop
      }
      Key::Page_Down => {
        self.move_page(1, shift);
        gtk::glib::Propagation::Stop
      }
      Key::a | Key::A if ctrl => {
        if self.setup.mode == SelectMode::Multi && self.setup.allow_select_all {
          self.select_all();
        }
        gtk::glib::Propagation::Stop
      }
      _ => gtk::glib::Propagation::Proceed,
    }
  }

  /// Select the row at `idx`, replacing (`extend == false`) or extending from
  /// the anchor (`extend == true`).
  fn select_index(&self, idx: usize, extend: bool) {
    if self.setup.mode == SelectMode::None {
      return;
    }
    let Some(key) = self.row_key(idx) else { return };
    self.select_key(key, extend);
  }

  /// Select `key`, replacing or extending from the anchor.
  fn select_key(&self, key: u64, extend: bool) {
    if self.setup.mode == SelectMode::None {
      return;
    }
    let mut keys = self.keys.borrow_mut();
    if !extend {
      *keys = vec![key];
      *self.anchor.borrow_mut() = Some(key);
    } else {
      let mut extended = false;
      if let Some(a_key) = *self.anchor.borrow()
        && let Some(a_idx) = self.key_index(a_key)
        && let Some(idx) = self.key_index(key)
      {
        let (lo, hi) = if a_idx <= idx { (a_idx, idx) } else { (idx, a_idx) };
        let mut sel = Vec::new();
        for j in lo..=hi {
          if let Some(k) = self.row_key(j) {
            sel.push(k);
          }
        }
        *keys = sel;
        extended = true;
      }
      if !extended {
        *keys = vec![key];
        *self.anchor.borrow_mut() = Some(key);
      }
    }
    *self.cursor.borrow_mut() = Some(key);
    drop(keys);
    self.sync();
  }

  /// Move the cursor one row (`delta` = ±1); `extend` turns the move into a
  /// Shift-selection. The viewport shows the top `VISIBLE_ROWS` of the loaded
  /// window, so the window slides (via the host scroll callback) as soon as the
  /// cursor would leave that visible slice.
  fn move_cursor(&self, delta: i64, extend: bool) {
    let len = self.model.len();
    if len == 0 {
      return;
    }
    let c_idx = self
      .cursor
      .borrow()
      .and_then(|c| self.key_index(c))
      .unwrap_or(if delta > 0 { 0 } else { len - 1 });
    let visible = VISIBLE_ROWS.min(len);

    if delta < 0 {
      if c_idx > 0 {
        self.select_index(c_idx - 1, extend);
      } else if self.scroll(-1) {
        // The row above the top of the window is now the first visible row.
        self.select_index(0, extend);
      }
    } else {
      if c_idx + 1 >= len {
        return;
      }
      let target = c_idx + 1;
      if target < visible {
        self.select_index(target, extend);
      } else if self.scroll(1) {
        // The row below the viewport is now the last visible row.
        self.select_index(visible - 1, extend);
      }
    }
  }

  /// Scroll a whole page (up for `dir < 0`, down otherwise) and select the top
  /// row of the new page. `extend` turns the move into a Shift-selection.
  fn move_page(&self, dir: i64, extend: bool) {
    let len = self.model.len();
    if len == 0 {
      return;
    }
    let delta = dir * VISIBLE_ROWS as i64;
    if self.scroll(delta) {
      self.select_index(0, extend);
    } else {
      // Already at the dataset edge — just select the first/last row.
      let idx = if dir < 0 { 0 } else { len - 1 };
      self.select_index(idx, extend);
    }
  }

  /// Select every currently loaded row (Ctrl+A).
  fn select_all(&self) {
    if self.setup.mode != SelectMode::Multi || !self.setup.allow_select_all {
      return;
    }
    let mut sel = Vec::new();
    for i in 0..self.model.len() {
      if let Some(k) = self.row_key(i) {
        sel.push(k);
      }
    }
    *self.keys.borrow_mut() = sel;
    self.sync();
  }

  /// Ask the host list to scroll by `rows` (negative = up). Returns whether the
  /// scroll position actually moved.
  fn scroll(&self, rows: i64) -> bool {
    match &self.scroll_by_rows {
      Some(f) => f(rows),
      None => false,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;
  use crate::ui::gtk::widgets::lb::virtual_scroll::VirtualScrollList;

  const BASE: u64 = 0x1000;

  fn make_loader(total: usize) -> impl Fn(usize, usize, &mut usize) -> Vec<(u64, String, glib::Object)> {
    move |start, count, end| {
      let n = total.min(start + count);
      *end = n;
      (start..n)
        .map(|i| {
          let addr = BASE + i as u64;
          let text = format!("{:#X}: {}", addr, i);
          let obj = gtk::StringObject::new(&text);
          (addr, text, obj.upcast::<glib::Object>())
        })
        .collect()
    }
  }

  fn key_of(_i: usize, obj: &glib::Object) -> Option<u64> {
    let s = obj.downcast_ref::<gtk::StringObject>()?.string();
    let head = s.split(':').next()?.trim();
    let clean = head.strip_prefix("0x").or_else(|| head.strip_prefix("0X")).unwrap_or(head);
    u64::from_str_radix(clean, 16).ok()
  }

  fn row_sel(lb: &gtk::ListBox, idx: i32) -> bool {
    lb.row_at_index(idx).map(|r| r.state_flags().contains(gtk::StateFlags::SELECTED)).unwrap_or(false)
  }

  /// The scanner scenario: select a row, scroll the virtual window far away and
  /// back, and confirm the row re-highlights when it re-enters the window.
  #[test]
  fn selection_persists_across_virtual_scroll() {    run_gtk(|| {
      let vlist = VirtualScrollList::new::<gtk::StringObject>();
      let sel = ListSelection::attach(
        &vlist.listbox,
        &vlist.model,
        ListSetup { mode: SelectMode::Multi, key_of: Rc::new(key_of), keyboard: true, allow_select_all: false },
        None,
      );
      let total = 100usize;
      let vadj = gtk::Adjustment::new(0.0, 0.0, total as f64, 1.0, VISIBLE_ROWS as f64, VISIBLE_ROWS as f64);
      let (_scrollbar, handle) = vlist.model.handle_virtual_native(total, make_loader(total), &vadj, 0).unwrap();
      handle.jump_to_force(0);
      let adj = _scrollbar.adjustment();

      // Select address 0x1005 (row index 5 in the first window).
      sel.set_selected(BASE + 5);
      assert!(row_sel(&vlist.listbox, 5), "clicked row should highlight immediately");

      // Scroll far away — the selected row leaves the window.
      adj.set_value(30.0);
      assert!(!row_sel(&vlist.listbox, 30), "row 30 (addr {:#X}) was never selected", BASE + 30);
      assert!(vlist.model.len() == 60);

      // Scroll back so the selected row re-enters the window.
      adj.set_value(2.0);
      assert!(row_sel(&vlist.listbox, 3), "row at model index 3 = addr {:#X} should re-highlight after scrolling back", BASE + 5);

      // No phantom highlight: the top row of a scrolled window must never be
      // marked SELECTED unless the user actually selected it. (Regression:
      // the ListBox's default native SINGLE selection re-highlighted the first
      // window row after every scroll.)
      assert!(!row_sel(&vlist.listbox, 0), "top row of the scrolled window must not be highlighted");
      let flagged = (0..vlist.model.len() as i32).filter(|&i| row_sel(&vlist.listbox, i)).count();
      assert_eq!(flagged, 1, "exactly the selected row should be highlighted, got {}", flagged);
    });
  }

  /// Virtual lists must run with native GtkListBox selection disabled so the
  /// selection component is the only thing that paints SELECTED rows.
  #[test]
  fn native_selection_is_disabled() {
    run_gtk(|| {
      let vlist = VirtualScrollList::new::<gtk::StringObject>();
      assert_eq!(vlist.listbox.selection_mode(), gtk::SelectionMode::None, "VirtualScrollList must disable native ListBox selection");
    });
  }

  /// The scrollbar must reach the dataset end with a linear value↔row mapping
  /// (value = top visible row), like a normal list.
  #[test]
  fn scrollbar_reaches_dataset_end() {
    run_gtk(|| {
      let vlist = VirtualScrollList::new::<gtk::StringObject>();
      let _sel = ListSelection::attach(
        &vlist.listbox,
        &vlist.model,
        ListSetup { mode: SelectMode::Multi, key_of: Rc::new(key_of), keyboard: true, allow_select_all: false },
        None,
      );
      let total = 100usize;
      let vadj = gtk::Adjustment::new(0.0, 0.0, total as f64, 1.0, VISIBLE_ROWS as f64, VISIBLE_ROWS as f64);
      let (scrollbar, handle) = vlist.model.handle_virtual_native(total, make_loader(total), &vadj, 0).unwrap();
      handle.jump_to_force(0);
      let adj = scrollbar.adjustment();

      // Drag the thumb to the very bottom.
      let bottom = adj.upper() - adj.page_size();
      adj.set_value(bottom);
      let expected_ws = bottom as usize;
      assert_eq!(vlist.model.len(), total - expected_ws, "at the bottom only the last rows should be loaded (linear mapping)");
      // The last dataset row is visible.
      assert_eq!(key_at(&vlist, vlist.model.len() - 1), Some(BASE + total as u64 - 1));
    });
  }

  fn key_at(vlist: &VirtualScrollList, idx: usize) -> Option<u64> {
    vlist.model.item(idx as u32).and_then(|o| key_of(idx, &o))
  }

  /// A fake host that scrolls a `handle_virtual_native` scrollbar by `rows`.
  fn make_scroller(total: usize) -> (VirtualScrollList, Rc<dyn Fn(i64) -> bool>) {
    let vlist = VirtualScrollList::new::<gtk::StringObject>();
    let vadj = gtk::Adjustment::new(0.0, 0.0, total as f64, 1.0, VISIBLE_ROWS as f64, VISIBLE_ROWS as f64);
    let (scrollbar, handle) = vlist.model.handle_virtual_native(total, make_loader(total), &vadj, 0).unwrap();
    handle.jump_to_force(0);
    let adj = scrollbar.adjustment();
    let scroll = Rc::new(move |rows: i64| -> bool {
      let max_val = (adj.upper() - adj.page_size()).max(adj.lower());
      let cur = adj.value();
      let new_val = (cur + rows as f64).clamp(adj.lower(), max_val);
      if (new_val - cur).abs() < f64::EPSILON {
        return false;
      }
      adj.set_value(new_val);
      true
    });
    (vlist, scroll)
  }

  /// Keyboard navigation slides the virtual window at the viewport edges and
  /// the selection follows the cursor (the scanner's arrow-key behaviour).
  #[test]
  fn keyboard_navigation_scrolls_and_selects() {
    use gtk::gdk::{Key, ModifierType};
    run_gtk(|| {
      let (vlist, scroll) = make_scroller(100);
      let sel = ListSelection::attach(
        &vlist.listbox,
        &vlist.model,
        ListSetup { mode: SelectMode::Multi, key_of: Rc::new(key_of), keyboard: true, allow_select_all: false },
        Some(scroll),
      );

      // Down selects row 1.
      sel.on_key(Key::Down, ModifierType::empty());
      assert!(row_sel(&vlist.listbox, 1), "arrow-down should select the next row");

      // Move to the viewport bottom (index 19), then one more Down must slide
      // the window down a row and land on the row just below the viewport.
      for _ in 0..18 {
        sel.on_key(Key::Down, ModifierType::empty());
      }
      assert!(row_sel(&vlist.listbox, 19), "cursor reached the viewport bottom");
      sel.on_key(Key::Down, ModifierType::empty());
      // Window slid from 0 → 1; the selected row is addr 0x1014 at model index 19.
      assert_eq!(key_at(&vlist, 19), Some(BASE + 19 + 1), "window slid by one row");
      assert!(row_sel(&vlist.listbox, 19), "selection follows the window edge");

      // PageDown slides a whole page and selects its top row.
      sel.on_key(Key::Page_Down, ModifierType::empty());
      assert_eq!(key_at(&vlist, 0), Some(BASE + 21), "page-down slid the window by VISIBLE_ROWS");
      assert!(row_sel(&vlist.listbox, 0), "page-down selects the new page top");

      // Ctrl+A is disabled (allow_select_all=false) — selection unchanged.
      sel.on_key(Key::a, ModifierType::CONTROL_MASK);
      assert_eq!(sel.selected_keys().len(), 1);
    });
  }
}
