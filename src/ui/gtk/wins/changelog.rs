use crate::changelog;
use crate::ui::gtk::strings::Strings;
use gtk::prelude::*;
use gtk4 as gtk;
use kutility::MarginAll;
use std::sync::Once;

const CSS: &str = "
.changelog-card {
  background-color: var(--bg-secondary);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 14px;
}
.changelog-version {
  font-size: 1.2em;
  font-weight: 700;
}
.changelog-date {
  color: var(--fg-secondary);
  font-size: 0.9em;
}
.changelog-chip {
  border-radius: 999px;
  padding: 1px 10px;
  font-size: 0.78em;
  font-weight: 700;
}
.changelog-chip-added {
  background-color: var(--accent);
  color: var(--accent-fg);
}
.changelog-chip-changed {
  background-color: #b26a00;
  color: #ffffff;
}
.changelog-chip-fixed {
  background-color: #2f855a;
  color: #ffffff;
}
.changelog-chip-removed {
  background-color: var(--danger);
  color: #ffffff;
}
.changelog-chip-security {
  background-color: #6b46c1;
  color: #ffffff;
}
.changelog-chip-current {
  background-color: transparent;
  border: 1px solid var(--accent);
  color: var(--accent);
  padding: 0 9px;
}
.changelog-empty-icon {
  color: var(--fg-secondary);
}
";

fn install_css() {
  static ONCE: Once = Once::new();
  ONCE.call_once(|| {
    let Some(display) = gtk::gdk::Display::default() else {
      return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
  });
}

fn chip(label: &str, class: &str) -> gtk::Label {
  let chip = gtk::Label::new(Some(label));
  chip.add_css_class("changelog-chip");
  chip.add_css_class(class);
  chip.set_width_request(78);
  chip.set_xalign(0.5);
  chip.set_valign(gtk::Align::Start);
  chip
}

fn release_card(release: &changelog::Release) -> gtk::Box {
  let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
  card.add_css_class("changelog-card");

  let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  top.set_valign(gtk::Align::Center);

  let version = gtk::Label::new(Some(&format!("v{}", release.version)));
  version.add_css_class("changelog-version");
  top.append(&version);

  if !release.date.is_empty() {
    let date = gtk::Label::new(Some(release.date));
    date.add_css_class("changelog-date");
    top.append(&date);
  }

  if release.version == changelog::current_version() {
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    top.append(&spacer);
    top.append(&chip(&Strings::ChangelogCurrent.get(), "changelog-chip-current"));
  }

  card.append(&top);

  if !release.headline.is_empty() {
    let headline = gtk::Label::new(Some(release.headline));
    headline.add_css_class("heading");
    headline.set_wrap(true);
    headline.set_xalign(0.0);
    card.append(&headline);
  }

  let changes = gtk::Box::new(gtk::Orientation::Vertical, 6);
  for change in release.changes {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_valign(gtk::Align::Start);
    row.append(&chip(change.category.label(), change.category.css_class()));
    let text = gtk::Label::new(Some(change.text));
    text.set_wrap(true);
    text.set_xalign(0.0);
    text.set_hexpand(true);
    row.append(&text);
    changes.append(&row);
  }
  card.append(&changes);

  card
}

fn empty_state() -> gtk::Box {
  let empty = gtk::Box::new(gtk::Orientation::Vertical, 12);
  empty.set_valign(gtk::Align::Center);
  empty.set_halign(gtk::Align::Center);
  empty.set_vexpand(true);
  empty.set_margin_start(32);
  empty.set_margin_end(32);

  let icon = gtk::Image::from_icon_name("document-open-recent-symbolic");
  icon.set_pixel_size(64);
  icon.add_css_class("changelog-empty-icon");
  icon.set_halign(gtk::Align::Center);
  empty.append(&icon);

  let title = gtk::Label::new(Some(&Strings::ChangelogEmptyTitle.get()));
  title.add_css_class("title-3");
  title.set_halign(gtk::Align::Center);
  empty.append(&title);

  let body = gtk::Label::new(Some(&Strings::ChangelogEmptyBody.get()));
  body.add_css_class("dim-label");
  body.set_wrap(true);
  body.set_justify(gtk::Justification::Center);
  body.set_max_width_chars(44);
  body.set_halign(gtk::Align::Center);
  empty.append(&body);

  empty
}

pub(crate) fn changelog_win(mwin: &gtk::ApplicationWindow) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::Changelog) { return; }

  install_css();

  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(false).resizable(true).title(Strings::ChangelogTitle.get()).default_width(560).default_height(640).build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::Changelog, &win);

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let releases = changelog::releases();
  if releases.is_empty() {
    win.set_child(Some(&empty_state()));
  } else {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 12);
    list.set_margin_all(16);
    for release in releases {
      list.append(&release_card(release));
    }

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_child(Some(&list));
    scrolled.set_hexpand(true);
    scrolled.set_vexpand(true);
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    win.set_child(Some(&scrolled));
  }

  win.present();
}
