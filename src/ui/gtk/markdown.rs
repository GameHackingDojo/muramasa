use crate::ui::gtk::wins::set::EditorSyntaxColors;
use gtk4::{self as gtk, prelude::*};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style {
  Heading(u8),
  Emphasis,
  Strong,
  Strike,
  Link,
  Code,
  CodeBlock,
  Quote,
  Html,
  Marker,
  Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chrome {
  User,
  Assistant,
  Error,
  Tool,
  Muted,
  Divider,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fragment {
  pub(crate) text: String,
  pub(crate) styles: Vec<Style>,
}

#[derive(Clone, Copy)]
struct ListState {
  ordered: bool,
  next: u64,
}

fn active_styles(stack: &[(TagEnd, Option<Style>)]) -> Vec<Style> {
  stack.iter().filter_map(|(_, style)| *style).collect()
}

fn push(out: &mut Vec<Fragment>, text: impl Into<String>, styles: &[Style]) {
  let text = text.into();
  if !text.is_empty() {
    out.push(Fragment { text, styles: styles.to_vec() });
  }
}

fn ends_with_newline(out: &[Fragment]) -> bool {
  out.last().is_some_and(|fragment| fragment.text.ends_with('\n'))
}

fn newline(out: &mut Vec<Fragment>, styles: &[Style]) {
  if !ends_with_newline(out) {
    push(out, "\n", styles);
  }
}

fn block_gap(out: &mut Vec<Fragment>) {
  if out.is_empty() {
    return;
  }
  if !ends_with_newline(out) {
    push(out, "\n", &[]);
  }
  push(out, "\n", &[]);
}

fn heading_level(level: HeadingLevel) -> u8 {
  match level {
    HeadingLevel::H1 => 1,
    HeadingLevel::H2 => 2,
    HeadingLevel::H3 => 3,
    HeadingLevel::H4 => 4,
    HeadingLevel::H5 => 5,
    HeadingLevel::H6 => 6,
  }
}

fn tag_name(style: Style) -> String {
  match style {
    Style::Heading(level) => format!("markdown-heading-{level}"),
    Style::Emphasis => "markdown-emphasis".into(),
    Style::Strong => "markdown-strong".into(),
    Style::Strike => "markdown-strike".into(),
    Style::Link => "markdown-link".into(),
    Style::Code => "markdown-code".into(),
    Style::CodeBlock => "markdown-code-block".into(),
    Style::Quote => "markdown-quote".into(),
    Style::Html => "markdown-html".into(),
    Style::Marker => "markdown-marker".into(),
    Style::Rule => "markdown-rule".into(),
  }
}

fn set_fg(tag: &gtk::TextTag, colour: &str) {
  if !colour.trim().is_empty() {
    tag.set_foreground(Some(colour));
  }
}

fn set_code_background(tag: &gtk::TextTag, colour: &str) {
  if colour.trim().is_empty() {
    return;
  }
  if let Ok(mut rgba) = gtk::gdk::RGBA::parse(colour) {
    rgba.set_alpha(0.14);
    tag.set_background_rgba(Some(&rgba));
  }
}

fn configure_tag(tag: &gtk::TextTag, style: Style, colours: &EditorSyntaxColors) {
  match style {
    Style::Heading(level) => {
      set_fg(tag, &colours.keyword);
      tag.set_weight(700);
      tag.set_scale(match level {
        1 => 1.25,
        2 => 1.12,
        3 => 1.05,
        _ => 1.0,
      });
      tag.set_pixels_above_lines(8);
      tag.set_pixels_below_lines(5);
    }
    Style::Emphasis => tag.set_style(gtk::pango::Style::Italic),
    Style::Strong => tag.set_weight(700),
    Style::Strike => tag.set_strikethrough(true),
    Style::Link => {
      set_fg(tag, &colours.builtin);
      tag.set_underline(gtk::pango::Underline::Single);
    }
    Style::Code => {
      tag.set_family(Some("Monospace"));
      set_fg(tag, &colours.string);
      set_code_background(tag, &colours.string);
    }
    Style::CodeBlock => {
      tag.set_family(Some("Monospace"));
      set_fg(tag, &colours.string);
      set_code_background(tag, &colours.string);
      tag.set_left_margin(16);
      tag.set_pixels_above_lines(4);
      tag.set_pixels_below_lines(4);
    }
    Style::Quote => {
      set_fg(tag, &colours.comment);
      tag.set_style(gtk::pango::Style::Italic);
      tag.set_left_margin(16);
    }
    Style::Html => {
      tag.set_family(Some("Monospace"));
      set_fg(tag, &colours.comment);
    }
    Style::Marker => {
      set_fg(tag, &colours.number);
      tag.set_weight(700);
    }
    Style::Rule => set_fg(tag, &colours.comment),
  }
}

fn ensure_tag(table: &gtk::TextTagTable, style: Style, colours: &EditorSyntaxColors) -> gtk::TextTag {
  let name = tag_name(style);
  let tag = table.lookup(&name).unwrap_or_else(|| {
    let tag = gtk::TextTag::new(Some(&name));
    table.add(&tag);
    tag
  });
  configure_tag(&tag, style, colours);
  tag
}

fn chrome_name(chrome: Chrome) -> &'static str {
  match chrome {
    Chrome::User => "assistant-chrome-user",
    Chrome::Assistant => "assistant-chrome-assistant",
    Chrome::Error => "assistant-chrome-error",
    Chrome::Tool => "assistant-chrome-tool",
    Chrome::Muted => "assistant-chrome-muted",
    Chrome::Divider => "assistant-chrome-divider",
  }
}

fn configure_chrome(tag: &gtk::TextTag, chrome: Chrome, colours: &EditorSyntaxColors) {
  tag.set_weight(700);
  tag.set_pixels_above_lines(if matches!(chrome, Chrome::Divider | Chrome::Muted) { 4 } else { 12 });
  tag.set_pixels_below_lines(if matches!(chrome, Chrome::Divider | Chrome::Muted) { 4 } else { 5 });
  match chrome {
    Chrome::User => set_fg(tag, &colours.keyword),
    Chrome::Assistant => set_fg(tag, &colours.string),
    Chrome::Error => set_fg(tag, &colours.type_),
    Chrome::Tool => set_fg(tag, &colours.section),
    Chrome::Muted => {
      set_fg(tag, &colours.comment);
      tag.set_weight(400);
      tag.set_style(gtk::pango::Style::Italic);
    }
    Chrome::Divider => {
      set_fg(tag, &colours.comment);
      tag.set_weight(400);
    }
  }
}

fn ensure_chrome_tag(table: &gtk::TextTagTable, chrome: Chrome, colours: &EditorSyntaxColors) -> gtk::TextTag {
  let name = chrome_name(chrome);
  let tag = table.lookup(name).unwrap_or_else(|| {
    let tag = gtk::TextTag::new(Some(name));
    table.add(&tag);
    tag
  });
  configure_chrome(&tag, chrome, colours);
  tag
}

pub(crate) fn append_chrome(buffer: &gtk::TextBuffer, text: &str, chrome: Chrome, colours: &EditorSyntaxColors) {
  if buffer.char_count() > 0 && !buffer.end_iter().starts_line() {
    let mut end = buffer.end_iter();
    buffer.insert(&mut end, "\n");
  }
  let table = buffer.tag_table();
  let tag = ensure_chrome_tag(&table, chrome, colours);
  let mut iter = buffer.end_iter();
  let start_offset = iter.offset();
  buffer.insert(&mut iter, text);
  let end_offset = iter.offset();
  let start = buffer.iter_at_offset(start_offset);
  let end = buffer.iter_at_offset(end_offset);
  buffer.apply_tag(&tag, &start, &end);
}

pub(crate) fn render(markdown: &str) -> Vec<Fragment> {
  let mut out = Vec::new();
  let mut stack: Vec<(TagEnd, Option<Style>)> = Vec::new();
  let mut lists: Vec<ListState> = Vec::new();
  let mut after_block = false;

  let options = Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
  for event in Parser::new_ext(markdown, options) {
    match event {
      Event::Start(tag) => {
        let style = match &tag {
          Tag::Paragraph => {
            if after_block {
              block_gap(&mut out);
            } else if !out.is_empty() && !ends_with_newline(&out) {
              newline(&mut out, &[]);
            }
            after_block = false;
            None
          }
          Tag::Heading { level, .. } => {
            block_gap(&mut out);
            after_block = false;
            Some(Style::Heading(heading_level(*level)))
          }
          Tag::BlockQuote(_) => {
            block_gap(&mut out);
            after_block = false;
            Some(Style::Quote)
          }
          Tag::CodeBlock(_) => {
            block_gap(&mut out);
            after_block = false;
            Some(Style::CodeBlock)
          }
          Tag::HtmlBlock => {
            block_gap(&mut out);
            after_block = false;
            Some(Style::Html)
          }
          Tag::List(start) => {
            block_gap(&mut out);
            after_block = false;
            lists.push(ListState { ordered: start.is_some(), next: (*start).unwrap_or(1) });
            None
          }
          Tag::Item => {
            let depth = lists.len().saturating_sub(1);
            let marker = if lists.last().is_some_and(|list| list.ordered) {
              let number = lists.last().map(|list| list.next).unwrap_or(1);
              if let Some(list) = lists.last_mut() {
                list.next += 1;
              }
              format!("{number}. ")
            } else {
              "• ".to_string()
            };
            let mut marker_styles = active_styles(&stack);
            marker_styles.push(Style::Marker);
            push(&mut out, format!("{}{}", "  ".repeat(depth), marker), &marker_styles);
            None
          }
          Tag::Emphasis => Some(Style::Emphasis),
          Tag::Strong => Some(Style::Strong),
          Tag::Strikethrough => Some(Style::Strike),
          Tag::Superscript | Tag::Subscript => Some(Style::Emphasis),
          Tag::Link { .. } | Tag::Image { .. } => {
            if matches!(&tag, Tag::Image { .. }) {
              push(&mut out, "🖼 ", &active_styles(&stack));
            }
            Some(Style::Link)
          }
          Tag::FootnoteDefinition(_) => {
            block_gap(&mut out);
            after_block = false;
            Some(Style::Marker)
          }
          Tag::Table(_) => {
            block_gap(&mut out);
            after_block = false;
            None
          }
          Tag::TableRow => {
            newline(&mut out, &[]);
            None
          }
          Tag::TableCell => {
            push(&mut out, " | ", &active_styles(&stack));
            None
          }
          _ => None,
        };
        stack.push((tag.to_end(), style));
      }
      Event::End(end) => {
        let (ended, _) = stack.pop().expect("balanced markdown events");
        debug_assert_eq!(ended, end);
        match end {
          TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::BlockQuote(_) | TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::Item | TagEnd::FootnoteDefinition => {
            after_block = !matches!(end, TagEnd::Item);
            newline(&mut out, &[]);
          }
          TagEnd::List(_) => {
            lists.pop();
            after_block = true;
          }
          TagEnd::TableRow | TagEnd::Table => {
            after_block = true;
            newline(&mut out, &[]);
          }
          _ => {}
        }
      }
      Event::Text(text) => push(&mut out, text.to_string(), &active_styles(&stack)),
      Event::Code(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
        let mut styles = active_styles(&stack);
        styles.push(Style::Code);
        push(&mut out, text.to_string(), &styles);
      }
      Event::Html(text) | Event::InlineHtml(text) => {
        let mut styles = active_styles(&stack);
        styles.push(Style::Html);
        push(&mut out, text.to_string(), &styles);
      }
      Event::FootnoteReference(label) => {
        let mut styles = active_styles(&stack);
        styles.push(Style::Link);
        push(&mut out, format!("[^{}]", label.as_ref()), &styles);
      }
      Event::SoftBreak | Event::HardBreak => newline(&mut out, &active_styles(&stack)),
      Event::Rule => {
        block_gap(&mut out);
        let mut styles = active_styles(&stack);
        styles.push(Style::Rule);
        push(&mut out, "─".repeat(40), &styles);
        newline(&mut out, &[]);
      }
      Event::TaskListMarker(checked) => {
        let mut styles = active_styles(&stack);
        styles.push(Style::Marker);
        push(&mut out, if checked { "[x] " } else { "[ ] " }, &styles);
      }
    }
  }

  out
}

pub(crate) fn plain(fragments: &[Fragment]) -> String {
  fragments.iter().map(|fragment| fragment.text.as_str()).collect()
}

fn insert_fragments(buffer: &gtk::TextBuffer, fragments: &[Fragment], colours: &EditorSyntaxColors) {
  let table = buffer.tag_table();
  let mut offset = buffer.end_iter().offset();
  for fragment in fragments {
    let mut insert_at = buffer.iter_at_offset(offset);
    buffer.insert(&mut insert_at, &fragment.text);
    let end_offset = insert_at.offset();
    let start = buffer.iter_at_offset(offset);
    let end = buffer.iter_at_offset(end_offset);
    for style in &fragment.styles {
      let tag = ensure_tag(&table, *style, colours);
      buffer.apply_tag(&tag, &start, &end);
    }
    offset = end_offset;
  }
}

pub(crate) fn set(buffer: &gtk::TextBuffer, markdown: &str, colours: &EditorSyntaxColors) {
  buffer.set_text("");
  insert_fragments(buffer, &render(markdown), colours);
}

pub(crate) fn append(buffer: &gtk::TextBuffer, markdown: &str, colours: &EditorSyntaxColors) {
  if buffer.char_count() > 0 {
    let mut end = buffer.end_iter();
    if !end.starts_line() {
      buffer.insert(&mut end, "\n");
    }
  }
  insert_fragments(buffer, &render(markdown), colours);
}

#[cfg(test)]
mod tests {
  use super::*;

  fn text(fragments: &[Fragment]) -> String {
    plain(fragments)
  }

  fn has_style(fragments: &[Fragment], needle: &str, style: Style) -> bool {
    fragments.iter().any(|fragment| fragment.text == needle && fragment.styles.contains(&style))
  }

  fn tag_names(buffer: &gtk::TextBuffer, offset: i32) -> Vec<String> {
    buffer
      .iter_at_offset(offset)
      .tags()
      .iter()
      .filter_map(|tag| tag.name().map(|name| name.to_string()))
      .collect()
  }

  #[test]
  fn set_applies_tags_to_the_text_buffer() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let buffer = gtk::TextBuffer::new(None);
      set(&buffer, "# Title\n\nA **bold** and `code`.", &EditorSyntaxColors::default());
      let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
      assert_eq!(text, "Title\n\nA bold and code.\n");
      assert!(tag_names(&buffer, 0).contains(&"markdown-heading-1".to_string()));
      assert!(tag_names(&buffer, 9).contains(&"markdown-strong".to_string()));
      assert!(tag_names(&buffer, 18).contains(&"markdown-code".to_string()));
    });
  }

  #[test]
  fn chrome_labels_get_their_own_tags() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let buffer = gtk::TextBuffer::new(None);
      set(&buffer, "# Title", &EditorSyntaxColors::default());
      append_chrome(&buffer, "YOU", Chrome::User, &EditorSyntaxColors::default());
      let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
      assert_eq!(text, "Title\nYOU");
      assert!(tag_names(&buffer, 7).contains(&"assistant-chrome-user".to_string()));
    });
  }

  #[test]
  fn renders_inline_markdown() {
    let fragments = render("A **bold** and *italic* `code` [link](https://example.com).");
    assert_eq!(text(&fragments), "A bold and italic code link.\n");
    assert!(has_style(&fragments, "bold", Style::Strong));
    assert!(has_style(&fragments, "italic", Style::Emphasis));
    assert!(has_style(&fragments, "code", Style::Code));
    assert!(has_style(&fragments, "link", Style::Link));
  }

  #[test]
  fn renders_headings_and_code_blocks() {
    let fragments = render("# Title\n\n```rust\nlet x = 1;\n```");
    assert_eq!(text(&fragments), "Title\n\nlet x = 1;\n");
    assert!(has_style(&fragments, "Title", Style::Heading(1)));
    assert!(fragments.iter().any(|fragment| fragment.text.contains("let x") && fragment.styles.contains(&Style::CodeBlock)));
  }

  #[test]
  fn renders_ordered_and_unordered_lists() {
    let unordered = render("- one\n- two");
    assert_eq!(text(&unordered), "• one\n• two\n");
    assert!(has_style(&unordered, "• ", Style::Marker));

    let ordered = render("3. three\n4. four");
    assert_eq!(text(&ordered), "3. three\n4. four\n");
    assert!(has_style(&ordered, "3. ", Style::Marker));
  }

  #[test]
  fn renders_quotes_and_hard_breaks() {
    let fragments = render("> quoted\\\n> line");
    assert_eq!(text(&fragments), "quoted\nline\n");
    assert!(fragments.iter().any(|fragment| fragment.text.contains("quoted") && fragment.styles.contains(&Style::Quote)));
  }

  #[test]
  fn renders_tables_strike_and_task_lists() {
    let fragments = render("| a | b |\n| - | - |\n| ~~x~~ | y |\n\n- [x] done\n- [ ] next");
    let rendered = text(&fragments);
    assert!(rendered.contains(" | a | b"));
    assert!(rendered.contains("[x] done"));
    assert!(has_style(&fragments, "x", Style::Strike));
    assert!(has_style(&fragments, "[x] ", Style::Marker));
  }

  #[test]
  fn rendered_text_consumes_markdown_markers() {
    let rendered = text(&render("# Title\n\nA **bold** `code`.\n"));
    assert_eq!(rendered, "Title\n\nA bold code.\n");
    assert!(!rendered.contains('#'));
    assert!(!rendered.contains('*'));
    assert!(!rendered.contains('`'));
  }
}
