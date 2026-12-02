use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::wins::set::SyntaxColors;
use black_box::FormatterTextKind;
use black_box::ProcessStatus;
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;

// pub(super) fn parse_u64(s: &str) -> Option<u64> {
//   let s = s.trim();
//   if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) { u64::from_str_radix(hex, 16).ok() } else { s.parse::<u64>().ok() }
// }

pub(super) fn ranges_contains(ranges: &[(u64, u64)], addr: u64) -> bool {
  ranges.iter().any(|&(a, b)| a <= addr && addr <= b)
}

/// Toggle a single address in a sorted, non-overlapping range list.
/// Removes it (splitting ranges if needed) or inserts it, merging adjacent ranges.
pub(super) fn toggle_range(ranges: &mut Vec<(u64, u64)>, addr: u64) {
  if let Some(pos) = ranges.iter().position(|&(a, b)| a <= addr && addr <= b) {
    let (a, b) = ranges[pos];
    if a == addr && b == addr {
      ranges.remove(pos);
    } else if a == addr {
      ranges[pos] = (addr + 1, b);
    } else if b == addr {
      ranges[pos] = (a, addr - 1);
    } else {
      ranges[pos] = (a, addr - 1);
      ranges.insert(pos + 1, (addr + 1, b));
    }
  } else {
    ranges.push((addr, addr));
    ranges.sort_by_key(|&(a, _)| a);
    let mut i = 0;
    while i + 1 < ranges.len() {
      if ranges[i].1 + 1 >= ranges[i + 1].0 {
        ranges[i].1 = ranges[i + 1].1.max(ranges[i].1);
        ranges.remove(i + 1);
      } else {
        i += 1;
      }
    }
  }
}

pub(super) fn addr_from_row(s: &str) -> Option<u64> {
  let s = s.trim();
  if let Some(rest) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
    let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    u64::from_str_radix(&hex, 16).ok()
  } else {
    let hex: String = s.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() >= 2 && hex.len() <= 16 {
      u64::from_str_radix(&hex, 16).ok()
    } else {
      None
    }
  }
}

pub(super) fn strip_markup(s: &str) -> String {
  let chars: Vec<char> = s.chars().collect();
  let mut out = String::with_capacity(s.len());
  let mut i = 0;
  while i < chars.len() {
    match chars[i] {
      '<' => {
        while i < chars.len() && chars[i] != '>' {
          i += 1;
        }
        i += 1;
      }
      '&' => {
        let rest: String = chars[i + 1..chars.len().min(i + 6)].iter().collect();
        let entity = [
          ("quot;", '"'),
          ("apos;", '\''),
          ("amp;", '&'),
          ("gt;", '>'),
          ("lt;", '<'),
        ]
        .into_iter()
        .find(|(name, _)| rest.starts_with(name));
        if let Some((name, decoded)) = entity {
          out.push(decoded);
          i += 1 + name.len();
        } else {
          out.push('&');
          i += 1;
        }
      }
      c => {
        out.push(c);
        i += 1;
      }
    }
  }
  out
}

pub(super) fn pango_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

pub(super) fn token_color(kind: FormatterTextKind, cols: &SyntaxColors) -> String {
  use FormatterTextKind as K;
  match kind {
    K::Mnemonic | K::Prefix | K::Keyword => cols.mnemonic.clone(),
    K::Register => cols.register.clone(),
    K::Number => cols.number.clone(),
    K::Directive | K::Decorator | K::SelectorValue => cols.directive.clone(),
    K::LabelAddress | K::FunctionAddress | K::Label | K::Function => cols.label.clone(),
    _ => cols.default_text.clone(),
  }
}

pub(super) fn color_span(text: &str, color: &str) -> String { format!("<span foreground=\"{}\">{}</span>", color, pango_escape(text)) }
pub(super) fn addr_color(s: &str, cols: &SyntaxColors) -> String { color_span(s, &cols.address) }

pub(super) fn mk_mono(s: &str) -> gtk::Label {
  let l = gtk::Label::new(Some(s));
  l.add_css_class("dbg-mono");
  l
}

pub(super) fn addr_from_widget(child: Option<gtk::Widget>) -> Option<u64> {
  let c = child?;
  let lbl = if let Ok(l) = c.clone().downcast::<gtk::Label>() { l } else { c.downcast::<gtk::Box>().ok()?.first_child()?.downcast::<gtk::Label>().ok()? };
  addr_from_row(&lbl.text())
}

pub(super) fn icon_cmd_btn(icon: &str, label: &str) -> gtk::Button {
  let btn = gtk::Button::from_icon_name(icon);
  btn.set_tooltip_text(Some(label));
  btn.update_property(&[gtk::accessible::Property::Label(label)]);
  btn
}

pub(super) fn set_run_pause_icon(btn: &gtk::Button, status: ProcessStatus) {
  let (icon, label) = match status {
    ProcessStatus::Running => ("media-playback-pause-symbolic", Strings::DbgStatusPause.get()),
    ProcessStatus::Paused | ProcessStatus::Dead => ("media-playback-start-symbolic", Strings::DbgStatusRun.get()),
  };
  btn.set_icon_name(icon);
  btn.set_tooltip_text(Some(&label));
  btn.update_property(&[gtk::accessible::Property::Label(&label)]);
}

pub(super) fn find_row_text(row: &gtk::ListBoxRow) -> String {
  let Some(child) = row.child() else { return String::new() };
  if let Some(lbl) = child.downcast_ref::<gtk::Label>() {
    lbl.text().to_string()
  } else if let Some(box_) = child.downcast_ref::<gtk::Box>() {
    box_.first_child().and_then(|c| c.downcast::<gtk::Label>().ok()).map(|l| l.text().to_string()).unwrap_or_default()
  } else {
    String::new()
  }
}

#[cfg(test)]
mod tests {
  use super::strip_markup;

  #[test]
  fn strip_markup_unescapes_gutter_arrowheads() {
    assert_eq!(strip_markup("<span foreground=\"#fff\">└──────&gt; call</span>"), "└──────> call");
  }

  #[test]
  fn strip_markup_keeps_plain_ampersands() {
    assert_eq!(strip_markup("a & b &amp; c"), "a & b & c");
  }
}

