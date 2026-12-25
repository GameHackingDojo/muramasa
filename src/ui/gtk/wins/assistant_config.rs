use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::ai::config::AssistantConfig;
use black_box::assistant as ai;
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;

pub(crate) fn provider_dir() -> PathBuf {
  crate::CONSTS.conf_dir.join("providers")
}

fn field(label: &str, widget: &impl IsA<gtk::Widget>) -> (gtk::Box, gtk::Label) {
  let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let caption = gtk::Label::new(Some(label));
  caption.set_xalign(0.0);
  caption.set_width_chars(16);
  row.append(&caption);
  widget.set_hexpand(true);
  row.append(widget.upcast_ref::<gtk::Widget>());
  (row, caption)
}

fn spin(min: f64, max: f64, step: f64, value: f64) -> gtk::SpinButton {
  let s = gtk::SpinButton::with_range(min, max, step);
  s.set_value(value);
  s
}

fn provider_text(provider: &ai::catalog::Provider) -> String {
  ron::ser::to_string_pretty(provider, ron::ser::PrettyConfig::default()).unwrap_or_default()
}

fn unique_id(base: &str, catalog: &ai::Catalog) -> String {
  if catalog.provider(base).is_none() {
    return base.to_string();
  }
  for index in 1..1000 {
    let id = format!("{base}-{index}");
    if catalog.provider(&id).is_none() {
      return id;
    }
  }
  format!("{base}-copy")
}

pub(crate) fn assistant_settings_dialog(parent: &gtk::Window, on_changed: Rc<dyn Fn()>) {
  let dialog = gtk::ApplicationWindow::builder()
    .transient_for(parent)
    .modal(true)
    .resizable(true)
    .title("Assistant settings")
    .default_width(900)
    .default_height(720)
    .build();
  dialog.set_titlebar(Some(&crate::ui::gtk::widgets::app_header()));
  dialog.set_child(Some(&assistant_config_page(&provider_dir(), on_changed)));
  dialog.present();
}

pub(crate) fn assistant_config_page(providers_dir: &Path, on_changed: Rc<dyn Fn()>) -> gtk::Box {
  let settings = AssistantConfig::load();
  let providers_dir = providers_dir.to_path_buf();
  let catalog = Rc::new(RefCell::new(ai::Catalog::load(Some(&providers_dir))));
  for error in catalog.borrow().errors() {
    crate::log!("[ai] provider file {error}");
  }

  let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
  let notebook = gtk::Notebook::new();
  root.append(&notebook);

  let provider_ids = Rc::new(RefCell::new(Vec::<String>::new()));
  let provider_drop = gtk::DropDown::new(Some(gtk::StringList::new(&[])), None::<&gtk::Expression>);
  let model_drop = gtk::DropDown::new(Some(gtk::StringList::new(&[])), None::<&gtk::Expression>);
  let current_models = Rc::new(RefCell::new(Vec::<ai::catalog::Model>::new()));
  let base_entry = gtk::Entry::new();
  let key_entry = gtk::PasswordEntry::new();
  key_entry.set_show_peek_icon(true);
  let model_entry = gtk::Entry::new();
  let temp_spin = spin(-1.0, 2.0, 0.1, settings.temperature as f64);
  temp_spin.set_tooltip_text(Some("-1 leaves the endpoint's default alone"));
  let timeout_spin = spin(5.0, 600.0, 5.0, settings.timeout_secs as f64);
  let writes_cb = gtk::CheckButton::with_label("Allow writes");
  writes_cb.set_tooltip_text(Some("Lets the assistant change target memory and scroll rows in Act mode"));
  let mode_drop = gtk::DropDown::new(Some(gtk::StringList::new(&["Ask", "Act"])), None::<&gtk::Expression>);
  mode_drop.set_selected(if settings.mode.is_agent() { 1 } else { 0 });

  let (endpoint_field, _) = field("Endpoint", &base_entry);
  let (provider_field, _) = field("Provider", &provider_drop);
  let (models_field, _) = field("Model set", &model_drop);
  let (key_field, _) = field("API key", &key_entry);
  let (model_field, _) = field("Model", &model_entry);
  let (temp_field, _) = field("Temperature", &temp_spin);
  let (timeout_field, _) = field("Timeout (s)", &timeout_spin);
  let (mode_field, _) = field("Default mode", &mode_drop);
  let (writes_field, _) = field("Writes", &writes_cb);

  let rules_buffer = gtk::TextBuffer::new(None);
  rules_buffer.set_text(&settings.rules);
  let rules_view = gtk::TextView::with_buffer(&rules_buffer);
  rules_view.set_wrap_mode(gtk::WrapMode::WordChar);
  rules_view.set_left_margin(8);
  rules_view.set_right_margin(8);
  rules_view.set_top_margin(8);
  rules_view.set_bottom_margin(8);
  let rules_scrolled = gtk::ScrolledWindow::new();
  rules_scrolled.set_child(Some(&rules_view));
  rules_scrolled.set_vexpand(true);
  rules_scrolled.set_min_content_height(220);

  let source_buffer = gtk::TextBuffer::new(None);
  let source_view = gtk::TextView::with_buffer(&source_buffer);
  source_view.set_wrap_mode(gtk::WrapMode::WordChar);
  source_view.set_left_margin(8);
  source_view.set_right_margin(8);
  source_view.set_top_margin(8);
  source_view.set_bottom_margin(8);
  let source_scrolled = gtk::ScrolledWindow::new();
  source_scrolled.set_child(Some(&source_view));
  source_scrolled.set_vexpand(true);
  source_scrolled.set_min_content_height(260);
  let provider_error = gtk::Label::new(None);
  provider_error.set_xalign(0.0);
  provider_error.add_css_class("dim-label");
  let new_provider_btn = gtk::Button::with_label("New provider");
  let duplicate_btn = gtk::Button::with_label("Duplicate as user");
  let delete_provider_btn = gtk::Button::with_label("Delete user provider");
  let provider_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  provider_buttons.append(&new_provider_btn);
  provider_buttons.append(&duplicate_btn);
  provider_buttons.append(&delete_provider_btn);

  let connection = gtk::Box::new(gtk::Orientation::Vertical, 8);
  connection.set_margin_all(12);
  connection.append(&provider_field);
  connection.append(&models_field);
  connection.append(&endpoint_field);
  connection.append(&key_field);
  connection.append(&model_field);
  connection.append(&temp_field);
  connection.append(&timeout_field);
  connection.append(&mode_field);
  connection.append(&writes_field);
  notebook.append_page(&connection, Some(&gtk::Label::new(Some("Connection"))));

  let rules_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
  rules_page.set_margin_all(12);
  rules_page.append(&gtk::Label::new(Some("One rule per line. Rules are saved automatically and become the system context of a new chat.")));
  rules_page.append(&rules_scrolled);
  notebook.append_page(&rules_page, Some(&gtk::Label::new(Some("Rules"))));

  let providers_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
  providers_page.set_margin_all(12);
  providers_page.append(&gtk::Label::new(Some("Select a provider on the Connection tab, then edit it here. Built-in providers are read-only; duplicate one to customise it.")));
  providers_page.append(&provider_buttons);
  providers_page.append(&source_scrolled);
  providers_page.append(&provider_error);
  notebook.append_page(&providers_page, Some(&gtk::Label::new(Some("Providers"))));

  let ready = Rc::new(RefCell::new(false));
  let updating = Rc::new(RefCell::new(false));
  let programmatic = Rc::new(RefCell::new(false));

  let persist: Rc<dyn Fn()> = {
    let on_c = on_changed.clone();
    let base = base_entry.clone();
    let key = key_entry.clone();
    let ids = provider_ids.clone();
    let drop = provider_drop.clone();
    let model = model_entry.clone();
    let mode = mode_drop.clone();
    let rules = rules_buffer.clone();
    let temp = temp_spin.clone();
    let timeout = timeout_spin.clone();
    let writes = writes_cb.clone();
    Rc::new(move || {
      let config = AssistantConfig {
        base_url: base.text().trim().to_string(),
        api_key: key.text().to_string(),
        provider: ids.borrow().get(drop.selected() as usize).cloned().unwrap_or_else(|| "custom".into()),
        model: model.text().trim().to_string(),
        mode: if mode.selected() == 1 { ai::Mode::Agent } else { ai::Mode::Chat },
        rules: ai::Rules::parse(&rules.text(&rules.start_iter(), &rules.end_iter(), false).to_string()).as_text(),
        temperature: temp.value() as f32,
        timeout_secs: timeout.value().max(5.0) as u64,
        allow_writes: writes.is_active(),
      };
      match config.save() {
        Ok(()) => on_c(),
        Err(e) => crate::log!("[ai] cannot auto-save assistant settings: {e}"),
      }
    })
  };

  let pending_save = Rc::new(RefCell::new(false));
  let schedule_save: Rc<dyn Fn()> = {
    let ready_c = ready.clone();
    let pending = pending_save.clone();
    let persist = persist.clone();
    Rc::new(move || {
      if !*ready_c.borrow() || *pending.borrow() {
        return;
      }
      *pending.borrow_mut() = true;
      let pending = pending.clone();
      let persist = persist.clone();
      gtk::glib::idle_add_local_once(move || {
        persist();
        *pending.borrow_mut() = false;
      });
    })
  };

  let update_writes: Rc<dyn Fn()> = {
    let writes = writes_cb.clone();
    let mode = mode_drop.clone();
    Rc::new(move || {
      writes.set_sensitive(mode.selected() == 1);
    })
  };

  let apply_provider: Rc<dyn Fn(usize)> = {
    let model_drop_c = model_drop.clone();
    let model_entry_c = model_entry.clone();
    let models_c = current_models.clone();
    let base_c = base_entry.clone();
    let source_buffer_c = source_buffer.clone();
    let source_view_c = source_view.clone();
    let delete_btn_c = delete_provider_btn.clone();
    let error_c = provider_error.clone();
    let catalog_c = catalog.clone();
    let ids_c = provider_ids.clone();
    let updating_c = updating.clone();
    let programmatic_c = programmatic.clone();
    let update_writes_c = update_writes.clone();
    Rc::new(move |index| {
      if *updating_c.borrow() {
        return;
      }
      *updating_c.borrow_mut() = true;
      *programmatic_c.borrow_mut() = true;
      let Some(id) = ids_c.borrow().get(index).cloned() else {
        *programmatic_c.borrow_mut() = false;
        *updating_c.borrow_mut() = false;
        return;
      };
      if let Some(provider) = catalog_c.borrow().provider(&id) {
        base_c.set_text(&provider.base_url);
        let names: Vec<&str> = provider.models.iter().map(|m| if m.name.is_empty() { m.id.as_str() } else { m.name.as_str() }).collect();
        model_drop_c.set_model(Some(&gtk::StringList::new(&names)));
        *models_c.borrow_mut() = provider.models.clone();
        model_drop_c.set_selected(0);
        if let Some(model) = provider.models.first() {
          model_entry_c.set_text(&model.id);
        }
        source_buffer_c.set_text(&provider_text(provider));
        source_view_c.set_editable(catalog_c.borrow().is_user(&id));
        delete_btn_c.set_sensitive(catalog_c.borrow().is_user(&id));
      }
      error_c.set_label("");
      update_writes_c();
      *programmatic_c.borrow_mut() = false;
      *updating_c.borrow_mut() = false;
    })
  };

  let reload_providers: Rc<dyn Fn(&str)> = {
    let dir = providers_dir.clone();
    let drop = provider_drop.clone();
    let ids = provider_ids.clone();
    let catalog = catalog.clone();
    let source_buffer = source_buffer.clone();
    let source_view = source_view.clone();
    let delete_btn = delete_provider_btn.clone();
    let models = current_models.clone();
    let error = provider_error.clone();
    let updating = updating.clone();
    let programmatic = programmatic.clone();
    let update_writes = update_writes.clone();
    Rc::new(move |selected_id| {
      *updating.borrow_mut() = true;
      *programmatic.borrow_mut() = true;
      let loaded = ai::Catalog::load(Some(&dir));
      for issue in loaded.errors() {
        crate::log!("[ai] provider file {issue}");
      }
      *catalog.borrow_mut() = loaded;
      let entries = catalog.borrow().providers().to_vec();
      *ids.borrow_mut() = entries.iter().map(|p| p.id.clone()).collect();
      let names: Vec<&str> = entries.iter().map(|p| p.name.as_str()).collect();
      drop.set_model(Some(&gtk::StringList::new(&names)));
      let index = entries.iter().position(|p| p.id == selected_id).unwrap_or(0);
      drop.set_selected(index as u32);
      if let Some(provider) = entries.get(index) {
        source_buffer.set_text(&provider_text(provider));
        *models.borrow_mut() = provider.models.clone();
        source_view.set_editable(catalog.borrow().is_user(&provider.id));
        delete_btn.set_sensitive(catalog.borrow().is_user(&provider.id));
      }
      error.set_label("");
      update_writes();
      *programmatic.borrow_mut() = false;
      *updating.borrow_mut() = false;
    })
  };

  let draft = Rc::new(RefCell::new(false));
  let persist_provider: Rc<dyn Fn()> = {
    let dir = providers_dir.clone();
    let updating = updating.clone();
    let source_buffer = source_buffer.clone();
    let source_view = source_view.clone();
    let error = provider_error.clone();
    let ids = provider_ids.clone();
    let drop = provider_drop.clone();
    let catalog = catalog.clone();
    let reload = reload_providers.clone();
    let draft = draft.clone();
    let on_c = on_changed.clone();
    Rc::new(move || {
      if *updating.borrow() || !source_view.is_editable() {
        return;
      }
      let text = source_buffer.text(&source_buffer.start_iter(), &source_buffer.end_iter(), false).to_string();
      let selected_id = ids.borrow().get(drop.selected() as usize).cloned().unwrap_or_default();
      let parsed = match ai::catalog::parse_provider(&text) {
        Ok(provider) => provider,
        Err(e) => {
          error.set_label(&format!("Invalid provider: {e}"));
          return;
        }
      };
      if *draft.borrow() && catalog.borrow().provider(&parsed.id).is_some() {
        error.set_label("That provider id already exists.");
        return;
      }
      let current = if *draft.borrow() { None } else { catalog.borrow().user_file(&selected_id).map(Path::to_path_buf) };
      match ai::Catalog::save_user_provider(&dir, current.as_deref(), &text) {
        Ok(_) => {
          error.set_label("Saved.");
          *draft.borrow_mut() = false;
          source_view.set_editable(true);
          reload(&parsed.id);
          on_c();
        }
        Err(e) => error.set_label(&e),
      }
    })
  };

  let pending_provider = Rc::new(RefCell::new(false));
  let schedule_provider: Rc<dyn Fn()> = {
    let ready_c = ready.clone();
    let programmatic_c = programmatic.clone();
    let pending = pending_provider.clone();
    let persist = persist_provider.clone();
    Rc::new(move || {
      if !*ready_c.borrow() || *programmatic_c.borrow() || *pending.borrow() {
        return;
      }
      *pending.borrow_mut() = true;
      let pending = pending.clone();
      let persist = persist.clone();
      gtk::glib::idle_add_local_once(move || {
        persist();
        *pending.borrow_mut() = false;
      });
    })
  };

  provider_drop.connect_selected_notify({
    let apply = apply_provider.clone();
    let update = update_writes.clone();
    let save = schedule_save.clone();
    let updating = updating.clone();
    move |drop| {
      if *updating.borrow() {
        return;
      }
      let index = drop.selected() as usize;
      apply(index);
      update();
      save();
    }
  });
  model_drop.connect_selected_notify({
    let model_entry = model_entry.clone();
    let models = current_models.clone();
    move |drop| {
      let id = models
        .borrow()
        .get(drop.selected() as usize)
        .map(|model| model.id.clone())
        .or_else(|| drop.selected_item().and_downcast::<gtk::StringObject>().map(|o| o.string().to_string()));
      if let Some(id) = id {
        model_entry.set_text(&id);
      }
    }
  });
  base_entry.connect_changed({
    let save = schedule_save.clone();
    move |_| save()
  });
  key_entry.connect_changed({
    let save = schedule_save.clone();
    move |_| save()
  });
  model_entry.connect_changed({
    let save = schedule_save.clone();
    move |_| save()
  });
  temp_spin.connect_value_changed({
    let save = schedule_save.clone();
    move |_| save()
  });
  timeout_spin.connect_value_changed({
    let save = schedule_save.clone();
    move |_| save()
  });
  writes_cb.connect_toggled({
    let save = schedule_save.clone();
    move |_| save()
  });
  mode_drop.connect_selected_notify({
    let update = update_writes.clone();
    let save = schedule_save.clone();
    move |_| {
      update();
      save();
    }
  });
  rules_buffer.connect_changed({
    let save = schedule_save.clone();
    move |_| save()
  });
  source_buffer.connect_changed({
    let save = schedule_provider.clone();
    move |_| save()
  });

  new_provider_btn.connect_clicked({
    let source_buffer = source_buffer.clone();
    let source_view = source_view.clone();
    let error = provider_error.clone();
    let catalog = catalog.clone();
    let programmatic = programmatic.clone();
    let is_draft = draft.clone();
    move |_| {
      let id = unique_id("new-provider", &catalog.borrow());
      let text = format!("(id: \"{id}\", name: \"New provider\", base_url: \"https://example.invalid/v1\", api_key_env: [], models: [(id: \"model\", name: \"Model\", tools: true)])");
      *is_draft.borrow_mut() = true;
      *programmatic.borrow_mut() = true;
      source_view.set_editable(true);
      source_buffer.set_text(&text);
      *programmatic.borrow_mut() = false;
      error.set_label("Change the id, name, endpoint, and models; the file saves as you type.");
    }
  });
  duplicate_btn.connect_clicked({
    let ids = provider_ids.clone();
    let drop = provider_drop.clone();
    let catalog = catalog.clone();
    let source_buffer = source_buffer.clone();
    let source_view = source_view.clone();
    let error = provider_error.clone();
    let programmatic = programmatic.clone();
    let is_draft = draft.clone();
    move |_| {
      let Some(id) = ids.borrow().get(drop.selected() as usize).cloned() else {
        return;
      };
      let Some(provider) = catalog.borrow().provider(&id).cloned() else {
        return;
      };
      let mut copy = provider;
      copy.id = unique_id(&format!("{id}-copy"), &catalog.borrow());
      copy.name = format!("{} (copy)", copy.name);
      *is_draft.borrow_mut() = true;
      *programmatic.borrow_mut() = true;
      source_view.set_editable(true);
      source_buffer.set_text(&provider_text(&copy));
      *programmatic.borrow_mut() = false;
      error.set_label("Review the copy; it saves as a new user provider as you type.");
    }
  });
  delete_provider_btn.connect_clicked({
    let dir = providers_dir.clone();
    let ids = provider_ids.clone();
    let drop = provider_drop.clone();
    let catalog = catalog.clone();
    let reload = reload_providers.clone();
    let source_view = source_view.clone();
    move |_| {
      let Some(id) = ids.borrow().get(drop.selected() as usize).cloned() else {
        return;
      };
      let Some(path) = catalog.borrow().user_file(&id).map(Path::to_path_buf) else {
        return;
      };
      let dialog = gtk::MessageDialog::builder()
        .message_type(gtk::MessageType::Question)
        .buttons(gtk::ButtonsType::OkCancel)
        .text(format!("Delete the user provider file {}?", path.display()))
        .build();
      if let Some(root) = source_view.root().and_downcast::<gtk::Window>() {
        dialog.set_transient_for(Some(&root));
      }
      let reload = reload.clone();
      let on_c = on_changed.clone();
      let dir = dir.clone();
      dialog.connect_response(move |dialog, response| {
        dialog.close();
        if response != gtk::ResponseType::Ok {
          return;
        }
        match ai::Catalog::delete_user_provider(&dir, &path) {
          Ok(()) => {
            reload("");
            on_c();
          }
          Err(e) => crate::log!("[ai] cannot delete provider file: {e}"),
        }
      });
      dialog.present();
    }
  });

  let initial_index = {
    let entries = catalog.borrow().providers().to_vec();
    entries.iter().position(|p| p.id == settings.provider).unwrap_or(0)
  };
  reload_providers(&settings.provider);
  apply_provider(initial_index);
  let initial_provider = catalog.borrow().provider(&settings.provider).cloned();
  if let Some(provider) = initial_provider {
    let names: Vec<&str> = provider.models.iter().map(|m| if m.name.is_empty() { m.id.as_str() } else { m.name.as_str() }).collect();
    model_drop.set_model(Some(&gtk::StringList::new(&names)));
    *current_models.borrow_mut() = provider.models.clone();
    if let Some(index) = provider.models.iter().position(|m| m.id == settings.model) {
      model_drop.set_selected(index as u32);
    }
  }
  base_entry.set_text(&settings.base_url);
  key_entry.set_text(&settings.api_key);
  model_entry.set_text(&settings.model);
  temp_spin.set_value(settings.temperature as f64);
  timeout_spin.set_value(settings.timeout_secs as f64);
  writes_cb.set_active(settings.allow_writes);
  mode_drop.set_selected(if settings.mode.is_agent() { 1 } else { 0 });
  update_writes();
  *ready.borrow_mut() = true;

  root
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_new_provider_id_stays_unique() {
    let catalog = ai::Catalog::load(None);
    assert_eq!(unique_id("openai", &catalog), "openai-1");
    assert_eq!(unique_id("brand-new", &catalog), "brand-new");
  }

  #[test]
  fn a_provider_file_round_trips_through_ron() {
    let provider = ai::Catalog::load(None).providers()[0].clone();
    let back = ai::catalog::parse_provider(&provider_text(&provider)).unwrap();
    assert_eq!(back, provider);
  }

  #[test]
  fn the_shared_page_has_connection_rules_and_provider_tabs() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let dir = std::env::temp_dir().join(format!("muramasa-assistant-page-test-{}", std::process::id()));
      let _ = std::fs::remove_dir_all(&dir);
      std::fs::create_dir_all(&dir).unwrap();
      let page = assistant_config_page(&dir, Rc::new(|| {}));
      let notebook = page.first_child().unwrap().downcast::<gtk::Notebook>().unwrap();
      assert_eq!(notebook.n_pages(), 3);
      let tabs: Vec<String> = (0..notebook.n_pages())
        .filter_map(|index| notebook.nth_page(Some(index)).and_then(|page| notebook.tab_label_text(&page)).map(|text| text.to_string()))
        .collect();
      assert_eq!(tabs, ["Connection", "Rules", "Providers"]);
      let _ = std::fs::remove_dir_all(&dir);
    });
  }
}
