//! The session's notification history.
//!
//! Every message that went through [`crate::ui::gtk::notify`] is here, in the
//! order it was shown, with the time since the session started and whether it
//! was a toast or a message box. The history itself belongs to the message
//! owner, not to this window: the window only draws it, so opening the log late
//! still shows everything from the beginning of the session.

use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;
use kutility::MarginAll;

use crate::ui::gtk::notify::{self, Entry};

const EMPTY: &str = "No notifications yet.";

/// Build the text the window shows, including the empty-state line.
fn render(entries: &[Entry]) -> String {
  if entries.is_empty() {
    return EMPTY.to_string();
  }
  entries.iter().map(Entry::text).collect()
}

pub fn notify_log_window(mwin: &gtk::ApplicationWindow) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::NotificationLog) { return; }

  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder()
    .transient_for(mwin)
    .modal(false)
    .resizable(true)
    .title("Notification Log")
    .default_width(760)
    .default_height(520)
    .build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::NotificationLog, &win);

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let clear_btn = gtk::Button::with_label("Clear");
  clear_btn.set_tooltip_text(Some("Forget every recorded notification"));
  header.pack_start(&clear_btn);

  let copy_btn = gtk::Button::with_label("Copy All");
  copy_btn.set_tooltip_text(Some("Copy the log to the clipboard"));
  header.pack_end(&copy_btn);

  let buffer = gtk::TextBuffer::new(None);
  let view = gtk::TextView::with_buffer(&buffer);
  view.set_editable(false);
  view.set_monospace(true);
  view.add_css_class("ed-mono");
  view.set_wrap_mode(gtk::WrapMode::WordChar);
  view.set_cursor_visible(false);

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_child(Some(&view));
  scrolled.set_hexpand(true);
  scrolled.set_vexpand(true);
  scrolled.set_margin_all(consts.margin);
  win.set_child(Some(&scrolled));

  buffer.set_text(&render(&notify::history()));

  clear_btn.connect_clicked({
    let buffer = buffer.clone();
    move |_| {
      notify::clear();
      buffer.set_text(EMPTY);
    }
  });

  copy_btn.connect_clicked({
    let buffer = buffer.clone();
    move |_| {
      let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
      if text != EMPTY {
        kutility::GTKutility::copy_text(text);
      }
    }
  });

  // Live append.  The revision decides when there is something to draw: it
  // changes on every record and on a clear, unlike the length, which stops
  // moving once the history is full.  Re-rendering a bounded history costs less
  // than tracking the last entry, and one source at 300 ms is nothing.
  //
  // The view keeps the reader's place: a new message while they are scrolled
  // up must not yank them back to the top.  If they were at the bottom, they
  // stay at the bottom, which is where a live log is read.
  let buffer_c = buffer.clone();
  let win_c = win.clone();
  let adj_c = scrolled.vadjustment();
  let mut shown = notify::revision();
  gtk::glib::timeout_add_local(Duration::from_millis(300), move || {
    if !win_c.is_visible() {
      return gtk::glib::ControlFlow::Break;
    }
    let revision = notify::revision();
    if revision != shown {
      shown = revision;
      let at_bottom = adj_c.value() + adj_c.page_size() >= adj_c.upper() - 1.0;
      let value = adj_c.value();
      buffer_c.set_text(&render(&notify::history()));
      let adj = adj_c.clone();
      gtk::glib::idle_add_local_once(move || {
        let target = if at_bottom { adj.upper() - adj.page_size() } else { value.min(adj.upper() - adj.page_size()) };
        adj.set_value(target.max(adj.lower()));
      });
    }
    gtk::glib::ControlFlow::Continue
  });

  win.present();

  // Open on the newest message: after a session's worth of history the newest
  // entry is the one the user came for.
  let adj = scrolled.vadjustment();
  gtk::glib::idle_add_local_once(move || adj.set_value(adj.upper() - adj.page_size()));
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::notify::Route;

  #[test]
  fn an_empty_history_says_so_instead_of_being_blank() {
    assert_eq!(render(&[]), EMPTY);
  }

  #[test]
  fn the_rendered_log_keeps_the_order_it_was_shown_in() {
    let entries = vec![
      Entry { at: Duration::from_millis(1_000), route: Route::Toast, title: "Copied".into(), body: "0x401000".into() },
      Entry { at: Duration::from_millis(2_000), route: Route::Box, title: "Error".into(), body: "boom".into() },
    ];
    let text = render(&entries);
    assert!(text.starts_with("[+00:01.000] Toast  Copied\n"));
    assert!(text.contains("[+00:02.000] Box    Error\n    boom\n"));
  }
}
