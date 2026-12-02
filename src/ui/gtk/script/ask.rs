//! The two windows a plugin can put in front of the user, and the bridge that
//! carries the question from the plugin's thread to this one.
//!
//! # Why a bridge at all
//!
//! `render` blocks: the plugin calls into the host to ask for a script name, and
//! nothing happens until a human answers. That call happens on whatever thread
//! decided to render, and the one thing it must not be is the thread that is
//! supposed to draw the dialog -- the main loop would be waiting on the dialog
//! it is meant to be presenting. So rendering happens on a worker thread, the
//! worker's [`GtkPrompter`] sends the question across a channel, and the GTK
//! thread (which is exactly this one, when a plugin opens a window) answers it.
//!
//! The two halves never block one another: the *worker* waits on the answer;
//! this side shows a window and returns, and the window's buttons send the
//! answer back. If the bridge is torn down under a waiting worker, the worker
//! gets the answer a cancelled dialog would have produced -- never a fabricated
//! string the template would cheerfully insert.

use crate::ui::gtk::strings::Strings;
use black_box::plugin::{Answer, Dialog, Prompter};
use crossbeam::channel::Sender;
use gtk4 as gtk;
use gtk::prelude::*;
use kutility::MarginAll;
use std::cell::Cell;
use std::rc::Rc;

/// One question travelling from a worker thread to the GTK thread.
///
/// `reply` answers the question; sending through it unblocks the worker. There
/// is exactly one answering sender, so a window that sent and closed cannot send
/// again and a window that was merely closed cannot fail to send.
pub struct AskRequest {
  pub dialog: Dialog,
  pub reply: Sender<Answer>,
}

/// The plugin's view of the bridge: something to ask through.
///
/// One per render, because a render is one question chain; nothing is shared
/// here beyond the channel.
pub struct GtkPrompter {
  /// The far end of this channel is attached to the GTK main loop, in the
  /// script editor. Sending fails only when the loop is gone, which means the
  /// editor is closing and nobody is listening.
  pub tx: Sender<AskRequest>,
}

/// The only answer that invents nothing: the user was not shown a window, or it
/// is gone, so they did not answer.
fn cancelled(dialog: &Dialog) -> Answer {
  match dialog {
    Dialog::InputQuery { .. } => Answer::Text(None),
    Dialog::MsgBox { .. } => Answer::Acknowledged(false),
  }
}

impl Prompter for GtkPrompter {
  fn ask(&self, dialog: Dialog) -> Answer {
    let (reply, rx) = crossbeam::channel::bounded(1);
    if self.tx.send(AskRequest { dialog: dialog.clone(), reply }).is_err() {
      return cancelled(&dialog);
    }
    rx.recv().unwrap_or_else(|_| cancelled(&dialog))
  }
}

/// Show a window asking for a string, and answer when it is closed.
///
/// `default` seeds the text entry; the plugin is entitled to suggest something.
/// The returned text is whatever is in the entry when OK is pressed -- an empty
/// string is a real answer and is sent as one. The window being closed without
/// the OK button is a cancellation.
pub fn show_input_query(parent: &gtk::ApplicationWindow, title: &str, prompt: &str, default: &str, reply: Sender<Answer>) {
  let win = gtk::ApplicationWindow::builder().transient_for(parent).modal(true).resizable(false).title(title).default_width(420).default_height(0).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 10);
  vbox.set_margin_all(12);
  win.set_child(Some(&vbox));

  let lbl = gtk::Label::new(Some(prompt));
  lbl.set_wrap(true);
  lbl.set_xalign(0.0);
  vbox.append(&lbl);

  let entry = gtk::Entry::new();
  entry.set_text(default);
  entry.set_activates_default(true);
  vbox.append(&entry);

  let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
  bar.set_halign(gtk::Align::Fill);
  bar.set_hexpand(true);
  vbox.append(&bar);
  let cancel = gtk::Button::with_label(&Strings::DlgBtnCancel.get());
  cancel.set_hexpand(true);
  let ok = gtk::Button::with_label(&Strings::DlgBtnOk.get());
  ok.set_hexpand(true);
  win.set_default_widget(Some(&ok));
  bar.append(&cancel);
  bar.append(&ok);

  // The worker is waiting; whatever happens, it must get an answer exactly once.
  let sent = Rc::new(Cell::new(false));
  fn send_once(sent: &Rc<Cell<bool>>, reply: &Sender<Answer>, answer: Answer) {
    if sent.replace(true) {
      return;
    }
    let _ = reply.send(answer);
  }

  ok.connect_clicked({
    let reply = reply.clone();
    let sent = sent.clone();
    let entry = entry.clone();
    let win = win.clone();
    move |_| {
      send_once(&sent, &reply, Answer::Text(Some(entry.text().to_string())));
      win.close();
    }
  });
  cancel.connect_clicked({
    let reply = reply.clone();
    let sent = sent.clone();
    let win = win.clone();
    move |_| {
      send_once(&sent, &reply, Answer::Text(None));
      win.close();
    }
  });
  win.connect_close_request(move |win| {
    send_once(&sent, &reply, Answer::Text(None));
    win.close();
    gtk::glib::Propagation::Proceed
  });

  win.present();
}

/// Show a window asking the user to accept or decline something, and answer when
/// it is closed.
///
/// The buttons are OK and Cancel: OK is the acceptance, Cancel is the refusal.
/// `offer_cancel` is whether the Cancel button exists at all -- without it, the
/// only shapes of answer are "OK" and "the window went away".
pub fn show_msg_box(parent: &gtk::ApplicationWindow, title: &str, message: &str, offer_cancel: bool, reply: Sender<Answer>) {
  let win = gtk::ApplicationWindow::builder().transient_for(parent).modal(true).resizable(false).title(title).default_width(420).default_height(0).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 10);
  vbox.set_margin_all(12);
  win.set_child(Some(&vbox));

  let lbl = gtk::Label::new(Some(message));
  lbl.set_wrap(true);
  lbl.set_xalign(0.0);
  vbox.append(&lbl);

  let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
  bar.set_halign(gtk::Align::Fill);
  bar.set_hexpand(true);
  vbox.append(&bar);

  let sent = Rc::new(Cell::new(false));
  fn send_once(sent: &Rc<Cell<bool>>, reply: &Sender<Answer>, answer: Answer) {
    if sent.replace(true) {
      return;
    }
    let _ = reply.send(answer);
  }

  // Cancellation left, confirmation right. Both stretch evenly so their
  // visual weight is equal across the dialog.
  let ok = gtk::Button::with_label(&Strings::DlgBtnOk.get());
  ok.set_hexpand(true);
  win.set_default_widget(Some(&ok));

  if offer_cancel {
    let cancel = gtk::Button::with_label(&Strings::DlgBtnCancel.get());
    cancel.set_hexpand(true);
    bar.append(&cancel);
    cancel.connect_clicked({
      let reply = reply.clone();
      let sent = sent.clone();
      let win = win.clone();
      move |_| {
        send_once(&sent, &reply, Answer::Acknowledged(false));
        win.close();
      }
    });
  }
  bar.append(&ok);
  ok.connect_clicked({
    let reply = reply.clone();
    let sent = sent.clone();
    let win = win.clone();
    move |_| {
      send_once(&sent, &reply, Answer::Acknowledged(true));
      win.close();
    }
  });
  win.connect_close_request(move |win| {
    send_once(&sent, &reply, Answer::Acknowledged(false));
    win.close();
    gtk::glib::Propagation::Proceed
  });

  win.present();
}
