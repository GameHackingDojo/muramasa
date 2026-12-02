mod imp {
  use std::cell::RefCell;

  use gtk::{glib::{self}, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::ListBoxRow)]
  pub struct ListBoxRow {
    #[property(get, set, construct_only)]
    object: RefCell<Option<glib::Object>>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for ListBoxRow {
    const NAME: &str = "ExListBoxRow";
    type ParentType = gtk::ListBoxRow;
    type Type = super::ListBoxRow;
  }

  #[glib::derived_properties]
  impl ObjectImpl for ListBoxRow {
    fn constructed(&self) { self.parent_constructed(); }
  }

  impl WidgetImpl for ListBoxRow {}
  impl ListBoxRowImpl for ListBoxRow {}
}

use gtk::prelude::*;
use gtk4::{self as gtk};

gtk::glib::wrapper! {
  pub struct ListBoxRow(ObjectSubclass<imp::ListBoxRow>)
    @extends gtk::Widget, gtk::ListBoxRow,
    @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl ListBoxRow {
  pub fn new(object: &gtk::glib::Object) -> Self {
    gtk::glib::Object::builder().property("object", object).build()
  }

  pub fn con<F: Fn(&gtk::glib::Object) -> gtk::Widget>(&self, f: F) {
    if let Some(ref obj) = self.object() {
      let widget = f(obj);
      self.set_child(Some(&widget));
    }
  }
}
