use super::{tree_ops::DropZone, ScrollEntry, ScrollRowObject, ENTRY_SIZE, write_entries_bytes};
use crate::ui::gtk::{strings::Strings, widgets::{dnd::DropHighlight, lb::{model::Model, virtual_scroll::{bind_scroll_rows, ListRow}}}};
use gtk::gio::prelude::ListModelExt;
use gtk::prelude::*;
use gtk4 as gtk;
use std::{cell::RefCell, collections::HashSet};

/// A throwaway list that renders the exact post-drop arrangement while a
/// drag is in progress. The real list keeps its widgets, so the drag source
/// survives; this list can rebuild freely because it never receives input.
pub(crate) struct DropPreview {
  shadow: gtk::ScrolledWindow,
  listbox: gtk::ListBox,
  model: Model,
  real_listbox: gtk::ListBox,
  highlight: DropHighlight,
  rendered: RefCell<Option<(String, usize, usize)>>,
}

impl DropPreview {
  pub(crate) fn new(container: &gtk::Overlay, real_listbox: &gtk::ListBox) -> Self {
    let model = Model::new();
    let listbox = gtk::ListBox::new();
    listbox.set_can_target(false);
    bind_scroll_rows::<ScrollRowObject>(&listbox, &model);

    let shadow = gtk::ScrolledWindow::new();
    shadow.set_hexpand(true);
    shadow.set_vexpand(true);
    shadow.set_hscrollbar_policy(gtk::PolicyType::Never);
    shadow.set_vscrollbar_policy(gtk::PolicyType::Never);
    shadow.set_margin_end(14);
    shadow.set_can_target(false);
    shadow.set_can_focus(false);
    shadow.set_child(Some(&listbox));
    shadow.set_visible(false);
    container.add_overlay(&shadow);

    Self { shadow, listbox, model, real_listbox: real_listbox.clone(), highlight: DropHighlight::new(), rendered: RefCell::new(None) }
  }

  fn clear_highlight(&self) {
    self.highlight.clear();
  }

  fn row_id(&self, row: &gtk::ListBoxRow) -> Option<u64> {
    self
      .model
      .item(row.index() as u32)
      .and_then(|item| item.downcast::<ScrollRowObject>().ok())
      .and_then(|object| object.id().parse::<u64>().ok())
  }

  fn row_for_id(&self, id: u64) -> Option<gtk::ListBoxRow> {
    let rows = self.listbox.observe_children();
    (0..rows.n_items()).find_map(|index| {
      let row = rows.item(index)?.downcast::<gtk::ListBoxRow>().ok()?;
      (self.row_id(&row) == Some(id)).then_some(row)
    })
  }

  pub(crate) fn show(
    &self,
    candidate: &[ScrollEntry],
    window_start: usize,
    window_len: usize,
    scroll_value: f64,
    target_id: u64,
    zone: DropZone,
    moved: &HashSet<u64>,
  ) {
    self.clear_highlight();

    let signature = (ron::ser::to_string(candidate).unwrap_or_default(), window_start, window_len);
    if self.rendered.borrow().as_ref() != Some(&signature) {
      let bytes = write_entries_bytes(candidate);
      let objects: Vec<gtk::glib::Object> = ScrollRowObject::from_bytes(&bytes, ENTRY_SIZE)
        .into_iter()
        .skip(window_start)
        .take(window_len)
        .map(|object| object.upcast())
        .collect();
      self.model.replace_all(&objects);

      let rows = self.listbox.observe_children();
      for index in 0..rows.n_items() {
        let Some(row) = rows.item(index).and_then(|item| item.downcast::<gtk::ListBoxRow>().ok()) else { continue };
        row.set_can_target(false);
        let Some(child) = row.child() else { continue };
        child.set_can_target(false);
        if self.row_id(&row).is_some_and(|id| moved.contains(&id)) {
          child.add_css_class(&Strings::DndCssSource.get());
        }
      }
      *self.rendered.borrow_mut() = Some(signature);
    }

    let adjustment = self.shadow.vadjustment();
    let max = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
    adjustment.set_value(scroll_value.clamp(adjustment.lower(), max));

    let class = match zone {
      DropZone::Above => Strings::DndCssAbove.get(),
      DropZone::Onto => Strings::DndCssOnto.get(),
      DropZone::Below => Strings::DndCssBelow.get(),
    };
    if let Some(row) = self.row_for_id(target_id) {
      let hover = Strings::DndCssHover.get();
      self.highlight.set(&row, &[hover.as_str(), class.as_str()]);
    }

    self.real_listbox.add_css_class(&Strings::DndCssPreviewDim.get());
    self.shadow.set_visible(true);
  }

  pub(crate) fn hide(&self) {
    self.clear_highlight();
    self.shadow.set_visible(false);
    self.real_listbox.remove_css_class(&Strings::DndCssPreviewDim.get());
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::{scroll::{flatten_tree, ScrollEntry}, test_support::run_gtk};

  #[test]
  fn the_preview_shows_the_candidate_order_and_never_receives_input() {
    run_gtk(|| {
      let real = gtk::ListBox::new();
      let container = gtk::Overlay::new();
      let preview = DropPreview::new(&container, &real);
      assert!(!preview.shadow.can_target());
      assert!(!preview.listbox.can_target());

      let entries = vec![
        ScrollEntry { id: 1, name: "first".into(), ..Default::default() },
        ScrollEntry { id: 2, name: "second".into(), ..Default::default() },
        ScrollEntry { id: 3, name: "third".into(), ..Default::default() },
      ];
      preview.show(&entries, 0, entries.len(), 0.0, 3, DropZone::Below, &HashSet::from([1]));
      assert!(preview.shadow.is_visible());
      assert!(real.has_css_class(&Strings::DndCssPreviewDim.get()));

      let rows = preview.listbox.observe_children();
      let ids: Vec<u64> = (0..rows.n_items())
        .filter_map(|index| rows.item(index))
        .filter_map(|item| item.downcast::<gtk::ListBoxRow>().ok())
        .filter_map(|row| preview.row_id(&row))
        .collect();
      let expected: Vec<u64> = flatten_tree(&entries).into_iter().map(|(index, _)| entries[index].id).collect();
      assert_eq!(ids, expected);

      preview.hide();
      assert!(!preview.shadow.is_visible());
      assert!(!real.has_css_class(&Strings::DndCssPreviewDim.get()));
    });
  }
}
