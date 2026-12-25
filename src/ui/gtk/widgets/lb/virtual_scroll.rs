use super::model::Model;
use gtk::prelude::*;
use gtk4::{self as gtk};
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;

/// Every item type displayed in a virtual-scrolling listbox must implement
/// this trait so it knows how to deserialise itself from raw scan results
/// and how to render itself as a row widget.
pub trait ListRow: Clone + 'static {
  fn from_bytes(data: &[u8], entry_size: usize) -> VecDeque<Self>;
  fn to_row(&self) -> gtk::Widget;
  /// Stable identity `(id, static-fields)` used by diff-based refreshes so
  /// unchanged rows keep their widgets (and live-read values) instead of
  /// being torn down and re-seeded from persisted data.
  /// Return `None` to force a full rebuild (the default).
  fn row_key(&self) -> Option<(u64, String)> { None }
}

impl ListRow for gtk::StringObject {
  fn from_bytes(_data: &[u8], _entry_size: usize) -> VecDeque<Self> { VecDeque::new() }

  fn to_row(&self) -> gtk::Widget {
    let lbl = gtk::Label::new(None);
    lbl.set_xalign(0.0);
    lbl.set_yalign(0.5);
    lbl.add_css_class("dbg-mono");
    lbl.set_markup(&self.string());
    lbl.set_selectable(false);
    lbl.set_can_focus(false);
    lbl.upcast::<gtk::Widget>()
  }
}

/// A reusable virtual-scrolling listbox container.
///
/// Holds a ListBox inside a ScrolledWindow with overlay scrolling enabled
/// and the built-in scrollbars hidden. The virtual scrollbar (added as a
/// sibling by the caller) drives chunk-level navigation via the model.
#[derive(Clone)]
pub struct VirtualScrollList {
  pub container: gtk::Overlay,
  pub scrolled: gtk::ScrolledWindow,
  pub model: Model,
  pub listbox: gtk::ListBox,
  pub ctrl: gtk::EventControllerScroll,
  scroll_handler_id: Rc<Cell<Option<gtk::glib::SignalHandlerId>>>,
}

/// The single owner of row creation for scroll lists. Real and preview lists
/// both bind through here so they render identical cards.
pub fn bind_scroll_rows<T: ListRow + gtk::glib::prelude::IsA<gtk::glib::Object>>(listbox: &gtk::ListBox, model: &Model) {
  listbox.set_selection_mode(gtk::SelectionMode::None);
  listbox.bind_model(Some(model), move |item| {
    if let Some(string_obj) = item.downcast_ref::<gtk::StringObject>() {
      let label = gtk::Label::new(Some(&string_obj.string()));
      label.set_xalign(0.0);
      label.set_markup(&string_obj.string());
      label.set_selectable(true);
      label.add_css_class("dbg-mono");
      let consts = &*crate::CONSTS;
      label.set_margin_top(consts.margin / 4);
      label.set_margin_bottom(consts.margin / 4);
      label.set_margin_start(consts.margin / 2);
      label.set_margin_end(consts.margin / 2);
      label.upcast::<gtk::Widget>()
    } else if let Some(list_row_obj) = item.downcast_ref::<T>() {
      list_row_obj.to_row()
    } else {
      gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast::<gtk::Widget>()
    }
  });
}

impl VirtualScrollList {
  /// Create a new virtual-scrolling listbox for a given [`ListRow`] type.
  pub fn new<T: ListRow>() -> Self
  where
    T: gtk::glib::prelude::IsA<gtk::glib::Object>,
  {
    let model = Model::new();
    let listbox = gtk::ListBox::new();
    bind_scroll_rows::<T>(&listbox, &model);

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_hexpand(true);
    scrolled.set_child(Some(&listbox));
    if let Some(viewport) = scrolled.child().and_then(|c| c.downcast::<gtk::Viewport>().ok()) {
      viewport.set_scroll_to_focus(false);
    }
    scrolled.set_kinetic_scrolling(false);
    scrolled.set_overlay_scrolling(false);
    scrolled.set_vscrollbar_policy(gtk::PolicyType::Automatic);

    let ctrl = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
    // NOT added here — added on-demand by connect_wheel_to_adjustment so we
    // never double-add and hit the GTK assertion.

    let container = gtk::Overlay::new();
    container.set_hexpand(true);
    container.set_vexpand(true);
    container.set_child(Some(&scrolled));

    Self { container, scrolled, model, listbox, ctrl, scroll_handler_id: Rc::new(Cell::new(None)) }
  }

  /// Disconnect all scroll-event handlers and remove the controller from the
  /// scrolled window so native wheel scrolling works normally.
  /// Also restores native scrollbar policy so the default GTK scrollbar appears.
  pub fn disable_scroll_capture(&self) {
    if false {
      crate::log!("[vlist] disable_scroll_capture — removing ctrl from scrolled");
    }
    if let Some(id) = self.scroll_handler_id.take() {
      self.ctrl.disconnect(id);
    }
    self.scrolled.remove_controller(&self.ctrl);
    self.scrolled.set_vscrollbar_policy(gtk::PolicyType::Automatic);
  }

  /// Connect the mouse wheel to a custom scrollbar's adjustment.
  /// The controller runs in CAPTURE phase (before the ScrolledWindow sees the
  /// event) and stops propagation, so the ScrolledWindow never processes
  /// scroll events natively — only the custom scrollbar moves.
  pub fn connect_wheel_to_adjustment(&self, adj: &gtk::Adjustment, rows_per_tick: u64) {
    let adj = adj.clone();
    let rows_per_tick = rows_per_tick.max(1);
    if let Some(id) = self.scroll_handler_id.take() {
      self.ctrl.disconnect(id);
    }
    // Only add the controller if it isn't already attached (avoids GTK critical).
    if self.ctrl.widget().is_none() {
      self.scrolled.add_controller(self.ctrl.clone());
    }
    self.scrolled.set_vscrollbar_policy(gtk::PolicyType::External);
    if false {
      crate::log!("[wheel] connecting handler, adj: lower={:.0} upper={:.0} page={:.0} step={:.0}", adj.lower(), adj.upper(), adj.page_size(), adj.step_increment());
    }
    let id = self.ctrl.connect_scroll(move |_c, _dx, dy| {
      let step = adj.step_increment().max(1.0);
      let max_val = (adj.upper() - adj.page_size()).max(adj.lower());
      let delta = dy * step * rows_per_tick as f64;
      if false {
        crate::log!("[wheel] dy={:.1} step={:.0} delta={:.0} old_val={:.0} max_val={:.0}", dy, step, delta, adj.value(), max_val);
      }
      if dy.abs() < f64::EPSILON {
        return gtk::glib::Propagation::Proceed;
      }
      let at_edge = (delta > 0.0 && adj.value() >= max_val) || (delta < 0.0 && adj.value() <= adj.lower());
      if !at_edge {
        let new_val = (adj.value() + delta).clamp(adj.lower(), max_val);
        adj.set_value(new_val);
        gtk::glib::Propagation::Stop
      } else {
        gtk::glib::Propagation::Proceed
      }
    });
    self.scroll_handler_id.set(Some(id));
  }

  /// No-op — the viewport is positioned by [`Model::handle_scrl`] directly.
  pub fn connect_vadj_on_scroll(&self, _scale: &gtk::Scrollbar) {}
}

#[cfg(test)]
mod tests {
  use super::{ListRow, VirtualScrollList};
  use crate::ui::gtk::{scroll::ScrollRowObject, test_support::run_gtk};
  use gtk4 as gtk;
  use gtk4::prelude::*;

  /// GTK wraps the non-scrollable listbox in a viewport whose focus handler
  /// scrolls the focused widget into view — the whole list when the listbox
  /// itself takes focus on a click.
  #[test]
  fn the_auto_viewport_never_scrolls_the_list_to_focus() {
    run_gtk(|| {
      let vlist = VirtualScrollList::new::<gtk::StringObject>();
      let viewport = vlist
        .scrolled
        .child()
        .and_then(|c| c.downcast::<gtk::Viewport>().ok())
        .expect("the scrolled window wraps the listbox in a viewport");
      assert!(!viewport.is_scroll_to_focus());
    });
  }

  /// A drag source lives inside the row widget. If a model reorder replaces
  /// that widget, the drag dies mid-gesture — this test is the disconfirming
  /// observation for any "just reorder the live model" preview idea.
  #[test]
  fn reordering_rows_does_not_keep_their_widgets() {
    run_gtk(|| {
      let vlist = VirtualScrollList::new::<ScrollRowObject>();
      let objects: Vec<gtk::glib::Object> = ["one", "two", "three"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
          ScrollRowObject::new(&i.to_string(), name, "", "", "", "", 0, 0, false, false, "", "").upcast()
        })
        .collect();
      vlist.model.replace_all(&objects);
      while gtk::glib::MainContext::default().iteration(false) {}

      let ids: Vec<String> = objects
        .iter()
        .map(|object| object.downcast_ref::<ScrollRowObject>().unwrap().id())
        .collect();
      for (index, id) in ids.iter().enumerate() {
        let rows = vlist.listbox.observe_children();
        let row = rows.item(index as u32).and_then(|item| item.downcast::<gtk::ListBoxRow>().ok()).unwrap();
        row.child().unwrap().add_css_class(&format!("identity-{}", id));
      }

      let old_cache: Vec<_> = objects.iter().map(|object| object.downcast_ref::<ScrollRowObject>().unwrap().row_key().unwrap()).collect();
      let reordered: Vec<gtk::glib::Object> = objects.iter().rev().cloned().collect();
      let new_cache: Vec<_> = reordered.iter().map(|object| object.downcast_ref::<ScrollRowObject>().unwrap().row_key().unwrap()).collect();
      vlist.model.replace_diff_cache(&old_cache, &new_cache, &reordered);
      while gtk::glib::MainContext::default().iteration(false) {}

      let rows = vlist.listbox.observe_children();
      let first = rows.item(0).and_then(|item| item.downcast::<gtk::ListBoxRow>().ok()).unwrap();
      let first_id = first.child().unwrap();
      assert!(!first_id.has_css_class("identity-2"), "the reordered row kept its widget — live reordering is viable");
    });
  }
}
