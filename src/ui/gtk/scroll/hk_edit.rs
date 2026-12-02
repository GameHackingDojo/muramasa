// ── Per-entry hotkeys editor ───────────────────────────────────────────────
//
// The Hotkeys section of the entry dialog (`show_entry_dialog`).  Each row is
// one `EntryHotkey`: a combo, one of the twenty-four action verbs, up to two
// operands, a description, and an active flag.
//
// The editor lives in a window of its own (`HotkeysWindow`) rather than inline
// in the entry dialog.  Inline, it was tall -- list, toolbar, a six-row form --
// and opening it grew the entry dialog to fit; GTK does not shrink a window
// again once it has grown for a child, so cancelling the editor left the dialog
// at its tallest.  Nothing here blocks the main loop: the editor window is an
// ordinary GTK window and only the capture dialog is borrowed, which by now
// delivers its result through a callback instead of a nested loop.
//
// Rows are rebuilt from an idle callback: the row that triggers a rebuild can be
// the very button being destroyed, and GTK does not allow that from inside the
// button's own signal handler.
use crate::ui::gtk::hotkeys;
use crate::ui::gtk::strings::Strings;
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::RefCell, rc::Rc, sync::Arc};

/// Everything the section needs in order to redraw itself.
struct Ctx {
  /// Parent for the capture dialog — the entry dialog window.
  parent: gtk::ApplicationWindow,
  store: Arc<RwLock<Vec<black_box::EntryHotkey>>>,
  /// Told whenever the stored list changes, so a summary elsewhere (the entry
  /// dialog's row) can show the current count without owning the editor.
  on_change: Rc<dyn Fn()>,
  /// Index of the row the inline editor is editing, or `None` when adding.
  editing: Rc<RefCell<Option<usize>>>,
  list: gtk::ListBox,
  editor: gtk::Frame,
  edit_btn: gtk::Button,
  del_btn: gtk::Button,
  // Editor widgets, kept so they can be repopulated when the row changes.
  combo_lbl: gtk::Label,
  action_dd: gtk::DropDown,
  value_lbl: gtk::Label,
  value_entry: gtk::Entry,
  value2_lbl: gtk::Label,
  value2_entry: gtk::Entry,
  desc_entry: gtk::Entry,
  active_cb: gtk::CheckButton,
  fire_once_cb: gtk::CheckButton,
  ipad: i32,
}

/// Build the editor's content.
///
/// The store is passed in rather than created here because it outlives this
/// widget: the caller keeps it, hands the same one to every later build, and
/// reads it when the entry dialog is accepted.  `on_change` fires whenever the
/// stored list changes, including when the last row is removed.
pub(crate) fn hotkeys_section(
  parent: &gtk::ApplicationWindow,
  store: Arc<RwLock<Vec<black_box::EntryHotkey>>>,
  on_change: impl Fn() + 'static,
) -> gtk::Widget {
  let consts = crate::CONSTS.clone();
  let (ipad, margin, upad) = (consts.ipad, consts.margin, consts.upad);

  let outer = gtk::Box::new(gtk::Orientation::Vertical, ipad);

  let title = gtk::Label::new(Some(&Strings::SetHkLblHotkeys.get()));
  title.set_xalign(0.0);
  outer.append(&title);

  let list = gtk::ListBox::new();
  list.set_selection_mode(gtk::SelectionMode::Single);
  list.add_css_class("boxed-list");
  // `vexpand` lets a long list grow when the dialog is roomy; the minimum keeps
  // a one- or two-row list from looking like an empty panel.
  let list_scroll = gtk::ScrolledWindow::builder().vexpand(true).min_content_height(90).build();
  list_scroll.add_css_class("boxed-list-scroll");
  list_scroll.set_child(Some(&list));
  outer.append(&list_scroll);

  let add_btn = gtk::Button::with_label(&Strings::SetHkBtnAdd.get());
  let edit_btn = gtk::Button::with_label(&Strings::SetHkChange.get());
  let del_btn = gtk::Button::with_label(&Strings::SetHkRemove.get());
  let tools = gtk::Box::new(gtk::Orientation::Horizontal, ipad);
  tools.append(&add_btn);
  tools.append(&edit_btn);
  tools.append(&del_btn);
  outer.append(&tools);

  // ── Inline editor ──
  let editor = gtk::Frame::new(None);
  editor.set_visible(false);
  let egrid = gtk::Grid::new();
  egrid.set_row_spacing(upad);
  egrid.set_column_spacing(upad);
  egrid.set_margin_all(margin);

  // A captured combo is shown read-only: recording one means going through the
  // capture dialog, and letting the user hand-type a combo would put a second,
  // differently-valid syntax into the same field.
  let combo_lbl = gtk::Label::new(None);
  combo_lbl.set_xalign(0.0);
  combo_lbl.add_css_class("monospace");
  combo_lbl.set_width_chars(18);
  let combo_cap_btn = gtk::Button::with_label(&Strings::SetHkCapture.get());
  combo_cap_btn.set_halign(gtk::Align::Start);
  let combo_col = gtk::Box::new(gtk::Orientation::Vertical, 4);
  combo_col.append(&combo_lbl);
  combo_col.append(&combo_cap_btn);
  egrid.attach(&row_label(&Strings::SetHkLblCombo.get()), 0, 0, 1, 1);
  egrid.attach(&combo_col, 1, 0, 1, 1);

  let action_dd = gtk::DropDown::builder().model(&action_model()).build();
  egrid.attach(&row_label(&Strings::SetHkLblAction.get()), 0, 1, 1, 1);
  egrid.attach(&action_dd, 1, 1, 1, 1);

  let value_entry = gtk::Entry::new();
  value_entry.set_hexpand(true);
  let value_lbl = row_label(&Strings::SetHkLblValue.get());
  egrid.attach(&value_lbl, 0, 2, 1, 1);
  egrid.attach(&value_entry, 1, 2, 1, 1);

  // Only "between" has an upper bound, so this row exists for exactly one pair of
  // verbs.  It is hidden rather than absent so the grid does not leave a gap for
  // the other twenty-two.
  let value2_entry = gtk::Entry::new();
  value2_entry.set_hexpand(true);
  let value2_lbl = row_label(&Strings::SetHkLblValue2.get());
  egrid.attach(&value2_lbl, 0, 3, 1, 1);
  egrid.attach(&value2_entry, 1, 3, 1, 1);

  let desc_entry = gtk::Entry::new();
  desc_entry.set_hexpand(true);
  egrid.attach(&row_label(&Strings::SetHkLblDesc.get()), 0, 4, 1, 1);
  egrid.attach(&desc_entry, 1, 4, 1, 1);

  let active_cb = gtk::CheckButton::with_label(&Strings::SetHkLblActive.get());
  active_cb.set_active(true);
  // Whether a held key fires once or keeps firing.  It sits next to "Active"
  // because both are about how the hotkey behaves rather than what it does.
  let fire_once_cb = gtk::CheckButton::with_label(&Strings::SetHkLblFireOnce.get());
  fire_once_cb.set_active(true);
  fire_once_cb.set_tooltip_text(Some(&Strings::SetHkTipFireOnce.get()));
  let cbs = gtk::Box::new(gtk::Orientation::Horizontal, ipad);
  cbs.append(&active_cb);
  cbs.append(&fire_once_cb);
  egrid.attach(&cbs, 1, 5, 1, 1);

  let ok_hk = gtk::Button::with_label(&Strings::SetHkBtnOk.get());
  ok_hk.add_css_class("suggested-action");
  let cancel_hk = gtk::Button::with_label(&Strings::SetHkBtnCancel.get());
  let edit_btns = gtk::Box::new(gtk::Orientation::Horizontal, ipad);
  edit_btns.set_halign(gtk::Align::End);
  edit_btns.append(&cancel_hk);
  edit_btns.append(&ok_hk);
  egrid.attach(&edit_btns, 1, 6, 1, 1);

  editor.set_child(Some(&egrid));
  outer.append(&editor);

  let note = gtk::Label::new(Some(&Strings::SetHkEditorNote.get()));
  note.set_xalign(0.0);
  note.set_wrap(true);
  note.add_css_class("dim-label");
  outer.append(&note);

  let ctx = Rc::new(Ctx {
    parent: parent.clone(),
    store,
    on_change: Rc::new(on_change),
    editing: Rc::new(RefCell::new(None)),
    list: list.clone(),
    editor: editor.clone(),
    edit_btn: edit_btn.clone(),
    del_btn: del_btn.clone(),
    combo_lbl: combo_lbl.clone(),
    action_dd: action_dd.clone(),
    value_lbl: value_lbl.clone(),
    value_entry: value_entry.clone(),
    value2_lbl: value2_lbl.clone(),
    value2_entry: value2_entry.clone(),
    desc_entry: desc_entry.clone(),
    active_cb: active_cb.clone(),
    fire_once_cb: fire_once_cb.clone(),
    ipad,
  });

  // ── Signals ──
  {
    let ctx = ctx.clone();
    add_btn.connect_clicked(move |_| {
      *ctx.editing.borrow_mut() = None;
      load_editor(&ctx, None);
      ctx.editor.set_visible(true);
      ctx.list.select_row(None::<&gtk::ListBoxRow>);
    });
  }
  {
    let ctx = ctx.clone();
    edit_btn.connect_clicked(move |_| {
      if let Some(i) = selected_index(&ctx) {
        *ctx.editing.borrow_mut() = Some(i);
        let hk = ctx.store.read().get(i).cloned();
        load_editor(&ctx, hk.as_ref());
        ctx.editor.set_visible(true);
      }
    });
  }
  {
    let ctx = ctx.clone();
    del_btn.connect_clicked(move |_| {
      if let Some(i) = selected_index(&ctx) {
        {
          let mut v = ctx.store.write();
          if i < v.len() {
            v.remove(i);
          }
        }
        ctx.list.select_row(None::<&gtk::ListBoxRow>);
        close_editor(&ctx);
        rebuild(&ctx, None);
      }
    });
  }
  {
    // Selection is the only thing that enables Edit/Remove.
    let ctx = ctx.clone();
    list.connect_row_selected(move |_, _| sync_toolbar(&ctx));
  }
  {
    let ctx = ctx.clone();
    cancel_hk.connect_clicked(move |_| {
      ctx.list.select_row(None::<&gtk::ListBoxRow>);
      close_editor(&ctx);
      sync_toolbar(&ctx);
    });
  }
  {
    let ctx = ctx.clone();
    ok_hk.connect_clicked(move |_| {
      let combo = ctx.combo_lbl.text().to_string();
      if combo.is_empty() {
        // Nothing was recorded, so there is no hotkey to save.
        close_editor(&ctx);
        return;
      }
      let Some(action) = hotkeys::ENTRY_ACTIONS.get(ctx.action_dd.selected() as usize).map(|(a, _)| *a) else { return };
      let hk = black_box::EntryHotkey {
        combo: hotkeys::canon_combo(&combo),
        action: action.to_string(),
        description: ctx.desc_entry.text().to_string(),
        // Stripped on save as well as on send, so what the RON records is what
        // the dispatcher will actually be handed.  Only a string scan's operand
        // can hold the separator at all, but stripping is cheap and being right
        // in one place beats being right in two.
        value: if hotkeys::action_needs_value(action) { hotkeys::sanitize_operand(&ctx.value_entry.text()) } else { String::new() },
        value2: if hotkeys::action_needs_value2(action) { hotkeys::sanitize_operand(&ctx.value2_entry.text()) } else { String::new() },
        active: ctx.active_cb.is_active(),
        fire_once: ctx.fire_once_cb.is_active(),
      };
      // An edit keeps the row where it was; a new one goes on the end.  Either
      // way the saved row is re-selected so the toolbar stays live and the user
      // can see what was just stored.
      let selected = {
        let mut v = ctx.store.write();
        match *ctx.editing.borrow() {
          Some(i) if i < v.len() => {
            v[i] = hk;
            Some(i)
          }
          _ => {
            v.push(hk);
            Some(v.len() - 1)
          }
        }
      };
      close_editor(&ctx);
      rebuild(&ctx, selected);
    });
  }
  {
    // How many operands a verb takes is not a property of this editor: it comes
    // from the verb table, which in turn asks the scan type.  So switching verb
    // here cannot disagree with what the scanner will do with the value.
    let ctx = ctx.clone();
    action_dd.connect_selected_notify(move |dd| {
      let action = hotkeys::ENTRY_ACTIONS.get(dd.selected() as usize).map(|(a, _)| *a).unwrap_or("");
      set_operands_shown(&ctx, hotkeys::action_needs_value(action), hotkeys::action_needs_value2(action));
    });
  }
  {
    // Recording a combo is non-blocking; the completion arrives as a callback,
    // so this handler returns while the capture dialog is still open.
    let ctx = ctx.clone();
    combo_cap_btn.connect_clicked(move |_| {
      let ctx2 = ctx.clone();
      hotkeys::capture_hotkey(&ctx.parent, move |combo| {
        // Cancelling clears the field, so a half-finished editor can never be
        // saved with a stale combo from a previous attempt.
        ctx2.combo_lbl.set_text(combo.as_deref().unwrap_or(""));
      });
    });
  }

  rebuild(&ctx, None);
  outer.upcast::<gtk::Widget>()
}

/// `DropDown` model of the action labels, in `ENTRY_ACTIONS` order: the eight
/// entry verbs, then one row per comparison for rescans, then the same for fresh
/// scans.
fn action_model() -> gtk::StringList {
  let labels: Vec<String> = hotkeys::ENTRY_ACTIONS.iter().map(|(_, s)| s.get()).collect();
  gtk::StringList::new(&labels.iter().map(|s| s.as_str()).collect::<Vec<&str>>())
}

/// A left-aligned, non-wrapping grid row label.
fn row_label(text: &str) -> gtk::Label {
  let l = gtk::Label::new(Some(text));
  l.set_xalign(0.0);
  l
}

/// The selected row's index, ignoring the placeholder row shown for an empty
/// list (which is never selectable but reports an index of 0).
fn selected_index(ctx: &Rc<Ctx>) -> Option<usize> {
  if ctx.store.read().is_empty() {
    return None;
  }
  ctx.list.selected_row().map(|row| row.index().max(0) as usize)
}

/// Hide and reset the inline editor.
fn close_editor(ctx: &Rc<Ctx>) {
  *ctx.editing.borrow_mut() = None;
  ctx.editor.set_visible(false);
}

/// Show or hide the two operand rows.  The second is never shown without the
/// first, since a verb that wants an upper bound always wants a lower one.
fn set_operands_shown(ctx: &Rc<Ctx>, needs: bool, needs2: bool) {
  ctx.value_lbl.set_visible(needs);
  ctx.value_entry.set_visible(needs);
  ctx.value_entry.set_sensitive(needs);
  ctx.value2_lbl.set_visible(needs && needs2);
  ctx.value2_entry.set_visible(needs && needs2);
  ctx.value2_entry.set_sensitive(needs && needs2);
}

/// Repopulate the inline editor from a stored hotkey (or from defaults).
fn load_editor(ctx: &Rc<Ctx>, hk: Option<&black_box::EntryHotkey>) {
  ctx.combo_lbl.set_text(hk.map(|h| h.combo.as_str()).unwrap_or(""));
  let action = hk.map(|h| h.action.as_str()).unwrap_or("toggle");
  ctx.action_dd.set_selected(hotkeys::action_index(action));
  ctx.value_entry.set_text(hk.map(|h| h.value.as_str()).unwrap_or(""));
  ctx.value2_entry.set_text(hk.map(|h| h.value2.as_str()).unwrap_or(""));
  ctx.desc_entry.set_text(hk.map(|h| h.description.as_str()).unwrap_or(""));
  ctx.active_cb.set_active(hk.map(|h| h.active).unwrap_or(true));
  ctx.fire_once_cb.set_active(hk.map(|h| h.fire_once).unwrap_or(true));
  // Set the verb first: the dropdown's own notify would otherwise re-apply the
  // default verb's operand visibility over the one just asked for.
  set_operands_shown(ctx, hotkeys::action_needs_value(action), hotkeys::action_needs_value2(action));
}

/// Rebuild the row list from the store.  Deferred one idle iteration, because
/// the caller is often a button handler on a row that is about to be destroyed.
///
/// `select` names the row to select once the new rows exist; it has to be a
/// parameter rather than something the caller does afterwards, because until the
/// deferred callback runs the list still holds the old rows.
fn rebuild(ctx: &Rc<Ctx>, select: Option<usize>) {
  let ctx = ctx.clone();
  gtk::glib::source::idle_add_local_once(move || {
    rebuild_now(&ctx);
    if let Some(i) = select
      && let Some(row) = ctx.list.row_at_index(i as i32)
    {
      ctx.list.select_row(Some(&row));
    }
    sync_toolbar(&ctx);
    (ctx.on_change)();
  });
}

fn rebuild_now(ctx: &Rc<Ctx>) {
  while let Some(child) = ctx.list.first_child() {
    ctx.list.remove(&child);
  }
  let list = ctx.store.read().clone();
  if list.is_empty() {
    let empty = gtk::Label::new(Some(&Strings::SetHkNoHotkeys.get()));
    empty.set_xalign(0.0);
    empty.set_margin_top(6);
    empty.set_margin_bottom(6);
    empty.set_margin_start(8);
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&empty));
    row.set_activatable(false);
    ctx.list.append(&row);
    return;
  }
  for hk in &list {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, ctx.ipad);
    row.set_margin_top(4);
    row.set_margin_bottom(4);
    row.set_margin_start(8);
    row.set_margin_end(8);

    let combo = gtk::Label::new(Some(&hk.combo));
    combo.set_xalign(0.0);
    combo.set_width_chars(18);
    combo.add_css_class("monospace");
    // A disabled hotkey is kept, just not live — dim it rather than hide it.
    if !hk.active {
      combo.add_css_class("dim-label");
    }
    row.append(&combo);

    let act = gtk::Label::new(Some(&hotkeys::action_label(&hk.action)));
    act.set_xalign(0.0);
    act.set_width_chars(26);
    row.append(&act);

    if hotkeys::action_needs_value(&hk.action) {
      let text = if hk.value.is_empty() { "—".to_string() } else { hk.value.clone() };
      let v = gtk::Label::new(Some(&text));
      v.set_xalign(0.0);
      v.set_width_chars(8);
      v.add_css_class("monospace");
      row.append(&v);
      // "Between" is the only verb with a second bound, so it is the only one
      // that shows a second column.
      if hotkeys::action_needs_value2(&hk.action) {
        let text2 = if hk.value2.is_empty() { "—".to_string() } else { hk.value2.clone() };
        let v2 = gtk::Label::new(Some(&text2));
        v2.set_xalign(0.0);
        v2.set_width_chars(8);
        v2.add_css_class("monospace");
        row.append(&v2);
      }
    }

    let desc = gtk::Label::new(Some(&hk.description));
    desc.set_xalign(0.0);
    desc.set_hexpand(true);
    desc.set_ellipsize(gtk::pango::EllipsizeMode::End);
    row.append(&desc);

    // A hotkey that fires on every repeat is worth saying out loud: the list
    // row is where the user looks to see what a hotkey does.
    if !hk.fire_once {
      let mark = gtk::Label::new(Some(&Strings::SetHkMarkRepeat.get()));
      mark.set_xalign(0.0);
      mark.add_css_class("dim-label");
      row.append(&mark);
    }

    let lb_row = gtk::ListBoxRow::new();
    lb_row.set_child(Some(&row));
    // Selectable: Edit and Remove act on the selected row, so a row the user
    // cannot select would make both buttons permanently dead.
    lb_row.set_activatable(true);
    lb_row.set_selectable(true);
    ctx.list.append(&lb_row);
  }
}

/// Edit and Remove need a real row selected; Add never does.
fn sync_toolbar(ctx: &Rc<Ctx>) {
  let has = selected_index(ctx).is_some();
  ctx.edit_btn.set_sensitive(has);
  ctx.del_btn.set_sensitive(has);
}

/// The editor window for one entry's hotkeys.
///
/// Held rather than created on demand at each click so that two clicks cannot
/// leave two editors open over the same entry.  Closing one drops the handle, so
/// the next click builds a fresh editor from the store -- a stale editor showing
/// a stale list is worse than losing a selection.
#[derive(Clone)]
pub(crate) struct HotkeysWindow {
  win: Rc<RefCell<Option<gtk::ApplicationWindow>>>,
}

impl HotkeysWindow {
  pub(crate) fn new() -> Self {
    Self { win: Rc::new(RefCell::new(None)) }
  }

  /// Open the editor, or raise it if it is already open.
  ///
  /// Transient for the entry dialog and modal, the same shape as the Settings
  /// window.  The entry dialog reads the store when it is accepted, so the
  /// editor's edits count whether it was closed or left open.
  pub(crate) fn open(
    &self,
    parent: &gtk::ApplicationWindow,
    store: Arc<RwLock<Vec<black_box::EntryHotkey>>>,
    on_change: impl Fn() + 'static,
  ) {
    if let Some(w) = self.win.borrow().as_ref() {
      w.present();
      return;
    }

    let win = gtk::ApplicationWindow::builder()
      .transient_for(parent)
      .modal(true)
      .resizable(false)
      .title(&Strings::SetHkLblHotkeys.get())
      // Tall enough for the list and the six-row form without the list
      // scrolling when there are only one or two rows.
      .default_width(460)
      .default_height(560)
      .build();
    let header = crate::ui::gtk::widgets::app_header();
    win.set_titlebar(Some(&header));

    let content = hotkeys_section(&win, store, on_change);
    win.set_child(Some(&content));
    *self.win.borrow_mut() = Some(win.clone());

    let handle = self.win.clone();
    win.connect_close_request(move |_| {
      // Let the window go, and forget it, so the next open builds a fresh one.
      *handle.borrow_mut() = None;
      gtk::glib::Propagation::Proceed
    });

    win.present();
  }
}
