use crate::ui::gtk::{
  scroll::{dnd_preview::DropPreview, filtered_entries, flatten_tree, ScrollEntry, ScrollRowObject, tree_ops::{self, DropZone}, ENTRY_SIZE},
  widgets::{dnd as dnd_widget, lb::{
    model::{MAX_LOADED_ROWS, VISIBLE_ROWS, Model},
    virtual_scroll::VirtualScrollList,
  }},
};
use gtk::gio::prelude::ListModelExt;
use gtk::prelude::*;
use gtk4 as gtk;
use parking_lot::RwLock;
use std::{cell::{Cell, RefCell}, collections::HashSet, rc::Rc, sync::Arc, time::Duration};

const EDGE_BAND: f64 = 48.0;
const EDGE_STEP: f64 = 16.0;
const TICK_MS: u64 = 16;
const HYSTERESIS: f64 = 0.08;

thread_local! {
  static CANCEL_PREVIEW: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
  static DRAG_SELECTION: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
  static DRAG_STARTED: Cell<bool> = Cell::new(false);
}

pub(crate) fn set_drag_selection(ids: &HashSet<u64>) {
  DRAG_SELECTION.with(|slot| *slot.borrow_mut() = ids.clone());
}

pub(crate) fn drag_count_for(id: u64) -> usize {
  DRAG_SELECTION.with(|slot| {
    let ids = slot.borrow();
    if ids.contains(&id) { ids.len().max(1) } else { 1 }
  })
}

pub(crate) fn begin_drag() {
  DRAG_STARTED.set(true);
}

pub(crate) fn take_drag_started() -> bool {
  DRAG_STARTED.replace(false)
}

pub(crate) fn cancel_preview() {
  CANCEL_PREVIEW.with(|slot| {
    if let Some(cancel) = slot.borrow().as_ref() {
      cancel();
    }
  });
}

fn set_cancel_preview(cancel: Rc<dyn Fn()>) {
  CANCEL_PREVIEW.with(|slot| *slot.borrow_mut() = Some(cancel));
}

pub fn refresh_listbox(lb: &gtk::Overlay, vlist: &VirtualScrollList, model: &Model, path: &std::path::Path, cs: &Arc<RwLock<Option<gtk::Scrollbar>>>, scroll_step: u64) {
  if false { crate::log!("[scroll-refresh] removing old scrollbar? cs={}", cs.read().is_some()); }
  let vadj = vlist.scrolled.vadjustment();
  let native_range = (vadj.upper() - vadj.lower() - vadj.page_size()).max(0.0);
  let native_ratio = if native_range > 0.0 { Some(vadj.value() / native_range) } else { None };

  let scroll_ratio = cs
    .read()
    .as_ref()
    .and_then(|s| {
      let a = s.adjustment();
      let r = (a.upper() - a.lower() - a.page_size()).max(0.0);
      if r > 0.0 { Some(a.value() / r) } else { None }
    })
    .or(native_ratio);

  let mut saved_adj = cs.read().as_ref().map(|s| s.adjustment().value() as usize);
  if saved_adj.is_none() {
    if let Some(ratio) = scroll_ratio {
      if let Ok(meta) = std::fs::metadata(path) {
        let total_est = (meta.len() as usize) / ENTRY_SIZE;
        if total_est > MAX_LOADED_ROWS {
          saved_adj = Some((ratio * (total_est - VISIBLE_ROWS) as f64) as usize);
        }
      }
    }
  }
  let had_virtual = cs.read().is_some();
  if let Some(ref old) = *cs.read() {
    lb.remove_overlay(old);
  }
  let vadj = vlist.scrolled.vadjustment();
  if let Some(scale) = model.handle_scrl::<ScrollRowObject>(path, ENTRY_SIZE, saved_adj, &vadj) {
    scale.set_halign(gtk::Align::End);
    scale.set_valign(gtk::Align::Fill);
    scale.set_vexpand(true);
    scale.set_hexpand(false);
    scale.set_margin_top(2);
    scale.set_margin_bottom(2);
    scale.set_margin_end(2);
    vlist.connect_vadj_on_scroll(&scale);
    vlist.connect_wheel_to_adjustment(&scale.adjustment(), scroll_step);
    lb.add_overlay(&scale);
    *cs.write() = Some(scale);
  } else {
    if had_virtual {
      vlist.disable_scroll_capture();
    }
    *cs.write() = None;
    if let Some(ratio) = scroll_ratio {
      let restore_adj = vlist.scrolled.vadjustment();
      gtk::glib::source::idle_add_local(move || {
        let range = (restore_adj.upper() - restore_adj.lower() - restore_adj.page_size()).max(0.0);
        if range > 0.0 {
          restore_adj.set_value(restore_adj.lower() + ratio * range);
        }
        gtk::glib::ControlFlow::Break
      });
    }
  }
}

fn zone_for(y: f64, row_y: f64, height: f64, previous: Option<DropZone>) -> DropZone {
  if height <= 0.0 {
    return previous.unwrap_or(DropZone::Onto);
  }
  let fraction = (y - row_y) / height;
  match previous {
    Some(DropZone::Above) if fraction < 0.3 + HYSTERESIS => DropZone::Above,
    Some(DropZone::Below) if fraction > 0.7 - HYSTERESIS => DropZone::Below,
    Some(DropZone::Onto) if fraction >= 0.3 - HYSTERESIS && fraction <= 0.7 + HYSTERESIS => DropZone::Onto,
    _ if fraction < 0.3 => DropZone::Above,
    _ if fraction > 0.7 => DropZone::Below,
    _ => DropZone::Onto,
  }
}

fn edge_delta(height: f64, y: f64) -> f64 {
  if height <= 0.0 {
    return 0.0;
  }
  let y = y.clamp(0.0, height);
  if y < EDGE_BAND {
    -((EDGE_BAND - y) / EDGE_BAND) * EDGE_STEP
  } else if height - y < EDGE_BAND {
    ((EDGE_BAND - (height - y)) / EDGE_BAND) * EDGE_STEP
  } else {
    0.0
  }
}

fn model_id(model: &Model, index: u32) -> Option<u64> {
  model
    .item(index)
    .and_then(|item| item.downcast::<ScrollRowObject>().ok())
    .and_then(|obj| obj.id().parse::<u64>().ok())
}

fn last_row(listbox: &gtk::ListBox) -> Option<gtk::ListBoxRow> {
  let rows = listbox.observe_children();
  (0..rows.n_items()).rev().find_map(|index| rows.item(index).and_then(|item| item.downcast::<gtk::ListBoxRow>().ok()))
}

fn row_target(listbox: &gtk::ListBox, model: &Model, y: f64, previous: Option<DropZone>) -> Option<(gtk::ListBoxRow, u64, DropZone)> {
  let height = listbox.size(gtk::Orientation::Vertical).max(1) as f64;
  let row = listbox.row_at_y(y.clamp(0.0, height - 1.0) as i32)?;
  let id = model_id(model, row.index() as u32)?;
  let (row_y, row_height) = row
    .compute_bounds(listbox)
    .map(|bounds| (bounds.y() as f64, bounds.height() as f64))
    .unwrap_or((0.0, 0.0));
  let zone = zone_for(y, row_y, row_height, previous);
  Some((row, id, zone))
}

fn last_model_id(model: &Model) -> Option<u64> {
  (0..model.len()).rev().find_map(|index| model_id(model, index as u32))
}

fn candidate_for(original: &[ScrollEntry], dragged_id: u64, sel: &HashSet<u64>, target_id: u64, zone: DropZone) -> Option<Vec<ScrollEntry>> {
  let moved = tree_ops::moved_ids(original, dragged_id, sel);
  if !tree_ops::can_drop(original, &moved, target_id, zone) {
    return None;
  }
  let mut candidate = original.to_vec();
  let changed = if zone == DropZone::Onto {
    tree_ops::group(&mut candidate, &moved, target_id)
  } else {
    tree_ops::move_siblings(&mut candidate, &moved, target_id, zone)
  };
  changed.then_some(candidate)
}

fn last_entry_id(entries: &[ScrollEntry], filter: &str) -> Option<u64> {
  let lower = filter.to_lowercase();
  flatten_tree(entries)
    .into_iter()
    .rev()
    .find_map(|(index, _)| {
      let e = &entries[index];
      (lower.is_empty() || e.name.to_lowercase().contains(&lower)).then_some(e.id)
    })
}

fn flat_index(entries: &[ScrollEntry], id: u64) -> usize {
  flatten_tree(entries)
    .into_iter()
    .position(|(index, _)| entries[index].id == id)
    .unwrap_or(0)
}

struct PreviewState {
  zone: Cell<Option<DropZone>>,
  dragged: Cell<Option<u64>>,
  original: RefCell<Option<Vec<ScrollEntry>>>,
}

impl PreviewState {
  fn new() -> Self {
    Self { zone: Cell::new(None), dragged: Cell::new(None), original: RefCell::new(None) }
  }

  fn clear(&self, preview: &DropPreview) {
    preview.hide();
    self.zone.set(None);
  }

  fn reset(&self, preview: &DropPreview) {
    self.clear(preview);
    self.dragged.set(None);
    self.original.borrow_mut().take();
  }
}

fn update_preview(
  listbox: &gtk::ListBox,
  model: &Model,
  entries: &Arc<RwLock<Vec<ScrollEntry>>>,
  sel: &Rc<RefCell<HashSet<u64>>>,
  filter: &Arc<RwLock<String>>,
  preview: &DropPreview,
  state: &PreviewState,
  y: f64,
  scroll_value: f64,
) -> bool {
  let Some(dragged_id) = state.dragged.get() else {
    state.clear(preview);
    return false;
  };
  let filter_text = filter.read().clone();
  let target_id = match row_target(listbox, model, y, state.zone.get()) {
    Some((_, id, zone)) => {
      state.zone.set(Some(zone));
      id
    }
    None => match last_entry_id(&entries.read(), &filter_text).or_else(|| last_model_id(model)) {
      Some(id) => {
        state.zone.set(Some(DropZone::Below));
        id
      }
      None => {
        state.clear(preview);
        return false;
      }
    },
  };
  if state.original.borrow().is_none() {
    *state.original.borrow_mut() = Some(entries.read().clone());
  }
  let original = state.original.borrow();
  let original = original.as_ref().unwrap();
  let zone = state.zone.get().unwrap_or(DropZone::Onto);
  let Some(candidate) = candidate_for(original, dragged_id, &sel.borrow(), target_id, zone) else {
    state.clear(preview);
    return false;
  };
  let visible = filtered_entries(&candidate, &filter_text);
  let visible_original = filtered_entries(original, &filter_text);
  let window_start = model_id(model, 0).map(|id| flat_index(&visible_original, id)).unwrap_or(0);
  let moved: HashSet<u64> = tree_ops::moved_ids(original, dragged_id, &sel.borrow()).into_iter().collect();

  preview.show(&visible, window_start, model.len(), scroll_value, target_id, zone, &moved);
  true
}

fn stop_auto_scroll(owner: &Rc<RefCell<Option<gtk::glib::source::SourceId>>>) {
  if let Some(id) = owner.borrow_mut().take() {
    id.remove();
  }
}

pub fn entry_drop_target(
  listbox: &gtk::ListBox,
  model: &Model,
  vlist: &VirtualScrollList,
  entries: &Arc<RwLock<Vec<ScrollEntry>>>,
  sel: &Rc<RefCell<HashSet<u64>>>,
  filter: &Arc<RwLock<String>>,
  refresh: &Rc<dyn Fn()>,
) {
  let listbox_c = listbox.clone();
  let entries_c = entries.clone();
  let sel_c = sel.clone();
  let filter_c = filter.clone();
  let refresh_c = refresh.clone();
  let scrolled = vlist.scrolled.clone();

  let drop_target = gtk::DropTarget::new(gtk::glib::Type::STRING, gtk::gdk::DragAction::MOVE);
  drop_target.set_preload(true);

  dnd_widget::ensure_css();
  let css_provider = gtk::CssProvider::new();
  css_provider.load_from_string(
    ".arrow-sm { font-size: 7px; } \
     .toggle-narrow { padding: 0; min-width: 12px; } \
     .scroll-expand { background: none; border: none; box-shadow: none; padding: 0; min-width: 0; min-height: 0; } \
     .flag-btn { background: none; border: none; box-shadow: none; padding: 0; min-width: 0; min-height: 0; } \
     .flag-btn:hover { background-color: alpha(currentColor, 0.14); border-radius: 4px; } \
     .flag-armed { color: var(--accent); } \
     .edit-btn { font-size: 16px; min-width: 18px; min-height: 18px; padding: 2px 4px; } \
     .edit-glyph { transform: rotate(180deg); transform-origin: 50% 50%; } \
     .value-edit { border-radius: 4px; padding: 1px 4px; } \
     .value-edit:hover { background-color: alpha(currentColor, 0.12); } \
     .name-clip { overflow: hidden; min-width: 60px; } \
     .activated-text { color: var(--accent); font-weight: 600; } \
     .scroll-entry-card { border-radius: 6px; border: 1px solid var(--border, @borders); padding: 4px 6px; background-color: var(--bg-main); color: var(--fg-main); } \
     listboxrow { background: transparent; padding: 0; margin: 0; border: none; } \
     listboxrow:selected { background: transparent; } \
     tooltip { max-width: none; }",
  );
  if let Some(display) = gtk::gdk::Display::default() {
    gtk::style_context_add_provider_for_display(&display, &css_provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
  }

  let preview = Rc::new(DropPreview::new(&vlist.container, listbox));

  let state = Rc::new(PreviewState::new());
  let auto_scroll = Rc::new(RefCell::new(None::<gtk::glib::source::SourceId>));
  let scrolled_y = Rc::new(Cell::new(0.0));
  let listbox_y = Rc::new(Cell::new(0.0));
  let ctrl_paused = Rc::new(Cell::new(false));

  let cancel: Rc<dyn Fn()> = {
    let preview = preview.clone();
    let state = state.clone();
    let auto_scroll = auto_scroll.clone();
    let scrolled = scrolled.clone();
    let ctrl = vlist.ctrl.clone();
    let ctrl_paused = ctrl_paused.clone();
    Rc::new(move || {
      state.reset(&preview);
      stop_auto_scroll(&auto_scroll);
      if ctrl_paused.get() {
        if ctrl.widget().is_none() {
          scrolled.add_controller(ctrl.clone());
        }
        ctrl_paused.set(false);
      }
    })
  };
  set_cancel_preview(cancel.clone());

  let install_auto_scroll: Rc<dyn Fn()> = {
    let scrolled = scrolled.clone();
    let listbox = listbox.clone();
    let model = model.clone();
    let entries = entries.clone();
    let sel = sel.clone();
    let filter = filter.clone();
    let preview = preview.clone();
    let state = state.clone();
    let auto_scroll = auto_scroll.clone();
    let scrolled_y = scrolled_y.clone();
    let listbox_y = listbox_y.clone();
    Rc::new(move || {
      if auto_scroll.borrow().is_some() {
        return;
      }
      let owner = auto_scroll.clone();
      let scrolled_step = scrolled.clone();
      let listbox_step = listbox.clone();
      let model_step = model.clone();
      let entries_step = entries.clone();
      let sel_step = sel.clone();
      let filter_step = filter.clone();
      let preview_step = preview.clone();
      let state_step = state.clone();
      let scrolled_y_step = scrolled_y.clone();
      let listbox_y_step = listbox_y.clone();
      let id = gtk::glib::source::timeout_add_local(Duration::from_millis(TICK_MS), move || {
        let adj = scrolled_step.vadjustment();
        let viewport_height = scrolled_step.size(gtk::Orientation::Vertical) as f64;
        let delta = edge_delta(viewport_height, scrolled_y_step.get());
        if delta.abs() < 0.01 {
          owner.borrow_mut().take();
          return gtk::glib::ControlFlow::Break;
        }
        let max = adj.lower() + (adj.upper() - adj.lower() - adj.page_size()).max(0.0);
        let next = (adj.value() + delta).clamp(adj.lower(), max);
        let applied = next - adj.value();
        if applied.abs() < 0.01 {
          owner.borrow_mut().take();
          return gtk::glib::ControlFlow::Break;
        }
        adj.set_value(next);
        listbox_y_step.set(listbox_y_step.get() + applied);
        if !update_preview(&listbox_step, &model_step, &entries_step, &sel_step, &filter_step, &preview_step, &state_step, listbox_y_step.get(), next) {
          owner.borrow_mut().take();
          return gtk::glib::ControlFlow::Break;
        }
        gtk::glib::ControlFlow::Continue
      });
      *auto_scroll.borrow_mut() = Some(id);
    })
  };

  {
    let listbox = listbox.clone();
    let model = model.clone();
    let entries = entries.clone();
    let sel = sel.clone();
    let filter = filter.clone();
    let preview = preview.clone();
    let state = state.clone();
    let scrolled = scrolled.clone();
    let ctrl = vlist.ctrl.clone();
    let auto_scroll = auto_scroll.clone();
    let install = install_auto_scroll.clone();
    let scrolled_y = scrolled_y.clone();
    let listbox_y = listbox_y.clone();
    let ctrl_paused = ctrl_paused.clone();
    drop_target.connect_motion(move |target, _x, y| {
      scrolled_y.set(y);
      let list_y = scrolled
        .compute_bounds(&listbox)
        .map(|bounds| y + bounds.y() as f64)
        .unwrap_or(y);
      listbox_y.set(list_y);
      state.dragged.set(
        target
          .value()
          .and_then(|value| dnd_widget::payload(&value))
          .and_then(|text| text.parse::<u64>().ok()),
      );
      if !ctrl_paused.get() && ctrl.widget().is_some() {
        scrolled.remove_controller(&ctrl);
        ctrl_paused.set(true);
      }
      let valid = update_preview(&listbox, &model, &entries, &sel, &filter, &preview, &state, list_y, scrolled.vadjustment().value());
      if valid && edge_delta(scrolled.size(gtk::Orientation::Vertical) as f64, y).abs() >= 0.01 {
        install();
      } else {
        stop_auto_scroll(&auto_scroll);
      }
      if valid { gtk::gdk::DragAction::MOVE } else { gtk::gdk::DragAction::NONE }
    });
  }

  {
    let cancel = cancel.clone();
    drop_target.connect_leave(move |_target| cancel());
  }

  {
    let scrolled = scrolled.clone();
    let listbox = listbox.clone();
    let model = model.clone();
    let state = state.clone();
    let cancel = cancel.clone();
    drop_target.connect_drop(move |_target, value, _x, y| {
      let list_y = scrolled.compute_bounds(&listbox).map(|bounds| y + bounds.y() as f64).unwrap_or(y);
      let (target_id, zone) = match row_target(&listbox, &model, list_y, None) {
        Some((_, id, zone)) => (id, zone),
        None => match last_entry_id(&entries_c.read(), &filter_c.read()).or_else(|| last_model_id(&model)) {
          Some(id) => (id, DropZone::Below),
          None => {
            cancel();
            return false;
          }
        },
      };
      let Some(dragged_id) = dnd_widget::payload(value).and_then(|text| text.parse::<u64>().ok()) else {
        cancel();
        return false;
      };
      let original = state.original.borrow_mut().take().unwrap_or_else(|| entries_c.read().clone());
      let Some(candidate) = candidate_for(&original, dragged_id, &sel_c.borrow(), target_id, zone) else {
        cancel();
        return false;
      };
      *entries_c.write() = candidate;
      cancel();
      refresh_c();
      true
    });
  }

  {
    let cancel = cancel.clone();
    scrolled.connect_destroy(move |_| cancel());
  }

  scrolled.add_controller(drop_target);
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_drag_selection_counts_the_dragged_row() {
    set_drag_selection(&HashSet::from([1, 2, 3]));
    assert_eq!(drag_count_for(2), 3);
    assert_eq!(drag_count_for(9), 1);
    DRAG_STARTED.set(true);
    assert!(take_drag_started());
    assert!(!take_drag_started());
  }

  #[test]
  fn zone_holds_until_the_pointer_crosses_the_hysteresis_margin() {
    assert_eq!(zone_for(25.0, 0.0, 100.0, Some(DropZone::Above)), DropZone::Above);
    assert_eq!(zone_for(35.0, 0.0, 100.0, Some(DropZone::Above)), DropZone::Above);
    assert_eq!(zone_for(40.0, 0.0, 100.0, Some(DropZone::Above)), DropZone::Onto);
    assert_eq!(zone_for(65.0, 0.0, 100.0, Some(DropZone::Below)), DropZone::Below);
    assert_eq!(zone_for(60.0, 0.0, 100.0, Some(DropZone::Below)), DropZone::Onto);
    assert_eq!(zone_for(75.0, 0.0, 100.0, Some(DropZone::Onto)), DropZone::Onto);
    assert_eq!(zone_for(80.0, 0.0, 100.0, Some(DropZone::Onto)), DropZone::Below);
  }

  #[test]
  fn edge_delta_only_activates_near_the_viewport_edges() {
    assert_eq!(edge_delta(400.0, 200.0), 0.0);
    assert!(edge_delta(400.0, 10.0) < 0.0);
    assert!(edge_delta(400.0, 390.0) > 0.0);
    assert_eq!(edge_delta(0.0, 0.0), 0.0);
  }

  #[test]
  fn dropping_below_all_rows_targets_the_last_entry() {
    let entries = vec![
      ScrollEntry { id: 1, name: "first".into(), ..Default::default() },
      ScrollEntry { id: 2, name: "hidden".into(), ..Default::default() },
      ScrollEntry { id: 3, name: "last".into(), ..Default::default() },
    ];
    assert_eq!(last_entry_id(&entries, ""), Some(3));
    assert_eq!(last_entry_id(&entries, "fir"), Some(1));
    assert_eq!(last_entry_id(&entries, "missing"), None);
  }

  #[test]
  fn a_drop_below_the_last_entry_moves_the_row_there() {
    let entries = vec![
      ScrollEntry { id: 1, name: "first".into(), ..Default::default() },
      ScrollEntry { id: 2, name: "middle".into(), ..Default::default() },
      ScrollEntry { id: 3, name: "last".into(), ..Default::default() },
    ];
    let candidate = candidate_for(&entries, 1, &HashSet::new(), 3, DropZone::Below).expect("valid move");
    let order: Vec<u64> = flatten_tree(&candidate).into_iter().map(|(index, _)| candidate[index].id).collect();
    assert_eq!(order, vec![2, 3, 1]);
  }

  #[test]
  fn the_preview_window_stays_anchored_when_a_row_moves_to_the_top() {
    let entries = vec![
      ScrollEntry { id: 1, name: "first".into(), ..Default::default() },
      ScrollEntry { id: 2, name: "second".into(), ..Default::default() },
      ScrollEntry { id: 3, name: "third".into(), ..Default::default() },
    ];
    let start = flat_index(&entries, 1);
    let candidate = candidate_for(&entries, 3, &HashSet::new(), 1, DropZone::Above).expect("valid move");
    let window: Vec<u64> = flatten_tree(&candidate)
      .into_iter()
      .skip(start)
      .take(entries.len())
      .map(|(index, _)| candidate[index].id)
      .collect();
    assert_eq!(window, vec![3, 1, 2]);
  }

  #[test]
  fn the_preview_uses_the_same_filter_as_the_persisted_list() {
    let entries = vec![
      ScrollEntry { id: 1, name: "alpha".into(), ..Default::default() },
      ScrollEntry { id: 2, name: "beta".into(), ..Default::default() },
      ScrollEntry { id: 3, name: "alphabet".into(), ..Default::default() },
    ];
    let candidate = candidate_for(&entries, 1, &HashSet::new(), 3, DropZone::Below).expect("valid move");
    let visible = filtered_entries(&candidate, "alpha");
    let order: Vec<u64> = flatten_tree(&visible).into_iter().map(|(index, _)| visible[index].id).collect();
    assert_eq!(order, vec![3, 1]);
    assert_eq!(flat_index(&filtered_entries(&entries, "alpha"), 1), 0);
  }

  #[test]
  fn a_parent_cannot_be_dropped_into_its_own_child() {
    let entries = vec![
      ScrollEntry { id: 1, name: "parent".into(), ..Default::default() },
      ScrollEntry { id: 2, name: "child".into(), child: Some(1), ..Default::default() },
    ];
    assert!(candidate_for(&entries, 1, &HashSet::new(), 2, DropZone::Onto).is_none());
  }
}
