use crate::ui::gtk::script::engine::{setup_ce_tags, setup_bbs_tags, setup_lua_tags, setup_rhai_tags, update_tag_colors};
use crate::ui::gtk::script::find;
use crate::ui::gtk::strings::Strings;
use crate::AppState;
use crossbeam::channel::{Receiver, Sender, TryRecvError};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::ui::gtk::scroll::{SaveOutcome, SaveTarget, ScriptSave};

/// How this editor's Save button reaches the scroll list.
///
/// The editor holds the text; the list holds the entries. A route is the way
/// across, and it is optional because the list can be gone -- the debugger can
/// open this window with no scroll panel built, and a route to nowhere is not an
/// error, it is just no route. What must never happen is a Save button that
/// silently does nothing, so the button is connected either way and says which
/// of the two situations it is in.
#[derive(Clone)]
pub struct SaveRoute {
  /// Where the first save goes. The editor takes the id out of the list's
  /// answer and overwrites that entry from then on, so this only decides the
  /// first press.
  target: crate::ui::gtk::scroll::SaveTarget,
  tx: Sender<ScriptSave>,
  /// A second pair of eyes, for a caller that keeps its own copy of the text and
  /// has to know whether to bring it up to date. `None` for a caller with
  /// nothing to sync -- the debugger, which only opens the editor.
  watch: Option<Sender<SaveOutcome>>,
}

impl SaveRoute {
  /// The name and address a new entry is made with, and the name to offer when
  /// asking for one. Recovered from the target, and from the list itself when
  /// the target is an existing entry: that is what makes a save able to start
  /// over if the row it was aimed at is deleted while this window is open.
  fn fresh(&self) -> (String, Option<String>) {
    match &self.target {
      crate::ui::gtk::scroll::SaveTarget::NewEntry { name, address } => (name.clone(), address.clone()),
      crate::ui::gtk::scroll::SaveTarget::Entry(id) => crate::ui::gtk::scroll::entry_identity(*id),
      crate::ui::gtk::scroll::SaveTarget::TextOnly => (Strings::ScrSaveNameDefault.get(), None),
    }
  }

  /// True when this route never adds a row, so there is no name to ask for.
  fn is_text_only(&self) -> bool {
    self.target == crate::ui::gtk::scroll::SaveTarget::TextOnly
  }

  /// The entry this editor is already pointed at, when it was opened on one.
  ///
  /// This is the whole difference between "editing a listed script" and "writing
  /// a new one", and it is known before the first press of Save. An editor that
  /// only learned its row from a previous save would ask for a name the first
  /// time round -- asking for the name of a script that is already listed, and
  /// then creating a second row to put it in.
  fn existing(&self) -> Option<u64> {
    match &self.target {
      crate::ui::gtk::scroll::SaveTarget::Entry(id) => Some(*id),
      crate::ui::gtk::scroll::SaveTarget::NewEntry { .. } | crate::ui::gtk::scroll::SaveTarget::TextOnly => None,
    }
  }
}

/// Put one answer from the list into the output pane.
///
/// Installed per save and ends after one answer: a poll that outlived its save
/// would sit on the main loop for the rest of the session, waking up fifty times
/// a second to learn nothing.
///
/// `created` is where a new entry's id is kept. That id is the only thing that
/// distinguishes a first save from a later one, and it is the list's to give --
/// the editor cannot know an id that will not be reused without asking the thing
/// that hands out ids.
fn await_save_outcome(done_rx: Rc<Receiver<SaveOutcome>>, out: gtk::TextBuffer, created: Rc<Cell<u64>>, watch: Option<Sender<SaveOutcome>>) {
  gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
    match done_rx.try_recv() {
      Ok(outcome) => {
        match &outcome {
          SaveOutcome::Entry { id, name, .. } => {
            created.set(*id);
            out.set_text(&format!("{} \"{}\".", Strings::ScrMsgSavedAs.get(), name));
          },
          SaveOutcome::TextOnly { .. } => out.set_text(&Strings::ScrMsgSaved.get()),
          // The row this editor was saving into is gone. Forget the id, so the
          // next save asks for a new name and makes a new entry, rather than
          // reporting a success against a row that no longer exists.
          SaveOutcome::Gone => {
            created.set(0);
            out.set_text(&Strings::ScrMsgSaveGone.get());
          },
        }
        // Passed on to a caller that keeps its own copy of the text. Reported
        // after this window's own message, and a send that fails is not this
        // window's problem: that caller is gone, and nothing here depends on it.
        if let Some(w) = &watch {
          let _ = w.send(outcome);
        }
        gtk::glib::ControlFlow::Break
      }
      Err(TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
      // The window is going away, and it is the only thing that would have
      // received an answer. There is nobody left to tell.
      Err(TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
    }
  });
}

/// Hand one script to the list, and report what came back.
///
/// A send that fails means the list is no longer listening -- a panel torn down
/// while this window was open -- which is reported rather than swallowed: the
/// text is still in the buffer, and the user needs to know it was not stored.
fn send_script(route: &SaveRoute, done_tx: &Sender<SaveOutcome>, done_rx: Rc<Receiver<SaveOutcome>>, target: SaveTarget, script: String, lang: u32, out: gtk::TextBuffer, created: Rc<Cell<u64>>) {
  match route.tx.send(ScriptSave { target, script, lang, done: done_tx.clone() }) {
    Ok(()) => await_save_outcome(done_rx, out, created, route.watch.clone()),
    Err(_) => out.set_text(&Strings::ScrMsgSaveNoList.get()),
  }
}

/// A route from this editor to the scroll list, if the list is there.
///
/// The one caller that has no entry to save into -- the debugger's disassembly
/// view -- asks for this rather than opening the list's entry dialog first: a
/// disassembly address is a place, not a row, and the script written about it
/// may well be several.
pub fn save_route(target: SaveTarget) -> Option<SaveRoute> {
  let tx = crate::ui::gtk::scroll::SCRIPT_SAVE_CHANNEL.lock().ok()?.clone()?;
  Some(SaveRoute { target, tx, watch: None })
}

/// As [`save_route`], and every save is reported to `watch` as well.
///
/// For the entry dialog, which opens the editor with a copy of the script in
/// its own buffer: without the answer it would go on holding a version that is
/// one edit behind the row, and would write that version back the next time
/// anyone pressed its own Save.
pub fn save_route_watched(target: SaveTarget, watch: Sender<SaveOutcome>) -> Option<SaveRoute> {
  let mut route = save_route(target)?;
  route.watch = Some(watch);
  Some(route)
}

/// The window actions the hamburger's menu names.
///
/// Namespaced under `editor.` because these are added to *this window* and not to
/// the application. Two editors can be open at once, and an action id that both
/// owned would leave the second window's menu driving the first one's buffer.
const ACTION_FIND: &str = "find";
const ACTION_REPLACE: &str = "replace";
const ACTION_CHECK: &str = "check";
const ACTION_EXECUTE: &str = "execute";

pub fn long_script_editor(aps: Arc<RwLock<AppState>>, mwin: &gtk::ApplicationWindow, initial_script: Option<String>, target_address: Option<u64>, initial_lang: u32, save: Option<SaveRoute>) -> gtk::ApplicationWindow {
  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(false).resizable(true).title(&Strings::ScrEditorTitle.get()).default_width(900).default_height(800).build();

  let header = crate::ui::gtk::widgets::app_header();

  // The hamburger goes on first, and that is a claim about layout rather than
  // about taste: `HeaderBar.pack_start` appends to the start box, so the first
  // child packed is the leftmost one. A hamburger belongs in the top left hand
  // corner, so it is packed before anything that might want that space. Its menu
  // is attached at the end of this function, once every action it names exists.
  let menu_btn = gtk::MenuButton::builder().icon_name("open-menu-symbolic").build();
  menu_btn.set_tooltip_text(Some(&Strings::ScrMenuHelp.get()));
  header.pack_start(&menu_btn);

  let lang_model = gtk::StringList::new(&["BBS", "CE", "Rhai", "Lua"]);
  let lang_sel = gtk::DropDown::new(Some(lang_model.clone()), None::<&gtk::Expression>);
  lang_sel.set_selected(initial_lang.min(3));
  header.pack_start(&lang_sel);

  let mock_switch = gtk::Switch::new();
  mock_switch.set_valign(gtk::Align::Center);
  mock_switch.set_margin_start(consts.ipad);
  let mock_lbl = gtk::Label::new(Some("Mock"));
  mock_lbl.set_margin_start(consts.ipad);
  header.pack_start(&mock_lbl);
  header.pack_start(&mock_switch);
  win.set_titlebar(Some(&header));

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  // ── Editor pane ──
  //
  // No "Target Address" header line.  It used to be spliced in here as a
  // comment, and it was decoration pretending to be source: nothing in the CE
  // parser read it, the entry stored the address in its own field, and the
  // address a template actually uses reaches the plugin as `target-address`
  // through the machine snapshot rather than by re-reading this buffer.  So it
  // made the script look like it depended on a line the script did not depend
  // on -- and it moved every time the buffer was refilled, which is not a thing
  // the first line of someone's work should do.
  //
  // Undo has to be switched on before anything writes, and it was off: Ctrl+Z
  // did nothing at all in this editor, which made every edit made through a
  // button -- including the find bar's Replace All -- impossible to take back.
  let input_buffer = gtk::TextBuffer::builder().enable_undo(true).build();
  if let Some(ref s) = initial_script {
    // Opening a file is not an edit. Without this the script that was open when
    // the window closed would sit one Ctrl+Z away from being emptied.
    input_buffer.begin_irreversible_action();
    input_buffer.set_text(s);
    input_buffer.end_irreversible_action();
  }
  let table = input_buffer.tag_table();
  let es_colors = aps.read().set.editor_syntax_colors.clone();
  setup_bbs_tags(&table, &es_colors);
  setup_ce_tags(&table, &es_colors);
  setup_rhai_tags(&table, &es_colors);
  setup_lua_tags(&table, &es_colors);

  // Live-refresh editor syntax colours via 1-second poll
  {
    let aps_c = aps.clone();
    let table_c = table.clone();
    // HACK: store the serialized colours so we can cheaply detect changes.
    let last = std::cell::RefCell::new(ron::to_string(&es_colors).unwrap_or_default());
    gtk::glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
      let cur = ron::to_string(&aps_c.read().set.editor_syntax_colors).unwrap_or_default();
      if cur != *last.borrow() {
        last.replace(cur);
        update_tag_colors(&table_c, &aps_c.read().set.editor_syntax_colors);
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  // Shared with the find bar. Every highlighter starts by calling
  // `remove_all_tags`, so the find highlights are stripped out on each keystroke
  // and have to be laid back on afterwards or they blink as the user types.
  let find_state = Rc::new(std::cell::RefCell::new(find::FindState::new(&input_buffer.tag_table())));
  let guard = Rc::new(Cell::new(false));
  {
    let lang = lang_sel.clone();
    let guard = guard.clone();
    let find_state = find_state.clone();
    input_buffer.connect_changed(move |buf| {
      find::resync(buf, lang.selected(), &find_state, &guard);
    });
  }

  let input_view = gtk::TextView::with_buffer(&input_buffer);
  input_view.set_wrap_mode(gtk::WrapMode::Word);
  input_view.set_monospace(true);
  input_view.add_css_class("ed-mono");
  let editor_sw = gtk::ScrolledWindow::new();
  editor_sw.set_vexpand(true);
  editor_sw.set_hexpand(true);
  editor_sw.set_child(Some(&input_view));
  vbox.append(&editor_sw);

  // ── Auto-complete: Ctrl+Space ──
  {
    let buf = input_buffer.clone();
    let lang_c = lang_sel.clone();

    let completion_lb = gtk::ListBox::new();
    completion_lb.set_selection_mode(gtk::SelectionMode::Single);
    let completion_sw = gtk::ScrolledWindow::new();
    completion_sw.set_min_content_width(200);
    completion_sw.set_max_content_height(200);
    completion_sw.set_child(Some(&completion_lb));
    let completion_popover = gtk::Popover::new();
    completion_popover.set_child(Some(&completion_sw));
    completion_popover.set_parent(&input_view);

    // Insert selected completion
    {
      let buf = buf.clone();
      let pop = completion_popover.clone();
      completion_lb.connect_row_activated(move |_lb, row| {
        if let Some(child) = row.child() {
          if let Some(label) = child.downcast_ref::<gtk::Label>() {
            let completion = label.text().to_string();
            let mark = buf.mark("insert").expect("insert mark exists");
            let mut iter = buf.iter_at_mark(&mark);
            let mut start = {
              let mut s = iter.clone();
              while s.backward_char() {
                let ch = s.char();
                if !ch.is_alphanumeric() && ch != '_' {
                  s.forward_char();
                  break;
                }
              }
              s
            };
            // One undo step: accepting a completion should be a single thing to
            // take back, not a deletion and an insertion to undo separately.
            buf.begin_user_action();
            buf.delete(&mut start, &mut iter);
            buf.insert(&mut start, &completion);
            buf.end_user_action();
            pop.popdown();
          }
        }
      });
    }

    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.connect_key_pressed({
      let buf = buf.clone();
      let lang_c = lang_c.clone();
      let completion_lb = completion_lb.clone();
      let completion_popover = completion_popover.clone();
      move |_, keyval, _code, state| {
        if keyval == gtk::gdk::Key::space && state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
          let mark = buf.mark("insert").expect("insert mark exists");
          let iter = buf.iter_at_mark(&mark);
          let start = {
            let mut s = iter.clone();
            while s.backward_char() {
              let ch = s.char();
              if !ch.is_alphanumeric() && ch != '_' {
                s.forward_char();
                break;
              }
            }
            s
          };
          let prefix = buf.text(&start, &iter, false).to_string();
          if prefix.is_empty() {
            return gtk::glib::Propagation::Stop;
          }
          let completions: Vec<String> = match lang_c.selected() {
            0 => black_box::bbs_completions(&prefix),
            1 => black_box::ce_completions(&prefix),
            2 => crate::ui::gtk::script::engine::rhai_completions(&prefix),
            _ => crate::ui::gtk::script::engine::lua_completions(&prefix),
          };
          if completions.is_empty() {
            return gtk::glib::Propagation::Stop;
          }
          while let Some(child) = completion_lb.first_child() {
            completion_lb.remove(&child);
          }
          for comp in completions {
            let label = gtk::Label::new(Some(&comp));
            label.set_xalign(0.0);
            label.set_margin_start(4);
            label.set_margin_end(4);
            completion_lb.append(&label);
          }
          completion_popover.popup();
          return gtk::glib::Propagation::Stop;
        }
        if keyval == gtk::gdk::Key::Escape && completion_popover.is_visible() {
          completion_popover.popdown();
          return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
      }
    });
    input_view.add_controller(key_ctrl);
  }

  // ── Output area ──
  let output_buffer = gtk::TextBuffer::new(None);
  let output_view = gtk::TextView::with_buffer(&output_buffer);
  output_view.set_editable(false);
  output_view.set_wrap_mode(gtk::WrapMode::Word);
  output_view.set_monospace(true);
  output_view.add_css_class("ed-mono");
  let output_sw = gtk::ScrolledWindow::new();
  output_sw.set_vexpand(false);
  output_sw.set_hexpand(true);
  output_sw.set_min_content_height(120);
  output_sw.set_child(Some(&output_view));
  vbox.append(&output_sw);

  // ── Mock: add mock_switch to Execute closure captures ──
  let mock_sw = mock_switch.clone();

  // ── Re-highlight on language change ──
  // Both of these used to end in `_ => highlight_rhai`, so Lua was highlighted
  // as Rhai -- from the dropdown and on the initial buffer alike. Picking Lua
  // gave you Rhai's colours, which is the kind of bug nobody reports because the
  // text still looks coloured.
  {
    let buf = input_buffer.clone();
    let guard = guard.clone();
    let find_state = find_state.clone();
    lang_sel.connect_notify_local(Some("selected-item"), move |dd, _| {
      find::resync(&buf, dd.selected(), &find_state, &guard);
    });
  }

  // Initial highlight (connect_changed was connected after set_text, so the
  // initial content was never highlighted).
  find::resync(&input_buffer, lang_sel.selected(), &find_state, &guard);

  // Find and replace: Ctrl+F, Ctrl+H. Inserted at the top of the box rather than
  // appended, because the bar belongs against the editor it searches and not
  // underneath the output pane.
  //
  // GTK's own SearchBar is not used: `gtk_window_set_search_bar`, the call that
  // installs its Ctrl+F and Escape accelerators, is not exposed by gtk4-rs 0.11,
  // so it would be a widget with none of the behaviour that makes it worth using.
  // A Revealer and a key handler do the same job in full.
  let find_bar = find::attach(&input_buffer, &input_view, &lang_sel, &output_buffer, &find_state, &guard, consts.ipad);
  vbox.insert_child_after(&find_bar.revealer, None::<&gtk::Widget>);

  // Its own key controller rather than one more arm in the completion handler
  // above, because the bar cannot be built until the output buffer exists and
  // that is further down this function.
  {
    let find_ctrl = gtk::EventControllerKey::new();
    let bar = find_bar.clone();
    find_ctrl.connect_key_pressed(move |_, keyval, _code, modifiers| {
      if !modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        return gtk::glib::Propagation::Proceed;
      }
      match keyval {
        gtk::gdk::Key::f => bar.open_find(),
        gtk::gdk::Key::h => bar.open_replace(),
        _ => return gtk::glib::Propagation::Proceed,
      }
      gtk::glib::Propagation::Stop
    });
    input_view.add_controller(find_ctrl);
  }

  // There is no button bar. What used to be one is now the header's end (Save,
  // Close) and the hamburger's menu (everything else), and the window is two
  // panes of text with nothing under them.

  // The bridge a plugin's question travels over: the render happens on a worker
  // thread (the template is allowed to *block* while it asks), the question goes
  // across this channel, and this thread -- the one that is allowed to draw
  // windows -- answers it. The far half is `crate::ui::gtk::script::ask`.
  let (ask_tx, ask_rx) = crossbeam::channel::unbounded::<crate::ui::gtk::script::ask::AskRequest>();
  {
    let parent = win.clone();
    kutility::gtk::bridge_channel(ask_rx, std::time::Duration::from_millis(20), move |chmsg| {
      if let kutility::gtk::ChMsg::Data(req) = chmsg {
        match req.dialog {
          black_box::plugin::Dialog::InputQuery { title, prompt, default } => {
            crate::ui::gtk::script::ask::show_input_query(&parent, &title, &prompt, &default, req.reply)
          }
          black_box::plugin::Dialog::MsgBox { title, message, offer_cancel } => {
            crate::ui::gtk::script::ask::show_msg_box(&parent, &title, &message, offer_cancel, req.reply)
          }
        }
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  // ── Templates, as a submenu ──
  //
  // The templates are offered as menu items rather than as a dropdown, and the
  // change is not only cosmetic.
  //
  // A dropdown has to carry a placeholder row, because `DropDown` fires
  // `notify::selected` for its own initial state and so opening the editor
  // counts as picking a row -- without a row that stands for nothing, opening
  // the editor splices a template into the script being written. It then has to
  // be reset to that placeholder after every insert, so that picking the same
  // template twice inserts twice rather than changing nothing about the
  // selection and emitting no signal at all. Both of those are workarounds for a
  // widget whose state can be read by accident. A menu item is an action: there
  // is no selection to misread and nothing to reset.
  //
  // The one thing the dropdown gave us was a latch. Greying the picker out while
  // a render was in flight stopped a second pick from stacking a second modal on
  // top of the first, and a menu cannot be greyed out while it is open -- so the
  // latch is a flag, and a pick arriving during a render is dropped.
  let tpl_busy = Rc::new(Cell::new(false));

  // Render one template and put the result in the buffer. Every template's menu
  // item calls this with its own `(plugin, name)`, so the item decides *what*
  // is inserted and this decides *how*.
  let insert_template: Rc<dyn Fn(String, String)> = {
    let buf = input_buffer.clone();
    // A handle on the session for the render worker below. Cloned here, before
    // the closure takes `aps` itself, so the rest of this function still has it.
    let aps_c = aps.clone();
    let ask_tx = ask_tx.clone();
    let busy = tpl_busy.clone();
    Rc::new(move |plugin_stem: String, name: String| {
      // `replace` hands back what was there, so a pick arriving during a render
      // finds `true` -- and leaves the flag set, because the render already in
      // flight is the one that owns it.
      if busy.replace(true) {
        return;
      }

      // Rendering can stop and ask the user a question (a script template
      // wants to know what the script is called), and that call blocks -- so it
      // happens on a worker, and the question comes back here through the ask
      // bridge above. Everything a GTK object is involved in stays on this
      // thread: the worker gets only the template's names and the channel, and
      // its answer arrives back through a second channel that this handler
      // owns. (The worker does not capture a GTK object because GTK objects are
      // not `Send`, and the compiler says so if you try.)
      let (done_tx, done_rx) = crossbeam::channel::bounded(1);
      let ask_tx = ask_tx.clone();
      let name_for_log = name.clone();
      // The render's placeholders are filled from the session, so the worker
      // needs a snapshot of it. Built here rather than inside the worker so the
      // state is read on this thread and the lock is released before the worker
      // starts, and so a worker that blocks on a dialog is never holding it.
      // `AppState` is behind `Arc<RwLock<..>>`, which is `Send`, so this is not
      // a GTK object crossing a thread boundary.
      //
      // `try_read`, for the reason the disasm loader uses it: a writer queued on
      // this lock (the worker's Attach/Detach) must not be able to hold up this
      // thread while it waits on anything the UI owns. Failing to read is not a
      // reason to skip the template, so it renders against the empty machine
      // instead -- the same blanks a session with nothing attached produces.
      let machine = match aps_c.try_read() {
        Some(guard) => crate::ui::gtk::dbg::machine_from(&guard, target_address),
        None => black_box::Machine::default(),
      };
      std::thread::spawn(move || {
        let prompter = std::sync::Arc::new(crate::ui::gtk::script::ask::GtkPrompter { tx: ask_tx });
        let out = crate::plugins::render(&plugin_stem, &name, prompter, machine);
        let _ = done_tx.send(out);
      });

      // A fresh bridge per pick, so the latch rides along with this one
      // rather than being moved out of a closure that has to stay callable.
      let busy_c = busy.clone();
      let buf = buf.clone();
      let name = name_for_log;
      kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(20), move |chmsg| {
        match chmsg {
          kutility::gtk::ChMsg::Data(out) => {
            match out {
              // A template is a whole script, so adding a second one to a
              // buffer that already has one is a merge, not a splice. Appending
              // would leave two [Enable] heads, and the first of them ends
              // where the second begins -- which makes the script run the second
              // template's enable code in place of the first template's disable
              // section. Folding instead gives one header, one [Enable], one
              // [Disable], and every ORIGINAL CODE snapshot at the end.
              //
              // A buffer with no sections in it is not a script being built yet,
              // and there is nothing to fold into, so that one still splices at
              // the cursor: appending to the end of a buffer the author is part
              // way through writing puts the template after the statement they
              // were on, which is almost never where it belongs.
              Ok(text) if !text.is_empty() => {
                let current = buf.text(&buf.start_iter(), &buf.end_iter(), false).to_string();
                if crate::ui::gtk::script::merge::has_sections(&current) {
                  let folded = crate::ui::gtk::script::merge::merge(&current, &text);
                  // Applying a template rewrites the whole buffer, which is not
                  // a step anyone wants to take back one character at a time.
                  buf.begin_irreversible_action();
                  buf.set_text(&folded);
                  buf.end_irreversible_action();
                  let end = buf.end_iter();
                  buf.place_cursor(&end);
                } else {
                  buf.insert_at_cursor(&text);
                }
              },
              // A cancelled question is not an empty template. The plugin
              // chose to produce nothing, and inserting nothing is the honest
              // answer.
              Ok(_) => {}
              Err(e) => crate::log!("[script] template `{name}` failed to render: {e}"),
            }
            busy_c.set(false);
            gtk::glib::ControlFlow::Break
          }
          // The worker died without answering. That is not a template, and the
          // honest answer is to let the next pick try.
          kutility::gtk::ChMsg::Closed => {
            busy_c.set(false);
            gtk::glib::ControlFlow::Break
          }
          _ => gtk::glib::ControlFlow::Continue,
        }
      });
    })
  };

  // The menu, rebuilt whenever the language changes: which templates there are
  // is the plugin's claim about that language, and the rows are filtered against
  // the selector rather than guessed at here.
  //
  // One action per template, registered once and then kept. The menu is rebuilt
  // on every language change and the actions are not, because an action id has
  // to be unique on its window and re-adding one is not a thing to do on a
  // guess. The id carries the row index, so two plugins offering a template of
  // the same name cannot collide on one id.
  let tpl_registered: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
  let build_menu: Rc<dyn Fn(u32) -> gtk::gio::Menu> = {
    let win = win.clone();
    let insert = insert_template.clone();
    let registered = tpl_registered.clone();
    Rc::new(move |lang: u32| {
      let menu = gtk::gio::Menu::new();

      // Everything that changes the text.
      let edit = gtk::gio::Menu::new();
      edit.append(Some(&format!("{}  (Ctrl+F)", Strings::ScrMenuFind.get())), Some(&format!("win.{}", ACTION_FIND)));
      edit.append(Some(&format!("{}  (Ctrl+H)", Strings::ScrMenuReplace.get())), Some(&format!("win.{}", ACTION_REPLACE)));

      // Each row carries its label, its action id, and the template that action
      // inserts, from one walk of one list -- so the three cannot disagree, and
      // a language with no templates behind it gets no submenu at all rather
      // than a submenu whose every row goes nowhere.
      let rows = crate::plugins::template_rows(lang);
      if !rows.is_empty() {
        let tpl = gtk::gio::Menu::new();
        for row in &rows {
          if registered.borrow_mut().insert(row.action.clone()) {
            let act = gtk::gio::SimpleAction::new(&row.action, None);
            let (plugin_stem, name) = (row.plugin.clone(), row.name.clone());
            let insert = insert.clone();
            act.connect_activate(move |_, _| insert(plugin_stem.clone(), name.clone()));
            win.add_action(&act);
          }
          tpl.append(Some(&row.label), Some(&format!("win.{}", row.action)));
        }
        edit.append_submenu(Some(&Strings::ScrMenuInsertTpl.get()), &tpl);
      }
      menu.append_section(None, &edit);

      // Everything that reads or runs the text.
      let run = gtk::gio::Menu::new();
      run.append(Some(&Strings::ScrMenuCheckSyntax.get()), Some(&format!("win.{}", ACTION_CHECK)));
      run.append(Some(&Strings::ScrBtnExecute.get()), Some(&format!("win.{}", ACTION_EXECUTE)));
      menu.append_section(None, &run);

      menu
    })
  };

  // The find bar's two doors. The key controller on the editor is still the
  // faster way in and is left exactly as it was; these are the way in for
  // someone who does not know the shortcut exists.
  {
    let act = gtk::gio::SimpleAction::new(ACTION_FIND, None);
    let bar = find_bar.clone();
    act.connect_activate(move |_, _| bar.open_find());
    win.add_action(&act);
  }
  {
    let act = gtk::gio::SimpleAction::new(ACTION_REPLACE, None);
    let bar = find_bar.clone();
    act.connect_activate(move |_, _| bar.open_replace());
    win.add_action(&act);
  }

  // Check Syntax and Execute live in the menu and nowhere else. The header keeps
  // the one action worth a single click -- saving, which is the thing people do
  // most and lose work by not doing -- and the close, which is a window
  // operation wearing a button's clothes.
  let check_act = gtk::gio::SimpleAction::new(ACTION_CHECK, None);
  let exec_act = gtk::gio::SimpleAction::new(ACTION_EXECUTE, None);

  let save_btn = gtk::Button::with_label(&Strings::ScrBtnSave.get());
  save_btn.set_valign(gtk::Align::Center);
  header.pack_end(&save_btn);

  // ── Check Syntax ──
  {
    let input_buf = input_buffer.clone();
    let output_buf = output_buffer.clone();
    let lang_c = lang_sel.clone();
    check_act.connect_activate(move |_, _| {
      let script = input_buf.text(&input_buf.start_iter(), &input_buf.end_iter(), false).to_string();
      if script.trim().is_empty() {
        output_buf.set_text("No script to check.");
        return;
      }
      match lang_c.selected() {
        0 => match black_box::parse_bbs_script(&script) {
          Ok(_) => output_buf.set_text("Syntax OK."),
          Err(e) => output_buf.set_text(&format!("Syntax error:\n{}", e)),
        },
        1 => match black_box::parse_ce_script(&script) {
          Ok(_) => output_buf.set_text("Syntax OK."),
          Err(e) => output_buf.set_text(&format!("Syntax error:\n{}", e)),
        },
        2 => match black_box::ScriptContext::new(0).engine.compile(&script) {
          Ok(_) => output_buf.set_text("Syntax OK."),
          Err(e) => output_buf.set_text(&format!("Syntax error:\n{}", e)),
        },
        _ => output_buf.set_text("Lua: syntax is checked when the script executes."),
      }
    });
    win.add_action(&check_act);
  }

  // ── Execute ──
  {
    let aps_c = aps.clone();
    let input_buf = input_buffer.clone();
    let output_buf = output_buffer.clone();
    let lang_c = lang_sel.clone();
    let mock_c = mock_sw.clone();
    // Owned, and taken before the handler: the handler is a 'static closure, so it
    // cannot hold a borrow of the 'mwin' parameter.
    let mwin_c = (*mwin).clone();
    exec_act.connect_activate(move |_, _| {
      let script = input_buf.text(&input_buf.start_iter(), &input_buf.end_iter(), false).to_string();
      if script.trim().is_empty() {
        return;
      }

      if mock_c.is_active() {
        let out = match lang_c.selected() {
          0 => match black_box::parse_bbs_script(&script) {
            Ok(s) => black_box::describe_bbs_script(&s),
            Err(e) => format!("Parse error:\n{}", e),
          },
          1 => match black_box::parse_ce_script(&script) {
            Ok(s) => black_box::describe_ce_script(&s),
            Err(e) => format!("Parse error:\n{}", e),
          },
          2 => format!("[Mock] Rhai script ({} chars):\n\n{}", script.len(), script),
          _ => format!("[Mock] Lua script ({} chars):\n\n{}", script.len(), script),
        };
        output_buf.set_text(&out);
        return;
      }

      let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
      if pid <= 0 {
        output_buf.set_text(&Strings::ScrMsgNoProc.get());
        return;
      }

      // Runs on the same dispatcher as the scroll rows, so it takes the same
      // in-flight latch and its result comes back through the idle bridge.  The
      // `recv()` that used to sit here blocked the GTK thread for the whole
      // activation, which froze the editor -- and every other window -- until
      // the script finished.
      let out_buf = output_buf.clone();
      crate::ui::gtk::scroll::dispatch_activation(
        None,
        &aps_c,
        mwin_c.clone(),
        || {},
        "Script editor",
        script,
        lang_c.selected(),
        0,
        true,
        false,
        move |out| out_buf.set_text(&out),
      );
    });
  }

  // ── Save ──
  //
  // Connected whether or not there is anywhere to save to. A Save button that
  // does nothing when pressed is the worst kind of dead control: a missed click
  // and a missing feature look identical from the outside, so the two cases are
  // reported in the same place a success would have been.
  {
    let input_buf_s = input_buffer.clone();
    let lang_s = lang_sel.clone();
    let output_buf_s = output_buffer.clone();
    let win_s = win.clone();
    let route_s = save.clone();
    // The entry this window saves into, or zero for "none yet" -- the whole
    // difference between a save that has to ask what to call the row it is about
    // to make and one that already knows. Seeded from the route, because opening
    // an editor on an entry that exists is the other way of knowing: the row is
    // listed before the window is ever opened, and asking its name again would
    // be asking for something the person can see.
    let created = Rc::new(Cell::new(save.as_ref().and_then(|r| r.existing()).unwrap_or(0)));
    // One answer channel for the life of the window, polled per save. Unbounded
    // because nothing is polling between saves: a reply that arrives early is
    // held rather than dropped, so a second save cannot make the first one's
    // answer go missing.
    let (done_tx, done_rx) = crossbeam::channel::unbounded::<SaveOutcome>();
    let done_rx = Rc::new(done_rx);
    // What a new entry is called, and what it points at. Taken once, because the
    // route is fixed while the id is not: the name belongs to the *shape* of the
    // save, not to whichever row it lands in.
    let fresh = save.as_ref().map(|r| r.fresh());
    let text_only = save.as_ref().is_some_and(|r| r.is_text_only());

    save_btn.connect_clicked(move |_| {
      let script = input_buf_s.text(&input_buf_s.start_iter(), &input_buf_s.end_iter(), false).to_string();
      let lang = lang_s.selected() as u32;
      let Some(route) = route_s.clone() else {
        // No list. Said out loud rather than left as a button that does nothing.
        output_buf_s.set_text(&Strings::ScrMsgSaveNoList.get());
        return;
      };
      let id = created.get();
      // A row that already exists takes the text directly, with no question
      // asked -- and a caller that only wanted the text (the entry dialog, which
      // commits its own row) never gets asked anything either.
      if id != 0 || text_only {
        let target = if id != 0 { SaveTarget::Entry(id) } else { SaveTarget::TextOnly };
        send_script(&route, &done_tx, done_rx.clone(), target, script, lang, output_buf_s.clone(), created.clone());
        return;
      }
      // A first save with no row behind it. The name is a question with a window
      // in it, and the question is asked on this thread while the answer comes
      // back through a poll -- the same shape as every other question this
      // program asks, and for the same reason: a worker cannot draw.
      let (default_name, address) = fresh.clone().unwrap_or_else(|| (Strings::ScrSaveNameDefault.get(), None));
      let (reply, name_rx) = crossbeam::channel::bounded(1);
      crate::ui::gtk::script::ask::show_input_query(&win_s, &Strings::ScrSaveNameTitle.get(), &Strings::ScrSaveNamePrompt.get(), &default_name, reply);
      // The poll owns the text, not the click handler: this closure runs again
      // on every tick until the name window is answered, and a value moved out
      // of it on the first tick would be a compile error rather than a bug --
      // hence the `Option`, taken exactly once on the way out.
      let mut pending = Some(script);
      let out_p = output_buf_s.clone();
      let done_tx_p = done_tx.clone();
      let done_rx_p = done_rx.clone();
      let created_p = created.clone();
      gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
        match name_rx.try_recv() {
          Ok(black_box::plugin::Answer::Text(Some(typed))) => {
            let name = typed.trim().to_string();
            // A blank name is a row nobody can find again, so it is refused
            // rather than accepted: the text stays in the buffer and the next
            // press of Save asks again.
            let Some(script) = pending.take() else { return gtk::glib::ControlFlow::Break };
            if name.is_empty() {
              out_p.set_text(&Strings::ScrMsgSaveNoName.get());
              return gtk::glib::ControlFlow::Break;
            }
            let target = SaveTarget::NewEntry { name, address: address.clone() };
            send_script(&route, &done_tx_p, done_rx_p.clone(), target, script, lang, out_p.clone(), created_p.clone());
            gtk::glib::ControlFlow::Break
          }
          // Walking away from the name is an answer, not a failure: nothing was
          // created, and the script is still in this window either way.
          Ok(_) => {
            out_p.set_text(&Strings::ScrMsgSaveCancelled.get());
            gtk::glib::ControlFlow::Break
          }
          Err(TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
          // The name window is gone without answering, which is the same
          // walk-away the window's own close handler already reports.
          Err(TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
        }
      });
    });
    win.add_action(&exec_act);
  }

  // ── The hamburger's menu ──
  //
  // Attached last, because every action it names was added above. The button
  // itself was packed at the top of the header, before anything else, so that it
  // came out leftmost.
  menu_btn.set_menu_model(Some(&build_menu(lang_sel.selected())));
  // A button given a `menu_model` builds its popover halign FILL, which centres
  // a panel much wider than the button on it; with the button at the header's
  // start that leaves the panel's left edge well outside the window. Anchored
  // to the button's own leading edge instead, so the menu opens out of the
  // button rather than out of a point to its left.
  if let Some(pop) = menu_btn.popover() {
    pop.set_halign(gtk::Align::Start);
  }

  // The language decides which templates there are, so the submenu is rebuilt
  // when the selector moves. Registered after the build above rather than
  // instead of it: `DropDown` fires this for its own initial state too, so
  // relying on the signal alone would mean the menu existed only if GTK felt
  // like emitting it.
  {
    let btn = menu_btn.clone();
    let rebuild = build_menu.clone();
    lang_sel.connect_notify_local(Some("selected-item"), move |dd, _| {
      btn.set_menu_model(Some(&rebuild(dd.selected())));
    });
  }

  win
}

#[cfg(test)]
mod tests {
  use super::*;

  /// An editor opened on a listed script knows its row before anything is saved.
  ///
  /// This is what stops the first Save from asking for the name of a script that
  /// is already in the list -- and, with the name, from creating a second row to
  /// put it in. The window is opened on the row, so the row is the first thing it
  /// knows and not something it has to learn by saving.
  #[test]
  fn a_route_to_an_existing_entry_starts_out_knowing_its_row() {
    let (tx, _rx) = crossbeam::channel::unbounded();
    let route = SaveRoute { target: SaveTarget::Entry(7), tx, watch: None };
    assert_eq!(route.existing(), Some(7));
    assert!(!route.is_text_only(), "an existing entry still has a row to save into");
  }

  /// A route that is about to make a row has none to name yet, which is the only
  /// case where a name is a question worth asking.
  #[test]
  fn a_route_to_a_new_entry_has_no_row_yet() {
    let (tx, _rx) = crossbeam::channel::unbounded();
    let route = SaveRoute { target: SaveTarget::NewEntry { name: "script".into(), address: Some("0x1000".into()) }, tx, watch: None };
    assert_eq!(route.existing(), None);
    assert!(!route.is_text_only());
    assert_eq!(route.fresh(), ("script".to_string(), Some("0x1000".to_string())), "the new row's name and address come from the route");
  }

  /// The entry dialog's own row-less save asks for nothing.
  #[test]
  fn a_text_only_route_never_needs_a_name() {
    let (tx, _rx) = crossbeam::channel::unbounded();
    let route = SaveRoute { target: SaveTarget::TextOnly, tx, watch: None };
    assert_eq!(route.existing(), None);
    assert!(route.is_text_only());
  }
}
