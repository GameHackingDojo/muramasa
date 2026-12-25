use crate::ui::gtk::strings::Strings;
use black_box::ValueType;
use gtk4::{self as gtk, prelude::*};
use std::{cell::{Cell, RefCell}, rc::Rc};

const MODE_HEX: u32 = 0;
const MODE_DEC: u32 = 1;
const MODE_FLOAT: u32 = 2;
const MODE_TEXT: u32 = 3;
const MODE_POINTER: u32 = 4;

#[derive(Clone, Copy)]
pub(super) enum TypePickerScope {
  HexDump,
  All,
}

#[derive(Clone)]
pub(super) struct TypePicker {
  root: gtk::Box,
  mode: gtk::DropDown,
  size: gtk::DropDown,
  signed: gtk::DropDown,
  int_sizes: gtk::StringList,
  float_sizes: gtk::StringList,
  text_sizes: gtk::StringList,
  pointer_sizes: gtk::StringList,
  scope: TypePickerScope,
  changing: Rc<Cell<bool>>,
  last_mode: Rc<Cell<u32>>,
  callbacks: Rc<RefCell<Vec<Rc<dyn Fn(ValueType)>>>>,
}

impl TypePicker {
  pub(super) fn new(scope: TypePickerScope, initial: ValueType) -> Self {
    let mut mode_labels = vec![Strings::DbgHexModeHex.get(), Strings::DbgHexModeInt.get(), Strings::DbgHexModeFloat.get()];
    if matches!(scope, TypePickerScope::All) {
      mode_labels.push(Strings::RaTypeText.get());
      mode_labels.push(Strings::RaTypePointer.get());
    }
    let mode_refs: Vec<&str> = mode_labels.iter().map(String::as_str).collect();
    let mode = gtk::DropDown::from_strings(&mode_refs);
    mode.set_size_request(70, -1);
    mode.set_margin_end(4);

    let int_items = [
      Strings::DbgHexSizeInt8.get(),
      Strings::DbgHexSizeInt16.get(),
      Strings::DbgHexSizeInt32.get(),
      Strings::DbgHexSizeInt64.get(),
      Strings::DbgHexSizeInt128.get(),
    ];
    let int_refs: Vec<&str> = int_items.iter().map(String::as_str).collect();
    let float_items = [Strings::DbgHexSizeF32.get(), Strings::DbgHexSizeF64.get()];
    let float_refs: Vec<&str> = float_items.iter().map(String::as_str).collect();
    let text_items: Vec<String> = black_box::ValueType::for_category(black_box::TypeCategory::String).iter().map(|vt| vt.menu_label().to_string()).collect();
    let text_refs: Vec<&str> = text_items.iter().map(String::as_str).collect();
    let pointer_item = ValueType::Pointer.menu_label();
    let int_sizes = gtk::StringList::new(&int_refs);
    let float_sizes = gtk::StringList::new(&float_refs);
    let text_sizes = gtk::StringList::new(&text_refs);
    let pointer_sizes = gtk::StringList::new(&[pointer_item]);
    let size = gtk::DropDown::builder().model(&int_sizes).selected(0).build();
    size.set_size_request(80, -1);

    let signed_items = [Strings::DbgSignedUnsigned.get(), Strings::DbgSignedSigned.get()];
    let signed_refs: Vec<&str> = signed_items.iter().map(String::as_str).collect();
    let signed = gtk::DropDown::from_strings(&signed_refs);
    signed.set_size_request(70, -1);
    signed.set_visible(false);

    let root = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    root.append(&mode);
    root.append(&size);
    root.append(&signed);

    let picker = Self {
      root,
      mode,
      size,
      signed,
      int_sizes,
      float_sizes,
      text_sizes,
      pointer_sizes,
      scope,
      changing: Rc::new(Cell::new(false)),
      last_mode: Rc::new(Cell::new(MODE_HEX)),
      callbacks: Rc::new(RefCell::new(Vec::new())),
    };
    picker.set_value_type(initial);
    picker.install_handlers();
    picker
  }

  pub(super) fn root(&self) -> &gtk::Box { &self.root }
  pub(super) fn mode_widget(&self) -> &gtk::DropDown { &self.mode }
  pub(super) fn size_widget(&self) -> &gtk::DropDown { &self.size }
  pub(super) fn signed_widget(&self) -> &gtk::DropDown { &self.signed }

  pub(super) fn mode_index(&self) -> u32 { self.mode.selected() }
  pub(super) fn size_index(&self) -> u32 { self.size.selected() }
  pub(super) fn signed(&self) -> bool { self.signed.selected() == 1 }

  pub(super) fn value_type(&self) -> ValueType {
    type_for(self.mode.selected(), self.size.selected(), self.signed())
  }

  pub(super) fn set_value_type(&self, vt: ValueType) {
    let mode = clamp_mode(self.scope, mode_for(vt));
    self.changing.set(true);
    self.mode.set_selected(mode);
    self.set_size_model(mode);
    self.size.set_selected(width_index(vt).min(max_width(mode)));
    self.signed.set_selected(if signed_for(vt) { 1 } else { 0 });
    self.signed.set_visible(mode == MODE_DEC);
    self.last_mode.set(mode);
    self.changing.set(false);
  }

  pub(super) fn connect_changed<F: Fn(ValueType) + 'static>(&self, f: F) {
    self.callbacks.borrow_mut().push(Rc::new(f));
  }

  fn install_handlers(&self) {
    let me = self.clone();
    self.mode.connect_selected_notify(move |_| {
      if me.changing.get() {
        return;
      }
      let old_mode = me.last_mode.get();
      let old_width = me.size.selected().min(max_width(old_mode));
      let old_signed = me.signed();
      let new_mode = me.mode.selected();
      let new_width = remap_width(old_mode, old_width, new_mode);
      me.changing.set(true);
      me.set_size_model(new_mode);
      me.size.set_selected(new_width);
      me.signed.set_selected(if new_mode == MODE_DEC && old_signed { 1 } else { 0 });
      me.signed.set_visible(new_mode == MODE_DEC);
      me.last_mode.set(new_mode);
      me.changing.set(false);
      me.emit();
    });

    let me = self.clone();
    self.size.connect_selected_notify(move |_| {
      if me.changing.get() {
        return;
      }
      me.emit();
    });

    let me = self.clone();
    self.signed.connect_selected_notify(move |_| {
      if me.changing.get() {
        return;
      }
      me.emit();
    });
  }

  fn emit(&self) {
    let vt = self.value_type();
    for cb in self.callbacks.borrow().iter() {
      cb(vt);
    }
  }

  fn set_size_model(&self, mode: u32) {
    let model = match mode {
      MODE_FLOAT => &self.float_sizes,
      MODE_TEXT => &self.text_sizes,
      MODE_POINTER => &self.pointer_sizes,
      _ => &self.int_sizes,
    };
    self.size.set_model(Some(model));
  }
}

fn clamp_mode(scope: TypePickerScope, mode: u32) -> u32 {
  if matches!(scope, TypePickerScope::HexDump) && mode > MODE_FLOAT {
    MODE_HEX
  } else {
    mode.min(MODE_POINTER)
  }
}

fn mode_for(vt: ValueType) -> u32 {
  match vt {
    ValueType::DecU8 | ValueType::DecU16 | ValueType::DecU32 | ValueType::DecU64 | ValueType::DecU128
    | ValueType::DecI8 | ValueType::DecI16 | ValueType::DecI32 | ValueType::DecI64 | ValueType::DecI128 => MODE_DEC,
    ValueType::Hex8 | ValueType::Hex16 | ValueType::Hex32 | ValueType::Hex64 | ValueType::Hex128 => MODE_HEX,
    ValueType::F32 | ValueType::F64 => MODE_FLOAT,
    ValueType::StrUtf8 | ValueType::StrUtf16 | ValueType::StrUtf16BE => MODE_TEXT,
    ValueType::Pointer => MODE_POINTER,
  }
}

fn signed_for(vt: ValueType) -> bool {
  matches!(
    vt,
    ValueType::DecI8 | ValueType::DecI16 | ValueType::DecI32 | ValueType::DecI64 | ValueType::DecI128
  )
}

fn width_index(vt: ValueType) -> u32 {
  match vt {
    ValueType::DecU8 | ValueType::DecI8 | ValueType::Hex8 => 0,
    ValueType::DecU16 | ValueType::DecI16 | ValueType::Hex16 => 1,
    ValueType::DecU32 | ValueType::DecI32 | ValueType::Hex32 => 2,
    ValueType::DecU64 | ValueType::DecI64 | ValueType::Hex64 => 3,
    ValueType::F32 => 0,
    ValueType::F64 => 1,
    ValueType::DecU128 | ValueType::DecI128 | ValueType::Hex128 => 4,
    ValueType::StrUtf8 => 0,
    ValueType::StrUtf16 => 1,
    ValueType::StrUtf16BE => 2,
    ValueType::Pointer => 0,
  }
}

fn max_width(mode: u32) -> u32 {
  match mode {
    MODE_FLOAT => 1,
    MODE_TEXT => 2,
    MODE_POINTER => 0,
    _ => 4,
  }
}

fn remap_width(old_mode: u32, old_width: u32, new_mode: u32) -> u32 {
  if matches!(old_mode, MODE_HEX | MODE_DEC) && matches!(new_mode, MODE_HEX | MODE_DEC) {
    return old_width.min(max_width(new_mode));
  }
  if old_mode == MODE_FLOAT && matches!(new_mode, MODE_HEX | MODE_DEC) {
    return if old_width == 0 { 2 } else { 3 };
  }
  if matches!(old_mode, MODE_HEX | MODE_DEC) && new_mode == MODE_FLOAT {
    return if old_width >= 3 { 1 } else { 0 };
  }
  0
}

fn type_for(mode: u32, width: u32, signed: bool) -> ValueType {
  let width = width.min(max_width(mode));
  match mode {
    MODE_HEX => match width {
      0 => ValueType::Hex8,
      1 => ValueType::Hex16,
      2 => ValueType::Hex32,
      3 => ValueType::Hex64,
      _ => ValueType::Hex128,
    },
    MODE_DEC => match (width, signed) {
      (0, false) => ValueType::DecU8,
      (0, true) => ValueType::DecI8,
      (1, false) => ValueType::DecU16,
      (1, true) => ValueType::DecI16,
      (2, false) => ValueType::DecU32,
      (2, true) => ValueType::DecI32,
      (3, false) => ValueType::DecU64,
      (3, true) => ValueType::DecI64,
      (_, false) => ValueType::DecU128,
      (_, true) => ValueType::DecI128,
    },
    MODE_FLOAT => if width == 0 { ValueType::F32 } else { ValueType::F64 },
    MODE_TEXT => match width {
      0 => ValueType::StrUtf8,
      1 => ValueType::StrUtf16,
      _ => ValueType::StrUtf16BE,
    },
    _ => ValueType::Pointer,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;

  #[test]
  fn picker_builds_both_scopes() {
    run_gtk(|| {
      let hex = TypePicker::new(TypePickerScope::HexDump, ValueType::Hex8);
      assert_eq!(hex.value_type(), ValueType::Hex8);
      assert_eq!(hex.mode_widget().model().map(|m| m.n_items()), Some(3));
      assert_eq!(hex.signed_widget().model().map(|m| m.n_items()), Some(2));
      let all = TypePicker::new(TypePickerScope::All, ValueType::DecU32);
      assert_eq!(all.value_type(), ValueType::DecU32);
      assert_eq!(all.mode_widget().model().map(|m| m.n_items()), Some(5));
      let picked = Rc::new(RefCell::new(None));
      {
        let picked = picked.clone();
        all.connect_changed(move |vt| *picked.borrow_mut() = Some(vt));
      }
      all.signed_widget().set_selected(1);
      assert_eq!(*picked.borrow(), Some(ValueType::DecI32));
      all.set_value_type(ValueType::Pointer);
      assert_eq!(all.value_type(), ValueType::Pointer);
    });
  }

  #[test]
  fn hex_dump_signed_dropdown_appears_in_decimal_mode() {
    run_gtk(|| {
      let hex = TypePicker::new(TypePickerScope::HexDump, ValueType::Hex8);
      assert!(!hex.signed_widget().is_visible());
      hex.mode_widget().set_selected(MODE_DEC);
      assert!(hex.signed_widget().is_visible());
      hex.size_widget().set_selected(3);
      assert_eq!(hex.value_type(), ValueType::DecU64);
      hex.signed_widget().set_selected(1);
      assert_eq!(hex.value_type(), ValueType::DecI64);
    });
  }

  #[test]
  fn picker_covers_every_value_type_without_a_flat_list() {
    for &vt in ValueType::all() {
      let mode = mode_for(vt);
      assert_eq!(type_for(mode, width_index(vt).min(max_width(mode)), signed_for(vt)), vt);
    }
  }

  #[test]
  fn mode_changes_preserve_width_where_possible() {
    assert_eq!(remap_width(MODE_HEX, 3, MODE_DEC), 3);
    assert_eq!(remap_width(MODE_FLOAT, 0, MODE_HEX), 2);
    assert_eq!(remap_width(MODE_DEC, 3, MODE_FLOAT), 1);
    assert_eq!(remap_width(MODE_TEXT, 2, MODE_HEX), 0);
  }

  #[test]
  fn hex_dump_scope_never_exposes_text_or_pointer_modes() {
    assert_eq!(clamp_mode(TypePickerScope::HexDump, mode_for(ValueType::StrUtf8)), MODE_HEX);
    assert_eq!(clamp_mode(TypePickerScope::HexDump, mode_for(ValueType::Pointer)), MODE_HEX);
  }
}
