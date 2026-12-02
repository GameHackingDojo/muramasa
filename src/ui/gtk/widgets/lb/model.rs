//! Defines our custom model
use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use gtk4 as gtk;
use parking_lot::RwLock;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

mod imp {
  use gtk4 as gtk;
  use std::{cell::RefCell, collections::VecDeque};

  use gtk::{gio, glib, prelude::*, subclass::prelude::*};

  #[derive(Debug, Default)]
  pub struct Model(pub(super) RefCell<VecDeque<glib::Object>>);

  /// Basic declaration of our type for the GObject type system
  #[glib::object_subclass]
  impl ObjectSubclass for Model {
    const NAME: &str = "Model";
    type Type = super::Model;
    type Interfaces = (gio::ListModel,);
  }

  impl ObjectImpl for Model {}

  impl ListModelImpl for Model {
    fn item_type(&self) -> glib::Type { glib::Object::static_type() }
    fn n_items(&self) -> u32 { self.0.borrow().len() as u32 }
    fn item(&self, position: u32) -> Option<glib::Object> { self.0.borrow().get(position as usize).map(|o| o.clone().upcast::<glib::Object>()) }
  }
}

// Public part of the Model type.
glib::wrapper! {
  pub struct Model(ObjectSubclass<imp::Model>) @implements gio::ListModel;
}

pub const MAX_LOADED_ROWS: usize = 60; //120
pub const VISIBLE_ROWS: usize = 20;
pub const PREFETCH_ADD_ROWS: usize = 10; //40

// Constructor for new instances. This simply calls glib::Object::new()
impl Model {
  pub fn new() -> Model { glib::Object::new() }

  pub fn len(&self) -> usize { self.imp().0.borrow().len() }

  pub fn set_item_silent(&self, index: usize, obj: impl IsA<glib::Object>) -> bool {
    let imp = self.imp();
    let mut data = imp.0.borrow_mut();
    let Some(slot) = data.get_mut(index) else { return false };
    *slot = obj.upcast_ref::<glib::Object>().clone();
    true
  }

  ///Add to the beginning, remove from the end.
  /// Two-signal: drain then insert, so GtkListBox only recreates affected rows.
  pub fn add_top_all(&self, objs: &[impl IsA<glib::Object>]) {
    let imp = self.imp();
    let old_len = self.len();
    let chg = objs.len();
    if chg == 0 {
      return;
    }

    if chg >= old_len {
      {
        let mut data = imp.0.borrow_mut();
        data.clear();
        for obj in objs.iter().rev() {
          data.push_front(obj.upcast_ref().clone());
        }
      }
      self.items_changed(0, old_len as u32, self.len() as u32);
    } else {
      let drain_start = {
        let mut data = imp.0.borrow_mut();
        let data_len = data.len();
        let ds = data_len - chg;
        data.drain(ds..);
        ds
      };
      self.items_changed(drain_start as u32, chg as u32, 0);

      {
        let mut data = imp.0.borrow_mut();
        for obj in objs.iter().rev() {
          data.push_front(obj.upcast_ref().clone());
        }
      }
      self.items_changed(0, 0, chg as u32);
    }
  }

  ///Add to the end, remove from the beginning.
  /// Two-signal: drain then insert, so GtkListBox only recreates affected rows.
  pub fn add_bot_all(&self, objs: &[impl IsA<glib::Object>]) {
    let imp = self.imp();
    let old_len = self.len();
    let chg = objs.len();
    if chg == 0 {
      return;
    }

    if chg >= old_len {
      {
        let mut data = imp.0.borrow_mut();
        data.clear();
        for obj in objs {
          data.push_back(obj.upcast_ref().clone());
        }
      }
      self.items_changed(0, old_len as u32, self.len() as u32);
    } else {
      {
        let mut data = imp.0.borrow_mut();
        data.drain(0..chg);
      }
      self.items_changed(0, chg as u32, 0);

      let add_pos = {
        let mut data = imp.0.borrow_mut();
        let pos = data.len();
        for obj in objs {
          data.push_back(obj.upcast_ref().clone());
        }
        pos
      };
      self.items_changed(add_pos as u32, 0, chg as u32);
    }
  }

  ///Replace all items
  pub fn replace_all(&self, objs: &[impl IsA<glib::Object>]) {
    let imp = self.imp();
    let old_len = self.len();
    {
      let mut data = imp.0.borrow_mut();
      data.clear();
      for obj in objs {
        data.push_back(obj.upcast_ref().clone());
      }
    }
    let new_len = self.len();
    self.items_changed(0, old_len as u32, new_len as u32);
  }

  ///Add to the beginning
  pub fn add_top(&self, obj: &impl IsA<glib::Object>) {
    let imp = self.imp();

    {
      let mut data = imp.0.borrow_mut();
      data.push_front(obj.upcast_ref().clone());
    }

    // Emits a signal that 1 item was removed, 0 added at the position index
    self.items_changed(0, 0, 1);
  }

  ///Add to the end
  pub fn add_bot(&self, obj: &impl IsA<glib::Object>) {
    let imp = self.imp();
    let index = {
      // Borrow the data only once and ensure the borrow guard is dropped
      // before we emit the items_changed signal because the view
      // could call get_item / get_n_item from the signal handler to update its state
      let mut data = imp.0.borrow_mut();
      data.push_back(obj.upcast_ref().clone());
      data.len() - 1
    };
    // Emits a signal that 1 item was added, 0 removed at the position index
    self.items_changed(index as u32, 0, 1);
  }

  /// Append `objs` at the end.  If the model would exceed `max`, trim the same
  /// count from the front.  Returns the number of rows trimmed from the front
  /// so the caller can compensate the scroll position.
  pub fn append_capped(&self, objs: &[impl IsA<glib::Object>], max: usize) -> usize {
    let imp = self.imp();
    let add = objs.len();
    if add == 0 {
      return 0;
    }
    let old_len = self.len();
    let trim = (old_len + add).saturating_sub(max);
    if trim > 0 {
      let t = trim.min(old_len);
      {
        let mut d = imp.0.borrow_mut();
        d.drain(0..t);
      }
      self.items_changed(0, t as u32, 0);
    }
    let pos = {
      let mut d = imp.0.borrow_mut();
      let p = d.len();
      for o in objs {
        d.push_back(o.upcast_ref().clone());
      }
      p
    };
    self.items_changed(pos as u32, 0, add as u32);
    trim
  }

  /// Prepend `objs` at the front.  If the model would exceed `max`, trim the
  /// same count from the back.  Returns the number of rows prepended so the
  /// caller can compensate the scroll position upward.
  pub fn prepend_capped(&self, objs: &[impl IsA<glib::Object>], max: usize) -> usize {
    let imp = self.imp();
    let add = objs.len();
    if add == 0 {
      return 0;
    }
    let old_len = self.len();
    let trim = (old_len + add).saturating_sub(max);
    if trim > 0 {
      let remove_from = old_len.saturating_sub(trim);
      {
        let mut d = imp.0.borrow_mut();
        d.truncate(remove_from);
      }
      self.items_changed(remove_from as u32, trim.min(old_len) as u32, 0);
    }
    {
      let mut d = imp.0.borrow_mut();
      for o in objs.iter().rev() {
        d.push_front(o.upcast_ref().clone());
      }
    }
    self.items_changed(0, 0, add as u32);
    add // caller needs to push scroll down by add * row_height
  }

  ///Remove first item
  pub fn remove_first(&self) {
    let imp = self.imp();
    imp.0.borrow_mut().remove(0);
    // Emits a signal that 1 item was removed, 0 added at the position index
    self.items_changed(0, 1, 0);
  }

  ///Remove last item
  pub fn remove_last(&self) {
    let imp = self.imp();
    let len = self.len();
    imp.0.borrow_mut().remove(len - 1);
    // Emits a signal that 1 item was removed, 0 added at the position index
    self.items_changed(len as u32 - 1, 1, 0);
  }

  ///Remove item at index
  pub fn remove(&self, index: usize) {
    let imp = self.imp();
    imp.0.borrow_mut().remove(index as usize);
    // Emits a signal that 1 item was removed, 0 added at the position index
    self.items_changed(index as u32, 1, 0);
  }

  ///Add item at index
  pub fn insert(&self, index: usize, obj: &impl IsA<glib::Object>) {
    let imp = self.imp();

    {
      let mut data = imp.0.borrow_mut();
      data.insert(index, obj.upcast_ref().clone());
    }

    // Emits a signal that 1 item was removed, 0 added at the position index
    self.items_changed(index as u32, 0, 1);
  }

  ///Minimally update the model from old_items to new_items.
  ///Compares (u64, String) pairs — items that match by address AND text
  ///are left untouched so GTK doesn't tear down/recreate those row widgets.
  pub fn replace_diff(&self, old_items: &[(u64, String)], new_items: &[(u64, String)]) {
    let old_len = old_items.len();
    let new_len = new_items.len();

    // find matching prefix
    let prefix = old_items.iter().zip(new_items.iter()).take_while(|(a, b)| a.0 == b.0 && a.1 == b.1).count();
    if prefix == old_len && prefix == new_len {
      return;
    } // nothing changed

    // find matching suffix (starting from end, not overlapping prefix)
    let suffix = old_items[prefix..].iter().rev().zip(new_items[prefix..].iter().rev()).take_while(|(a, b)| a.0 == b.0 && a.1 == b.1).count();

    let old_mid_start = prefix;
    let old_mid_end = old_len - suffix; // exclusive
    let new_mid_start = prefix;
    let new_mid_end = new_len - suffix;

    let rem_len = old_mid_end - old_mid_start;
    let add_len = new_mid_end - new_mid_start;

    if rem_len == add_len && rem_len == 0 {
      return;
    }

    let imp = self.imp();
    {
      let mut data = imp.0.borrow_mut();
      if rem_len > 1 {
        data.drain(old_mid_start..old_mid_end);
      } else if rem_len == 1 {
        data.remove(old_mid_start);
      }
      let mut pos = old_mid_start;
      for obj in &new_items[new_mid_start..new_mid_end] {
        let go = gtk::StringObject::new(&obj.1);
        data.insert(pos, go.upcast::<glib::Object>());
        pos += 1;
      }
    }
    if rem_len > 0 || add_len > 0 {
      self.items_changed(old_mid_start as u32, rem_len as u32, add_len as u32);
    }
  }

  /// Like `replace_diff` but inserts pre-built objects instead of creating StringObjects.
  /// `new_objects` must have the same length as `new_cache`.
  pub fn replace_diff_cache(&self, old_cache: &[(u64, String)], new_cache: &[(u64, String)], new_objects: &[glib::Object]) {
    let old_len = old_cache.len();
    let new_len = new_cache.len();
    debug_assert_eq!(new_len, new_objects.len());

    let prefix = old_cache.iter().zip(new_cache.iter()).take_while(|(a, b)| a.0 == b.0 && a.1 == b.1).count();
    if prefix == old_len && prefix == new_len {
      return;
    }

    let suffix = old_cache[prefix..].iter().rev().zip(new_cache[prefix..].iter().rev()).take_while(|(a, b)| a.0 == b.0 && a.1 == b.1).count();

    let old_mid_start = prefix;
    let old_mid_end = old_len - suffix;
    let new_mid_start = prefix;
    let new_mid_end = new_len - suffix;

    let rem_len = old_mid_end - old_mid_start;
    let add_len = new_mid_end - new_mid_start;

    if rem_len == add_len && rem_len == 0 {
      return;
    }

    let imp = self.imp();
    {
      let mut data = imp.0.borrow_mut();
      if rem_len > 1 {
        data.drain(old_mid_start..old_mid_end);
      } else if rem_len == 1 {
        data.remove(old_mid_start);
      }
      for (i, obj) in new_objects[new_mid_start..new_mid_end].iter().enumerate() {
        data.insert(old_mid_start + i, obj.clone());
      }
    }
    self.items_changed(old_mid_start as u32, rem_len as u32, add_len as u32);
  }

  pub fn signal_chg(&self) {
    let len = self.len() as u32;
    self.items_changed(0, len, len);
  }

  /// Create a vertical GtkScrollbar for virtual scrolling over in-memory data.
  /// `total` is the total number of items; `loader(start, count, end_pos)` returns triples
  /// `(identity, display_text, object)` at indices `start..start+count` and sets
  /// `end_pos` to the index right after the last returned item (used for prefetch).
  /// `identity+display_text` are used for diff — rows with matching pairs keep their widgets.
  /// `prefetch` — number of edge items to add incrementally (0 = always full-replace).
  /// Returns the scrollbar and a handle for refreshing/jumping.
  pub fn handle_virtual(&self, total: usize, loader: impl Fn(usize, usize, &mut usize) -> Vec<(u64, String, glib::Object)> + 'static, prefetch: usize) -> Option<(gtk::Scrollbar, VirtualScrollHandle)> {
    if total == 0 {
      return None;
    }

    let max_ws = total.saturating_sub(MAX_LOADED_ROWS);
    let page_size = std::cmp::min(MAX_LOADED_ROWS, total) as f64;

    let adj = gtk::Adjustment::new(0.0, 0.0, total as f64, 1.0, page_size, page_size);
    let scrollbar = gtk::Scrollbar::new(gtk::Orientation::Vertical, Some(&adj));

    let model = self.clone();
    let win_start = Arc::new(RwLock::new(0usize));
    let window_end = Arc::new(RwLock::new(0usize));
    let content_cache: Arc<RwLock<Vec<(u64, String)>>> = Arc::new(RwLock::new(Vec::new()));

    // Start empty — the first jump_to_force or value_changed populates data.
    let empty: Vec<glib::Object> = Vec::new();
    self.replace_all(&empty);
    *content_cache.write() = Vec::new();
    *win_start.write() = 0;
    *window_end.write() = 0;

    let loader_c: Arc<dyn Fn(usize, usize, &mut usize) -> Vec<(u64, String, glib::Object)>> = Arc::new(loader);

    let pf = prefetch;
    let loader_close = loader_c.clone();
    let win_start_close = win_start.clone();
    let window_end_close = window_end.clone();
    let cache_close = content_cache.clone();
    let model_c = model.clone();
    adj.connect_value_changed(move |a| {
      let target = (a.value() as usize).min(max_ws);
      let model_len = model_c.len();
      let mut ws = win_start_close.write();

      if model_len == 0 {
        // First load — populate from the scroll target
        let mut end = 0;
        let triples = loader_close(target, MAX_LOADED_ROWS, &mut end);
        if !triples.is_empty() {
          let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
          *cache_close.write() = triples.iter().map(|t| (t.0, t.1.clone())).collect();
          model_c.replace_all(&objects);
          *window_end_close.write() = end;
          *ws = target;
        }
        return;
      }
      if target == *ws {
        return;
      }

      if target > *ws {
        let gap = target - *ws;

        if pf == 0 || gap >= model_len {
          let mut end = 0;
          let triples = loader_close(target, MAX_LOADED_ROWS, &mut end);
          if !triples.is_empty() {
            let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
            *cache_close.write() = triples.iter().map(|t| (t.0, t.1.clone())).collect();
            model_c.replace_all(&objects);
            *window_end_close.write() = end;
          }
          *ws = target; // sync even on empty load to prevent phantom scroll accumulation
        } else {
          let end_of_win = *window_end_close.read();
          let avail = total.saturating_sub(end_of_win);
          let shift = gap.min(avail).min(model_len.saturating_sub(1)).min(pf);
          if shift > 0 {
            let mut end = 0;
            let triples = loader_close(end_of_win, shift, &mut end);
            if !triples.is_empty() {
              let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
              model_c.append_capped(&objects, MAX_LOADED_ROWS);
              let mut cache = cache_close.write();
              for t in &triples {
                cache.push((t.0, t.1.clone()));
              }
              let trim = objects.len().min(cache.len());
              cache.drain(0..trim);
              *window_end_close.write() = end;
              *ws += objects.len();
            } else {
              // prefetch returned nothing — sync ws so next event doesn't
              // accumulate phantom scrolls.
              *ws = *ws + shift;
            }
          }
        }
      } else {
        let gap = *ws - target;

        if pf == 0 || gap >= model_len {
          let mut end = 0;
          let triples = loader_close(target, MAX_LOADED_ROWS, &mut end);
          if !triples.is_empty() {
            let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
            *cache_close.write() = triples.iter().map(|t| (t.0, t.1.clone())).collect();
            model_c.replace_all(&objects);
            *window_end_close.write() = end;
          }
          *ws = target; // sync even on empty load to prevent phantom scroll accumulation
        } else {
          let shift = gap.min(*ws).min(model_len.saturating_sub(1)).min(pf);
          if shift > 0 {
            let mut end = 0;
            let triples = loader_close(*ws - shift, shift, &mut end);
            if !triples.is_empty() {
              let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
              model_c.prepend_capped(&objects, MAX_LOADED_ROWS);
              let mut cache = cache_close.write();
              for t in triples.iter().rev() {
                cache.insert(0, (t.0, t.1.clone()));
              }
              let trim = objects.len().min(cache.len());
              let new_len = cache.len() - trim;
              cache.truncate(new_len);
              *window_end_close.write() = end;
              *ws -= objects.len();
            } else {
              // prefetch returned nothing — sync ws so next event doesn't
              // accumulate phantom scrolls.
              *ws = ws.saturating_sub(shift);
            }
          }
        }
      }
    });

    let handle = VirtualScrollHandle {
      model,
      win_start,
      adj: adj.clone(),
      total,
      max_ws,
      loader: loader_c,
      content_cache,
      view_vadj: None,
      visible: Rc::new(Cell::new(true)),
    };

    Some((scrollbar, handle))
  }

  /// Create a vertical GtkScrollbar that drives virtual scrolling over in-memory
  /// data (the `loader` closure), while keeping the native ScrolledWindow
  /// viewport snapped to the top of the freshly loaded window — the same
  /// behaviour the file-backed [`Model::handle_scrl`] uses, which scrolls like a
  /// normal list.
  ///
  /// `total` is the number of items; `loader(start, count, end_pos)` returns
  /// triples `(identity, display_text, object)` at indices `start..start+count`
  /// and sets `end_pos` to the index right after the last returned item.
  /// `vadj` is the ScrolledWindow's own vertical adjustment: after every window
  /// load it is (deferred) snapped to the top so the visible rows are always
  /// `position..position+VISIBLE_ROWS`. The returned scrollbar spans the full
  /// dataset and drives the position; `saved_pos` is the initial scroll
  /// position in rows.
  pub fn handle_virtual_native(&self, total: usize, loader: impl Fn(usize, usize, &mut usize) -> Vec<(u64, String, glib::Object)> + 'static, vadj: &gtk::Adjustment, saved_pos: usize) -> Option<(gtk::Scrollbar, VirtualScrollHandle)> {
    if total == 0 {
      return None;
    }

    let max_ws = total.saturating_sub(MAX_LOADED_ROWS);
    let saved_pos = saved_pos.min(max_ws);
    let page_size = VISIBLE_ROWS as f64;

    let adj = gtk::Adjustment::new(saved_pos as f64, 0.0, total as f64, 1.0, page_size, page_size);
    let scrollbar = gtk::Scrollbar::new(gtk::Orientation::Vertical, Some(&adj));

    let model = self.clone();
    let win_start = Arc::new(RwLock::new(0usize));
    let content_cache: Arc<RwLock<Vec<(u64, String)>>> = Arc::new(RwLock::new(Vec::new()));

    // Start empty — the first value_changed or jump_to_force populates data.
    let empty: Vec<glib::Object> = Vec::new();
    self.replace_all(&empty);
    *content_cache.write() = Vec::new();
    *win_start.write() = saved_pos;

    let loader_c: Arc<dyn Fn(usize, usize, &mut usize) -> Vec<(u64, String, glib::Object)>> = Arc::new(loader);

    let loader_close = loader_c.clone();
    let win_start_close = win_start.clone();
    let cache_close = content_cache.clone();
    let model_c = model.clone();
    let vadj_c = vadj.clone();
    adj.connect_value_changed(move |a| {
      // The scrollbar value is the dataset row shown at the top of the viewport
      // (linear mapping, like a normal list). Near the end the window is simply
      // shorter — the loader clamps `end` to `total`.
      let target = a.value() as usize;
      let model_len = model_c.len();
      let mut ws = win_start_close.write();

      let loaded = if model_len == 0 {
        // First load — populate from the scroll target.
        let mut end = 0;
        let triples = loader_close(target, MAX_LOADED_ROWS, &mut end);
        if triples.is_empty() {
          false
        } else {
          let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
          *cache_close.write() = triples.iter().map(|t| (t.0, t.1.clone())).collect();
          model_c.replace_all(&objects);
          *ws = target;
          true
        }
      } else if target == *ws {
        false
      } else {
        // Load the window starting exactly at `target` so the visible slice is
        // always `target..target+VISIBLE_ROWS`. Overlapping windows go through
        // a diff so GTK only recreates the rows that actually changed.
        let mut end = 0;
        let triples = loader_close(target, MAX_LOADED_ROWS, &mut end);
        if triples.is_empty() {
          // Sync even on empty load to prevent phantom scroll accumulation.
          *ws = target;
          false
        } else {
          let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
          let new_cache: Vec<_> = triples.iter().map(|t| (t.0, t.1.clone())).collect();
          let old_cache = cache_close.read().clone();
          model_c.replace_diff_cache(&old_cache, &new_cache, &objects);
          *cache_close.write() = new_cache;
          *ws = target;
          true
        }
      };
      drop(ws);

      if loaded {
        // Keep the native viewport at the top of the freshly loaded window so
        // the visible rows are exactly `target..target+VISIBLE_ROWS`. Deferred
        // so GTK has processed the model change before we touch the vadj.
        let vadj_d = vadj_c.clone();
        let model_d = model_c.clone();
        gtk::glib::source::idle_add_local(move || {
          let ml = model_d.len();
          if ml > 0 {
            vadj_d.set_value(vadj_d.lower());
          }
          gtk::glib::ControlFlow::Break
        });
      }
    });

    let handle = VirtualScrollHandle {
      model,
      win_start,
      adj: adj.clone(),
      total,
      max_ws,
      loader: loader_c,
      content_cache,
      view_vadj: Some(vadj.clone()),
      visible: Rc::new(Cell::new(true)),
    };

    Some((scrollbar, handle))
  }

  /// Create a vertical GtkScrollbar that drives virtual scrolling.
  /// Uses direct file I/O (seek + read) instead of mmap.
  /// When all items fit in one window, loads them and returns `None` so the
  /// native ScrolledWindow handles mouse wheel scrolling normally.
  pub fn handle_scrl<T: crate::ui::gtk::widgets::lb::virtual_scroll::ListRow + glib::prelude::IsA<glib::Object>>(&self, path: impl AsRef<std::path::Path>, entry_size: usize, start_pos: Option<usize>, vadj: &gtk::Adjustment) -> Option<gtk::Scrollbar> {
    use std::io::{Read, Seek, SeekFrom};

    let file = std::fs::File::open(path.as_ref()).ok()?;
    let total_len = file.metadata().ok()?.len() as usize;
    let total = if entry_size > 0 { total_len / entry_size } else { 0 };
    if total == 0 {
      self.replace_all(&[] as &[glib::Object]);
      return None;
    }

    let file = Arc::new(RwLock::new(file));

    let model_c = self.clone();
    let max_ws = total.saturating_sub(MAX_LOADED_ROWS);
    let saved_value = start_pos.unwrap_or(0);
    let initial_ws = saved_value.min(max_ws);
    let init_viewport_offset = saved_value.saturating_sub(max_ws).min(MAX_LOADED_ROWS - VISIBLE_ROWS);
    let win_start = Arc::new(RwLock::new(initial_ws));

    // Load initial window at initial_ws. Diff against the current rows so
    // unchanged rows keep their widgets (and live-read values); only rows
    // that were actually added/removed/edited get rebuilt. A full replace
    // re-seeds every row from the bin's persisted value, which flashes all
    // visible values to `-`/stale until the next live-read tick.
    let diff_used = {
      let n = std::cmp::min(total.saturating_sub(initial_ws), MAX_LOADED_ROWS);
      let bp = if total <= MAX_LOADED_ROWS { 0 } else { initial_ws * entry_size };
      let _ = file.write().seek(SeekFrom::Start(bp as u64));
      let size = n * entry_size;
      let mut buf = vec![0u8; size];
      let n_read = file.write().read(&mut buf).unwrap_or(0);
      buf.truncate(n_read);
      let objs = T::from_bytes(&buf, entry_size);
      let items: Vec<_> = objs.iter().take(n).cloned().map(|o| o.upcast::<glib::Object>()).collect();
      let new_cache: Vec<(u64, String)> = items.iter().filter_map(|o| o.downcast_ref::<T>().and_then(|t| t.row_key())).collect();
      let old_cache: Vec<(u64, String)> = (0..self.len()).filter_map(|i| self.item(i as u32)).filter_map(|o| o.downcast_ref::<T>().and_then(|t| t.row_key())).collect();
      // Diff only when every row (old and new) exposes a stable key.
      if new_cache.len() == items.len() && old_cache.len() == self.len() {
        self.replace_diff_cache(&old_cache, &new_cache, &items);
        true
      } else {
        self.replace_all(&items);
        false
      }
    };

    if false {
      crate::log!("[handle_scrl] total={} MAX_LOADED_ROWS={} initial_ws={} saved_value={} -> {}", total, MAX_LOADED_ROWS, initial_ws, saved_value, if total <= MAX_LOADED_ROWS { "None (data fits)" } else { "Some (virtual scroll)" });
    }
    // All items fit in one window — no virtual scrollbar needed
    if total <= MAX_LOADED_ROWS {
      // The diff path already emitted precise items_changed signals with the
      // correct removals, so GTK drops stale rows on its own. Only a full
      // replace needs a blanket re-signal to force the ListBox to re-read.
      if !diff_used {
        self.signal_chg();
      }
      return None;
    }

    let page_size = VISIBLE_ROWS as f64;
    let adj = gtk::Adjustment::new(saved_value as f64, 0.0, total as f64, 1.0, page_size, page_size);
    let scrollbar = gtk::Scrollbar::new(gtk::Orientation::Vertical, Some(&adj));

    fn load_entries<T: crate::ui::gtk::widgets::lb::virtual_scroll::ListRow + glib::prelude::IsA<glib::Object>>(file: &RwLock<std::fs::File>, bp: usize, count: usize, entry_size: usize) -> Vec<glib::Object> {
      use std::io::{Read, Seek, SeekFrom};
      let _ = file.write().seek(SeekFrom::Start(bp as u64));
      let size = count * entry_size;
      let mut buf = vec![0u8; size];
      let n = file.write().read(&mut buf).unwrap_or(0);
      buf.truncate(n);
      let objs = T::from_bytes(&buf, entry_size);
      objs.iter().take(count).cloned().map(|o| o.upcast::<glib::Object>()).collect()
    }

    let file_c = file.clone();
    let vadj_c = vadj.clone();
    adj.connect_value_changed(move |a| {
      let value = a.value() as usize;
      let new_ws = value.min(max_ws);
      let mut ws = win_start.write();

      if new_ws != *ws {
        let bp = new_ws * entry_size;
        let items = load_entries::<T>(&file_c, bp, MAX_LOADED_ROWS, entry_size);
        if !items.is_empty() {
          model_c.replace_all(&items);
          *ws = new_ws;
        }
      }
      let ws_val = *ws;
      drop(ws);

      let offset = if value > ws_val + MAX_LOADED_ROWS - VISIBLE_ROWS { MAX_LOADED_ROWS - VISIBLE_ROWS } else { value.saturating_sub(ws_val) };

      // Defer viewport correction to let GTK process model changes
      let vadj_d = vadj_c.clone();
      let model_d = model_c.clone();
      gtk::glib::source::idle_add_local(move || {
        let max_vadj = (vadj_d.upper() - vadj_d.page_size()).max(0.0);
        let ml = model_d.len();
        if max_vadj > 0.0 && ml > 0 {
          let ratio = (offset as f64) / (ml as f64);
          vadj_d.set_value(vadj_d.lower() + ratio * max_vadj);
        }
        gtk::glib::ControlFlow::Break
      });
    });

    // Set initial viewport position (deferred so GTK has processed initial replace_all)
    if init_viewport_offset > 0 {
      let vadj_i = vadj.clone();
      let model_i = self.clone();
      gtk::glib::source::idle_add_local(move || {
        let max_vadj = (vadj_i.upper() - vadj_i.page_size()).max(0.0);
        let ml = model_i.len();
        if max_vadj > 0.0 && ml > 0 {
          let ratio = (init_viewport_offset as f64) / (ml as f64);
          vadj_i.set_value(vadj_i.lower() + ratio * max_vadj);
        }
        gtk::glib::ControlFlow::Break
      });
    }

    Some(scrollbar)
  }
}

/// Handle returned by [`Model::handle_virtual`] for refreshing or jumping.
pub struct VirtualScrollHandle {
  pub model: Model,
  pub win_start: Arc<RwLock<usize>>,
  pub adj: gtk::Adjustment,
  pub total: usize,
  pub max_ws: usize,
  pub loader: Arc<dyn Fn(usize, usize, &mut usize) -> Vec<(u64, String, glib::Object)>>,
  pub content_cache: Arc<RwLock<Vec<(u64, String)>>>,
  /// Native ScrolledWindow adjustment, if the window should be snapped to the
  /// top after a jump (set by [`Model::handle_virtual_native`]).
  pub view_vadj: Option<gtk::Adjustment>,
  /// Whether the view is currently on screen.
  ///
  /// The owner of the widget flips this from its map signal. Default is true so
  /// a handle nobody wired up still behaves as before.
  pub visible: Rc<Cell<bool>>,
}

impl VirtualScrollHandle {
  /// Re-load the current window — only updates rows whose content changed.
  ///
  /// Skipped while the view is not on screen.  A reload runs the loader -- a
  /// read out of the target process plus a full decode -- and then diffs the
  /// result against rows nobody is looking at, so on a minimised window, one
  /// behind another, or a tab that is not selected it was pure waste several
  /// times a second.  It also read as resize stutter, because a reload landing
  /// mid-drag re-lays-out the exact rows the drag is already re-measuring.
  ///
  /// The rows are not marked stale, so the first refresh after the view comes
  /// back picks everything up.
  pub fn refresh(&self) {
    if !self.visible.get() {
      return;
    }
    let ws = *self.win_start.read();
    let mut end = 0;
    let triples = (self.loader)(ws, MAX_LOADED_ROWS, &mut end);
    if triples.is_empty() {
      return;
    }
    let new_cache: Vec<_> = triples.iter().map(|t| (t.0, t.1.clone())).collect();
    let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
    let old_cache = self.content_cache.read().clone();
    self.model.replace_diff_cache(&old_cache, &new_cache, &objects);
    *self.content_cache.write() = new_cache;
  }

  /// Jump to (and load) a specific position in the virtual-scroll range.
  pub fn jump_to(&self, pos: usize) {
    let pos = pos.min(self.max_ws);
    self.adj.set_value(pos as f64);
  }

  /// Jump to a position even when the model is empty (handles initial load before attach).
  /// Returns `true` if data was loaded, `false` if the loader returned nothing.
  pub fn jump_to_force(&self, pos: usize) -> bool {
    let pos = pos.min(self.max_ws);
    *self.win_start.write() = pos;
    let mut end = 0;
    let triples = (self.loader)(pos, MAX_LOADED_ROWS, &mut end);
    if triples.is_empty() {
      return false;
    }
    let objects: Vec<_> = triples.iter().map(|t| t.2.clone()).collect();
    *self.content_cache.write() = triples.iter().map(|t| (t.0, t.1.clone())).collect();
    self.model.replace_all(&objects);
    self.adj.set_value(pos as f64);
    if let Some(ref vadj) = self.view_vadj {
      let ml = self.model.len();
      let vadj = vadj.clone();
      gtk::glib::source::idle_add_local(move || {
        if ml > 0 {
          vadj.set_value(vadj.lower());
        }
        gtk::glib::ControlFlow::Break
      });
    }
    true
  }
}
