use gtk4::{self as gtk, gio::{self, prelude::*}, prelude::*};
use std::{cell::{Cell, RefCell}, rc::Rc};

pub(crate) fn attach<M: IsA<gio::ListModel>>(lb: &gtk::ListBox, model: &M, row_class: &str) {
  let pos = Rc::new(Cell::new(None::<(f64, f64)>));
  let current = Rc::new(RefCell::new(None::<gtk::ListBoxRow>));
  let apply: Rc<dyn Fn(Option<(f64, f64)>)> = {
    let lb = lb.clone();
    let row_class = row_class.to_string();
    let current = current.clone();
    Rc::new(move |p| {
      let target = p.and_then(|(_, y)| lb.row_at_y(y as i32));
      let mut cur = current.borrow_mut();
      if cur.as_ref().map(|r| r.as_ptr()) == target.as_ref().map(|r| r.as_ptr()) {
        return;
      }
      if let Some(old) = cur.take() {
        old.remove_css_class(&row_class);
      }
      if let Some(ref row) = target {
        row.add_css_class(&row_class);
      }
      *cur = target;
    })
  };

  let motion = gtk::EventControllerMotion::new();
  motion.connect_motion({
    let pos = pos.clone();
    let apply = apply.clone();
    move |_, x, y| {
      pos.set(Some((x, y)));
      apply(Some((x, y)));
    }
  });
  motion.connect_leave({
    let pos = pos.clone();
    let apply = apply.clone();
    move |_| {
      pos.set(None);
      apply(None);
    }
  });
  lb.add_controller(motion);

  model.connect_items_changed(move |_, _, _, _| apply(pos.get()));
}
