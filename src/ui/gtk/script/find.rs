use kutility::MarginAll;
// The find bar: the half of find and replace that knows about widgets.
//
// Deciding *what* to look for and *what* to put in its place is
// `black_box::find`'s job, and that crate has never heard of a text buffer.
// What is left here is the part that has opinions -- which tags get painted,
// where the cursor goes, what the count says, and which button does what --
// and every one of those is a decision about how to *show* an answer, so none
// of it belongs next to the code that computes the answer.
//
// # Offsets
//
// `black_box::find` speaks bytes and GTK speaks characters, so every offset
// that crosses between them goes through `OffsetMap` rather than being cast.
// Script bodies are usually ASCII, where the two are the same number, which is
// exactly why a cast would go unnoticed.
//
// # The re-entrancy latch
//
// Tag changes reach the buffer's `changed` signal, and `changed` is what
// repaints the buffer, so a repaint has to be able to say "not in response to
// me". That is what `guard` is. Holding it across a bulk edit as well is what
// stops a replace-all from repainting the buffer once per match.

use black_box::find::{MatchSet, OffsetMap, Options, Query, QueryError, Repl};
use gtk4::{self as gtk, prelude::*};
use gtk4::pango;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::engine::{highlight_ce, highlight_bbs, highlight_lua, highlight_rhai};
use crate::ui::gtk::strings::Strings;

/// Every hit the bar has found.
///
/// Yellow and mostly transparent, so the syntax colours underneath still read:
/// the user is looking for a word in a script, not looking at a highlight.
const HIT_CSS: &str = "rgba(255, 213, 79, 0.40)";

/// The one hit the cursor is on, painted over the top.
///
/// Near-opaque, because this one is the answer to the question the user is
/// currently asking and it has to be findable at a glance in a screenful of
/// the other colour.
const CURRENT_CSS: &str = "rgba(255, 152, 0, 0.90)";

// ── State ───────────────────────────────────────────────────────────────────

/// What the bar remembers between keystrokes.
///
/// Shared with the editor's `changed` handler, which is what makes the bar's
/// highlights survive: every highlighter starts by calling `remove_all_tags`, so
/// without this being repainted afterwards they would blink out on every
/// keystroke.
pub(crate) struct FindState {
  /// The compiled search. `None` when the last pattern did not compile, in
  /// which case `error` says why.
  query: Option<Query>,
  /// The replacement template, kept so a search can fill in what should replace
  /// each hit as it goes, rather than the buttons re-deriving it later.
  template: String,
  /// Every hit in the buffer, each carrying the text that replaces it.
  hits: MatchSet,
  /// The buffer text those hits are offsets into.
  map: OffsetMap,
  /// Which hit the cursor is on, if the user has moved to one.
  current: Option<usize>,
  /// Every hit.
  tag: gtk::TextTag,
  /// The hit under the cursor, over the top of `tag`.
  current_tag: gtk::TextTag,
  /// Whether the bar is open, and so whether hits are worth keeping.
  open: bool,
  /// Why the last pattern would not compile.
  error: Option<String>,
}

impl FindState {
  /// Register the two highlight tags with a buffer's tag table.
  pub(crate) fn new(table: &gtk::TextTagTable) -> Self {
    let tag = gtk::TextTag::new(Some("find-hit"));
    tag.set_background(Some(HIT_CSS));
    table.add(&tag);
    let current_tag = gtk::TextTag::new(Some("find-current"));
    current_tag.set_background(Some(CURRENT_CSS));
    table.add(&current_tag);
    Self {
      query: None,
      template: String::new(),
      hits: MatchSet::default(),
      map: OffsetMap::default(),
      current: None,
      tag,
      current_tag,
      open: false,
      error: None,
    }
  }

  /// Run the search again over the buffer and forget which hit was current.
  ///
  /// Every offset in `hits` is a byte range into the text as it is *now*, so a
  /// rescan is what makes the old ones safe to use. That is why it is also where
  /// the replacement for each hit is worked out: it falls out of the same pass.
  fn rescan(&mut self, buffer: &gtk::TextBuffer) {
    let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
    self.map = OffsetMap::new(&text);
    self.hits = match &self.query {
      Some(q) => MatchSet::find_with(q, &text, &Repl::new(&self.template)),
      None => MatchSet::default(),
    };
    self.current = None;
  }

  /// Paint the hits.
  ///
  /// Separate from rescan because this has to run on every keystroke in the
  /// buffer -- the highlighter strips every tag in there each time -- and
  /// re-searching on every keystroke in the buffer would be work nobody asked
  /// for.
  fn paint(&self, buffer: &gtk::TextBuffer) {
    if !self.open {
      return;
    }
    for m in self.hits.iter() {
      let a = buffer.iter_at_offset(self.map.char_offset(m.start) as i32);
      let b = buffer.iter_at_offset(self.map.char_offset(m.end) as i32);
      buffer.apply_tag(&self.tag, &a, &b);
    }
    if let Some(i) = self.current {
      if let Some(m) = self.hits.get(i) {
        let a = buffer.iter_at_offset(self.map.char_offset(m.start) as i32);
        let b = buffer.iter_at_offset(self.map.char_offset(m.end) as i32);
        buffer.apply_tag(&self.current_tag, &a, &b);
      }
    }
  }

  /// Move the "the cursor is on this one" highlight from one hit to another.
  ///
  /// Painting only the two ranges rather than repainting the buffer is what
  /// makes Next and Previous cost the same on a five line script and on a five
  /// thousand line one.
  fn move_marker(&mut self, buffer: &gtk::TextBuffer, from: Option<usize>, to: Option<usize>) {
    for (which, on) in [(from, false), (to, true)] {
      let Some(i) = which else { continue };
      let Some(m) = self.hits.get(i) else { continue };
      let a = buffer.iter_at_offset(self.map.char_offset(m.start) as i32);
      let b = buffer.iter_at_offset(self.map.char_offset(m.end) as i32);
      if on {
        buffer.apply_tag(&self.current_tag, &a, &b);
      } else {
        buffer.remove_tag(&self.current_tag, &a, &b);
      }
    }
    self.current = to;
  }
}

// ── Repainting ──────────────────────────────────────────────────────────────

/// Strip every tag and lay the syntax colours back down.
///
/// The guard is assumed to be held; every caller goes through [`resync`] or
/// holds it itself.
fn repaint(buffer: &gtk::TextBuffer, lang: u32) {
  let start = buffer.start_iter();
  let end = buffer.end_iter();
  buffer.remove_all_tags(&start, &end);
  match lang {
    0 => highlight_bbs(buffer),
    1 => highlight_ce(buffer),
    2 => highlight_rhai(buffer),
    _ => highlight_lua(buffer),
  }
}

/// Repaint the buffer and put the find highlights back on it.
///
/// The one place that searches, because it is the one thing called when either
/// the text or the pattern may have moved: the buffer's `changed` handler, and
/// every control in the bar.
///
/// `lang` is the selected language index rather than the widget, so that this
/// does not have to know what a language selector is.
pub(crate) fn resync(buffer: &gtk::TextBuffer, lang: u32, state: &Rc<RefCell<FindState>>, guard: &Rc<Cell<bool>>) {
  if guard.replace(true) {
    return;
  }
  repaint(buffer, lang);
  {
    let mut s = state.borrow_mut();
    if s.open {
      s.rescan(buffer);
    }
    s.paint(buffer);
  }
  guard.set(false);
}

// ── The widgets the controls talk to ────────────────────────────────────────

/// The bar's widgets and the state they share.
///
/// Grouped so that every control's handler is a one-liner, and so that there is
/// one place that decides what the bar is currently saying.
#[derive(Clone)]
struct W {
  buffer: gtk::TextBuffer,
  view: gtk::TextView,
  lang: gtk::DropDown,
  output: gtk::TextBuffer,
  find_entry: gtk::SearchEntry,
  replace_entry: gtk::Entry,
  regex: gtk::CheckButton,
  case: gtk::CheckButton,
  word: gtk::CheckButton,
  count: gtk::Label,
  state: Rc<RefCell<FindState>>,
  guard: Rc<Cell<bool>>,
}

impl W {
  /// What the three switches currently say.
  ///
  /// Read off the buttons rather than passed in, so that a handler cannot
  /// disagree with what the user can see.
  fn options(&self) -> Options {
    let mut o = Options::none();
    o.regex = self.regex.is_active();
    o.ignore_case = self.case.is_active();
    o.whole_word = self.word.is_active();
    o
  }

  /// Recompile the pattern, search again, repaint, and say how many there are.
  ///
  /// Every control ends up here, so there is one answer to "what is the bar
  /// saying" rather than one per control.
  fn refresh(&self) {
    let pattern = self.find_entry.text().to_string();
    let template = self.replace_entry.text().to_string();
    {
      let mut s = self.state.borrow_mut();
      match Query::new(&pattern, self.options()) {
        Ok(q) => {
          s.query = Some(q);
          s.template = template;
          s.error = None;
        }
        Err(e) => {
          s.query = None;
          s.error = Some(reason_of(&e));
        }
      }
    }
    resync(&self.buffer, self.lang.selected(), &self.state, &self.guard);
    self.update_count();
  }

  /// Say how many hits there are -- or why there are none.
  ///
  /// A pattern that will not compile is reported as itself rather than as zero
  /// hits, because "No matches" is a statement about the script and the script
  /// can plainly be seen to contain the text that was searched for.
  fn update_count(&self) {
    let s = self.state.borrow();
    if let Some(reason) = &s.error {
      self.count.set_text(&Strings::ScrFindBad.get());
      self.count.add_css_class("find-error");
      // The regex crate's message runs to several lines with a caret pointing
      // into the offending pattern, which is worth showing in full. A tooltip is
      // the somewhere; a one-line label is not.
      self.find_entry.set_tooltip_text(Some(reason));
      return;
    }
    self.count.remove_css_class("find-error");
    self.find_entry.set_tooltip_text(None);
    if s.hits.is_empty() {
      self.count.set_text(&Strings::ScrFindNone.get());
      return;
    }
    // Before the user has moved to a match there is no match number to report,
    // so this says which one Next will land on rather than pretending one is
    // already selected.
    let here = s.current.unwrap_or(0) + 1;
    self.count.set_text(&Strings::ScrFindCount.get().replacen("{}", &here.to_string(), 1).replacen("{}", &s.hits.len().to_string(), 1));
  }

  /// The hit the selection covers exactly, if it covers one.
  ///
  /// Derived from the selection rather than from `current` so that Replace works
  /// after the user has clicked onto a match, dragged across one, or typed their
  /// way onto one -- and after a rescan has forgotten where the cursor was.
  fn hit_under_selection(&self) -> Option<usize> {
    let s = self.state.borrow();
    let (lo, hi) = self.buffer.bounds();
    let a = s.map.byte_offset(lo.offset().max(0) as usize);
    let b = s.map.byte_offset(hi.offset().max(0) as usize);
    s.hits.iter().position(|m| m.start == a && m.end == b)
  }

  /// Move to the next or previous hit and select it.
  fn go(&self, forward: bool) -> bool {
    let (was, now) = {
      let s = self.state.borrow();
      // Forwards, resume from the end of the selection; backwards, from its
      // start. With nothing selected both are the cursor, which is what a
      // collapsed cursor means.
      let (lo, hi) = self.buffer.bounds();
      let from = if forward { hi.offset() } else { lo.offset() };
      let byte = s.map.byte_offset(from.max(0) as usize);
      let next = if forward { s.hits.next_from(byte) } else { s.hits.prev_from(byte) };
      (s.current, next)
    };
    let Some(now) = now else {
      self.update_count();
      return false;
    };
    let (a, b) = {
      let s = self.state.borrow();
      let Some(m) = s.hits.get(now) else { return false };
      (s.map.char_offset(m.start) as i32, s.map.char_offset(m.end) as i32)
    };
    // Held for the tag changes: they reach `changed`, which would repaint the
    // whole buffer and rescan, throwing away which hit the cursor was on.
    if self.guard.replace(true) {
      return false;
    }
    let mut start = self.buffer.iter_at_offset(a);
    let end = self.buffer.iter_at_offset(b);
    self.buffer.select_range(&start, &end);
    self.view.scroll_to_iter(&mut start, 0.0, false, 0.0, 0.0);
    self.state.borrow_mut().move_marker(&self.buffer, was, Some(now));
    self.guard.set(false);
    self.update_count();
    true
  }

  /// Replace the hit under the cursor, then move to the next one.
  ///
  /// With the cursor not on a hit, this finds the next one and stops rather
  /// than replacing something. Writing over text the user had not selected yet
  /// is not a surprise worth having.
  fn replace_one(&self) {
    let Some(index) = self.hit_under_selection() else {
      self.go(true);
      return;
    };
    let (replacement, start, end) = {
      let s = self.state.borrow();
      let Some(m) = s.hits.get(index) else { return };
      (m.repl.clone().unwrap_or_default(), s.map.char_offset(m.start) as i32, s.map.char_offset(m.end) as i32)
    };
    if self.guard.replace(true) {
      return;
    }
    self.buffer.begin_user_action();
    let mut a = self.buffer.iter_at_offset(start);
    let mut b = self.buffer.iter_at_offset(end);
    self.buffer.delete(&mut a, &mut b);
    self.buffer.insert(&mut a, &replacement);
    self.buffer.end_user_action();
    self.guard.set(false);
    resync(&self.buffer, self.lang.selected(), &self.state, &self.guard);
    // On to the next one, so pressing Replace repeatedly walks the script.
    self.go(true);
  }

  /// Replace every hit, as one undoable edit.
  fn replace_all(&self) {
    let count = {
      let s = self.state.borrow();
      let count = s.hits.len();
      if count == 0 || self.guard.replace(true) {
        return;
      }
      // Back to front, because every `Match` is a byte range into the text as it
      // was before any of this started. Replacing the last one first leaves the
      // ranges of the ones before it still pointing at the right bytes; going
      // forwards would shift each one along by the length of the previous
      // replacement, and the second edit would land on the wrong text.
      self.buffer.begin_user_action();
      for m in s.hits.iter().rev() {
        let mut a = self.buffer.iter_at_offset(s.map.char_offset(m.start) as i32);
        let mut b = self.buffer.iter_at_offset(s.map.char_offset(m.end) as i32);
        self.buffer.delete(&mut a, &mut b);
        self.buffer.insert(&mut a, m.repl.as_deref().unwrap_or_default());
      }
      self.buffer.end_user_action();
      count
    };
    self.guard.set(false);
    resync(&self.buffer, self.lang.selected(), &self.state, &self.guard);
    // Reported in the output pane, where the rest of the editor says what it
    // did. The count label cannot carry it: after a replace-all there is nothing
    // left to count.
    let (mut start, mut end) = self.output.bounds();
    self.output.delete(&mut start, &mut end);
    self.output.insert_at_cursor(&Strings::ScrFindReplaced.get().replacen("{}", &count.to_string(), 1));
    self.update_count();
  }
}

/// The compiler's complaint, as one line.
///
/// The regex crate's error is several lines long with a caret diagram pointing
/// into the pattern, which is excellent and far too tall for a count label. The
/// tooltip gets the whole thing; the label gets the first line.
fn reason_of(e: &QueryError) -> String { e.reason().lines().next().unwrap_or("").to_string() }

// ── The bar ─────────────────────────────────────────────────────────────────

/// Handle on the bar, for the editor's key handler to open and close.
#[derive(Clone)]
pub(crate) struct FindBar {
  pub(crate) revealer: gtk::Revealer,
  w: W,
}

impl FindBar {
  /// Show the bar, put the cursor in the find field, and select what is already
  /// there so that typing replaces the old pattern rather than appending to it.
  pub(crate) fn open_find(&self) {
    self.revealer.set_reveal_child(true);
    self.w.state.borrow_mut().open = true;
    self.w.refresh();
    self.w.find_entry.grab_focus();
    self.w.find_entry.select_region(0, -1);
  }

  /// Show the bar and put the cursor in the replace field instead.
  pub(crate) fn open_replace(&self) {
    self.revealer.set_reveal_child(true);
    self.w.state.borrow_mut().open = true;
    self.w.refresh();
    self.w.replace_entry.grab_focus();
  }

  /// Hide the bar and take the highlights back off the buffer.
  pub(crate) fn close(&self) {
    self.revealer.set_reveal_child(false);
    self.w.state.borrow_mut().open = false;
    // Repaints the syntax colours and puts no highlights on top, because the
    // state knows the bar is shut and so has nothing to say.
    resync(&self.w.buffer, self.w.lang.selected(), &self.w.state, &self.w.guard);
    self.w.view.grab_focus();
  }
}

/// Build the find bar and hand back a handle to it.
///
/// GTK's own `SearchBar` is not used: `gtk_window_set_search_bar` -- the call
/// that installs its Ctrl+F and Escape accelerators -- is not exposed by gtk4-rs
/// 0.11, so a `SearchBar` here would be a widget with none of the behaviour
/// that makes it worth using. A `Revealer` and a key handler do the same job in
/// full.
pub(crate) fn attach(buffer: &gtk::TextBuffer, view: &gtk::TextView, lang: &gtk::DropDown, output: &gtk::TextBuffer, state: &Rc<RefCell<FindState>>, guard: &Rc<Cell<bool>>, ipad: i32) -> FindBar {
  install_css();

  let find_entry = gtk::SearchEntry::new();
  find_entry.set_hexpand(true);
  find_entry.set_placeholder_text(Some(&Strings::ScrFindPh.get()));
  let replace_entry = gtk::Entry::new();
  replace_entry.set_hexpand(true);
  replace_entry.set_placeholder_text(Some(&Strings::ScrFindReplPh.get()));

  let regex = toggle(&Strings::ScrFindRegex.get(), &Strings::ScrFindTipRegex.get());
  let case = toggle(&Strings::ScrFindCase.get(), &Strings::ScrFindTipCase.get());
  let word = toggle(&Strings::ScrFindWord.get(), &Strings::ScrFindTipWord.get());

  let count = gtk::Label::new(Some(&Strings::ScrFindNone.get()));
  count.add_css_class("dim-label");
  count.set_margin_start(ipad);

  let w = W {
    buffer: buffer.clone(),
    view: view.clone(),
    lang: lang.clone(),
    output: output.clone(),
    find_entry: find_entry.clone(),
    replace_entry: replace_entry.clone(),
    regex: regex.clone(),
    case: case.clone(),
    word: word.clone(),
    count: count.clone(),
    state: state.clone(),
    guard: guard.clone(),
  };

  // Arrows rather than the words. These two are the only controls in the bar
  // whose meaning is positional, and an up/down pair is what every other find
  // bar uses. `go-previous`/`go-next` -- what the debug window's back and
  // forward buttons use -- point along the line of text instead, which reads as
  // walking back and forth through the file rather than through the hits.
  let prev = arrow("go-up-symbolic", &format!("{} (Shift+F3)", Strings::ScrFindPrev.get()));
  let next = arrow("go-down-symbolic", &format!("{} (F3)", Strings::ScrFindNext.get()));
  let replace = gtk::Button::with_label(&Strings::ScrBtnReplace.get());
  replace.set_tooltip_text(Some("Replace (Enter)"));
  let replace_all = gtk::Button::with_label(&Strings::ScrBtnReplaceAll.get());
  replace_all.set_tooltip_text(Some("Replace all (Alt+Enter)"));
  // Close the bar. The glyph is unambiguous, and the tooltip spells the shortcut.
  let close_btn = gtk::Button::from_icon_name("window-close-symbolic");
  close_btn.set_tooltip_text(Some("Close (Esc)"));
  close_btn.update_property(&[gtk::accessible::Property::Label("Close (Esc)")]);
  close_btn.set_valign(gtk::Align::Center);
  let help_btn = gtk::Button::from_icon_name("dialog-information-symbolic");
  help_btn.set_tooltip_text(Some("Find/Replace help"));
  help_btn.update_property(&[gtk::accessible::Property::Label("Find/Replace help")]);
  help_btn.set_valign(gtk::Align::Center);

  // Every control ends in one of three places: re-search, move the cursor, or
  // write to the buffer. There is no fourth.
  find_entry.connect_changed({
    let w = w.clone();
    move |_| w.refresh()
  });
  replace_entry.connect_changed({
    let w = w.clone();
    move |_| w.refresh()
  });
  for t in [&regex, &case, &word] {
    t.connect_toggled({
      let w = w.clone();
      move |_| w.refresh()
    });
  }
  find_entry.connect_activate({
    let w = w.clone();
    move |_| {
      w.go(true);
    }
  });
  next.connect_clicked({
    let w = w.clone();
    move |_| {
      w.go(true);
    }
  });
  prev.connect_clicked({
    let w = w.clone();
    move |_| {
      w.go(false);
    }
  });
  replace.connect_clicked({
    let w = w.clone();
    move |_| w.replace_one()
  });
  replace_all.connect_clicked({
    let w = w.clone();
    move |_| w.replace_all()
  });

  let top = gtk::Box::new(gtk::Orientation::Horizontal, ipad);
  top.append(&find_entry);
  top.append(&regex);
  top.append(&case);
  top.append(&word);
  top.append(&count);
  top.append(&prev);
  top.append(&next);
  top.append(&help_btn);
  top.append(&close_btn);

  let bottom = gtk::Box::new(gtk::Orientation::Horizontal, ipad);
  bottom.append(&replace_entry);
  bottom.append(&replace);
  bottom.append(&replace_all);

  let bar_box = gtk::Box::new(gtk::Orientation::Vertical, ipad);
  bar_box.set_margin_bottom(ipad);
  bar_box.append(&top);
  bar_box.append(&bottom);

  let revealer = gtk::Revealer::new();
  revealer.set_hexpand(true);
  revealer.set_reveal_child(false);
  revealer.set_child(Some(&bar_box));

  let bar = FindBar { revealer, w };

  // Escape, on the bar rather than on the editor, because by the time the bar is
  // worth closing the cursor is in one of its fields and a key controller on the
  // editor would never see the key.
  let escape = gtk::EventControllerKey::new();
  let closer = bar.clone();
  escape.connect_key_pressed(move |_, keyval, _code, mods| {
    use gtk::gdk::{Key, ModifierType};
    if keyval == Key::Escape {
      closer.close();
      return gtk::glib::Propagation::Stop;
    }
    if keyval == Key::F3 {
      if mods.contains(ModifierType::SHIFT_MASK) {
        closer.w.go(false);
      } else {
        closer.w.go(true);
      }
      return gtk::glib::Propagation::Stop;
    }
    if keyval == Key::Return || keyval == Key::KP_Enter {
      let focused = closer.w.view.has_focus() || closer.w.find_entry.has_focus() || closer.w.replace_entry.has_focus();
      if mods.contains(ModifierType::ALT_MASK) {
        closer.w.replace_all();
        return gtk::glib::Propagation::Stop;
      }
      if focused && closer.w.replace_entry.has_focus() {
        closer.w.replace_one();
        return gtk::glib::Propagation::Stop;
      }
      // In find entry or view focus, Enter goes to next
      closer.w.go(!mods.contains(ModifierType::SHIFT_MASK));
      return gtk::glib::Propagation::Stop;
    }
    gtk::glib::Propagation::Proceed
  });
  bar_box.add_controller(escape);  close_btn.connect_clicked({
    let closer = bar.clone();
    move |_| closer.close()
  });  help_btn.connect_clicked({
    let view = bar.w.view.clone();
    move |_| {
      let parent = view.root().and_then(|w| w.downcast::<gtk::ApplicationWindow>().ok());
      let win = gtk::ApplicationWindow::builder().modal(true).resizable(true).title("Find/Replace").default_width(520).default_height(320).build();
      if let Some(ref p) = parent { win.set_transient_for(Some(p)); }
      let header = crate::ui::gtk::widgets::app_header();
      win.set_titlebar(Some(&header));
      let v = gtk::Box::new(gtk::Orientation::Vertical, 10);
      v.set_margin_all(12);
      win.set_child(Some(&v));
      let text = gtk::TextView::builder().editable(false).cursor_visible(false).wrap_mode(gtk::WrapMode::Word).build();
      let buf = text.buffer();
      buf.set_text("Regex examples:\n  .  any character\n  \\d digit  \\w word  \\s whitespace\n  ^ start  $ end\n  * zero+  + one+  ? optional\n  () groups  [] char class  | alternation\n  \\t \\n \\r escapes\n\nReplacement variables:\n  $1, $2... captured groups\n  $& full match\n\nHotkeys:\n  Ctrl+F/Ctrl+H open  F3/Shift+F3 next/prev\n  Enter in Find = next (Shift+Enter prev)\n  Enter in Replace = replace\n  Alt+Enter = Replace All  Esc = close");
      let sc = gtk::ScrolledWindow::builder().min_content_height(240).build();
      sc.set_child(Some(&text));
      v.append(&sc);

      win.present();
    }
  });



  bar
}

/// A find bar switch: a checkbox with a tooltip saying what it means.
///
/// A `CheckButton` and not a `ToggleButton`. These three are settings rather
/// than actions, and a `ToggleButton` is drawn as a button that happens to sit
/// down when you press it: pressed and released differ by a shading nobody is
/// looking for, so a switch that is on reads as a switch that is off, and the
/// only reliable way to tell is to go and look at what the search did. A
/// checkbox draws its own state and says so at a glance.
fn toggle(label: &str, tip: &str) -> gtk::CheckButton {
  let t = gtk::CheckButton::with_label(label);
  t.set_tooltip_text(Some(tip));
  t.set_valign(gtk::Align::Center);
  t
}

/// A find bar arrow: an icon button with a tooltip and an accessible name.
///
/// The accessible name is not decoration here. Replacing the word "Previous"
/// with a glyph takes away the only thing a screen reader had to announce, and a
/// control that announces itself as "button" is a control nobody using one can
/// find among the other buttons in the bar.
fn arrow(icon: &str, label: &str) -> gtk::Button {
  let b = gtk::Button::from_icon_name(icon);
  b.set_tooltip_text(Some(label));
  b.update_property(&[gtk::accessible::Property::Label(label)]);
  b.set_valign(gtk::Align::Center);
  b
}

/// The bar's two rules, installed once per process.
///
/// Local rather than added to the application's stylesheet because
/// `find-error` means nothing outside this widget, and because the editor window
/// can be opened more than once -- one provider per window would stack up copies
/// of the same two rules.
fn install_css() {
  static ONCE: std::sync::Once = std::sync::Once::new();
  ONCE.call_once(|| {
    let css = gtk::CssProvider::new();
    css.load_from_string(".find-error { color: var(--danger); font-weight: bold; }");
    if let Some(display) = gtk::gdk::Display::default() {
      gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
  });
}
