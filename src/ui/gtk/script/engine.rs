use crate::AppState;
use crate::ui::gtk::{strings::Strings, wins::set::EditorSyntaxColors};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::{Cell, RefCell}, ops::Range, rc::Rc, sync::Arc};

static KEYWORDS: &[&str] = &[
  "let",
  "const",
  "if",
  "else",
  "while",
  "loop",
  "for",
  "in",
  "return",
  "true",
  "false",
  "fn",
  "print",
  "debug",
  "import",
  "export",
  "break",
  "continue",
  "throw",
  "catch",
  "try",
  "switch",
  "match",
  "type",
  "private",
  "static",
  "this",
  "parent",
  "super",
  "undefined",
  "default",
  "do",
  "new",
  "with",
  "and",
  "or",
  "not",
];

// Rhai builtins come from the script crate's `RHAI_FUNCTIONS`, which lives
// beside the registrations.  There is no local copy to fall out of date.

// ── CE / Assembly word lists ────────────────────────────────────────

static CE_MNEMONICS: &[&str] = &[
  // Data movement
  "mov", "movzx", "movsx", "movd", "movq", "movss", "movsd",
  "movaps", "movups", "movdqa", "movdqu", "movntdq", "movntps",
  "cmovb", "cmovae", "cmove", "cmovne", "cmovbe", "cmova",
  "cmovl", "cmovge", "cmovle", "cmovg",
  "xchg", "bswap", "xadd", "cmpxchg", "cmpxchg8b", "cmpxchg16b",
  // Push / pop / call / ret
  "push", "pop", "pushf", "popf", "pushad", "popad",
  "pushfd", "popfd", "pushfq", "popfq",
  "call", "ret", "retf", "iret", "iretd", "iretq", "int", "int3",
  "into", "syscall", "sysret", "sysenter", "sysexit",
  // Arithmetic
  "add", "sub", "mul", "imul", "div", "idiv", "inc", "dec",
  "adc", "sbb", "neg", "cmp", "test",
  // Logical / shift
  "and", "or", "xor", "not", "shl", "shr", "sar", "rol", "ror",
  "rcl", "rcr", "shld", "shrd",
  // Jumps / branches
  "jmp", "je", "jne", "jg", "jl", "jge", "jle",
  "ja", "jb", "jae", "jbe", "jz", "jnz", "jc", "jnc",
  "jo", "jno", "js", "jns", "jp", "jnp", "jpe", "jpo",
  "loop", "loope", "loopne", "loopnz", "loopz",
  "jecxz", "jrcxz",
  // String operations
  "rep", "repe", "repne", "repz", "repnz",
  "movsb", "movsw", "movsd", "movsq",
  "cmpsb", "cmpsw", "cmpsd", "cmpsq",
  "scasb", "scasw", "scasd", "scasq",
  "lodsb", "lodsw", "lodsd", "lodsq",
  "stosb", "stosw", "stosd", "stosq",
  "insb", "insw", "insd", "outsb", "outsw", "outsd",
  // Other
  "lea", "nop", "hlt", "pause", "ud2", "cpuid",
  "rdtsc", "rdtscp", "rdrand", "rdseed",
  "wrmsr", "rdmsr", "wrfsbase", "rdfsbase", "wrgsbase", "rdgsbase",
  "xgetbv", "xsetbv", "xsave", "xrstor",
  // SSE/AVX
  "cvtss2sd", "cvtsd2ss", "cvtsi2ss", "cvtsi2sd",
  "cvttss2si", "cvttsd2si", "cvtss2si", "cvtsd2si",
  "roundss", "roundsd", "sqrtss", "sqrtsd",
  "addss", "addsd", "subss", "subsd", "mulss", "mulsd", "divss", "divsd",
  "minss", "minsd", "maxss", "maxsd",
  "ucomiss", "ucomisd", "comiss", "comisd",
  "paddb", "paddw", "paddd", "paddq",
  "psubb", "psubw", "psubd", "psubq",
  "pand", "por", "pxor", "pandn",
  "pslldq", "psrldq",
  // FPU
  "fld", "fst", "fstp", "fild", "fist", "fistp",
  "fadd", "fsub", "fmul", "fdiv", "fchs", "fabs",
  "fcom", "fcomp", "fcompp", "ftst", "fxam",
  "fsqrt", "fsin", "fcos", "fptan", "fpatan",
  "fldz", "fld1", "fldpi", "fldl2t", "fldl2e", "fldlg2", "fldln2",
  "fincstp", "fdecstp", "ffree",
  // Lock prefix (treated as stand-alone mnemonic in CE scripts)
  "lock",
];

static CE_REGISTERS: &[&str] = &[
  // 32-bit GPR
  "eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi", "eip",
  // 64-bit GPR
  "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "rip",
  "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15",
  "r8d", "r9d", "r10d", "r11d", "r12d", "r13d", "r14d", "r15d",
  "r8w", "r9w", "r10w", "r11w", "r12w", "r13w", "r14w", "r15w",
  "r8b", "r9b", "r10b", "r11b", "r12b", "r13b", "r14b", "r15b",
  // 16-bit / 8-bit
  "ax", "cx", "dx", "bx", "sp", "bp", "si", "di",
  "al", "ah", "cl", "ch", "dl", "dh", "bl", "bh",
  "spl", "bpl", "sil", "dil",
  // Segment
  "cs", "ds", "es", "fs", "gs", "ss",
  // MMX
  "mm0", "mm1", "mm2", "mm3", "mm4", "mm5", "mm6", "mm7",
  // XMM / YMM / ZMM
  "xmm0", "xmm1", "xmm2", "xmm3", "xmm4", "xmm5", "xmm6", "xmm7",
  "xmm8", "xmm9", "xmm10", "xmm11", "xmm12", "xmm13", "xmm14", "xmm15",
  "ymm0", "ymm1", "ymm2", "ymm3", "ymm4", "ymm5", "ymm6", "ymm7",
  "ymm8", "ymm9", "ymm10", "ymm11", "ymm12", "ymm13", "ymm14", "ymm15",
  "zmm0", "zmm1", "zmm2", "zmm3", "zmm4", "zmm5", "zmm6", "zmm7",
  "zmm8", "zmm9", "zmm10", "zmm11", "zmm12", "zmm13", "zmm14", "zmm15",
  // FPU stack
  "st0", "st1", "st2", "st3", "st4", "st5", "st6", "st7",
  // Control / debug
  "cr0", "cr1", "cr2", "cr3", "cr4", "cr5", "cr6", "cr7", "cr8",
  "dr0", "dr1", "dr2", "dr3", "dr4", "dr5", "dr6", "dr7",
  // EFLAGS
  "eflags", "rflags",
];

static CE_DATA_DIRECTIVES: &[&str] = &["db", "dd", "dq", "dw", "dt"];
static CE_SIZE_DIRECTIVES: &[&str] = &["byte", "word", "dword", "qword", "tbyte", "ptr"];

fn is_word_char(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' }

pub(crate) fn setup_rhai_tags(table: &gtk::TextTagTable, colors: &EditorSyntaxColors) {
  let kw_tag = gtk::TextTag::new(Some("rhai_kw"));
  kw_tag.set_foreground(Some(&colors.keyword));
  table.add(&kw_tag);

  let builtin_tag = gtk::TextTag::new(Some("rhai_builtin"));
  builtin_tag.set_foreground(Some(&colors.builtin));
  table.add(&builtin_tag);

  let cmt_tag = gtk::TextTag::new(Some("rhai_cmt"));
  cmt_tag.set_foreground(Some(&colors.comment));
  table.add(&cmt_tag);

  let str_tag = gtk::TextTag::new(Some("rhai_str"));
  str_tag.set_foreground(Some(&colors.string));
  table.add(&str_tag);

  let num_tag = gtk::TextTag::new(Some("rhai_num"));
  num_tag.set_foreground(Some(&colors.number));
  table.add(&num_tag);
}

pub(crate) fn setup_rhai_highlighting(buffer: &gtk::TextBuffer, colors: &EditorSyntaxColors) {
  let table = buffer.tag_table();
  setup_rhai_tags(&table, colors);

  let guard = Rc::new(RefCell::new(false));
  let guard_c = guard.clone();
  buffer.connect_changed(move |buf| {
    if *guard_c.borrow() {
      return;
    }
    *guard_c.borrow_mut() = true;
    highlight_rhai(buf);
    *guard_c.borrow_mut() = false;
  });
}

pub(crate) fn highlight_rhai(buffer: &gtk::TextBuffer) {
  let start = buffer.start_iter();
  let end = buffer.end_iter();
  buffer.remove_all_tags(&start, &end);

  let text = buffer.text(&start, &end, false);
  let s = text.as_str();
  let len = s.len();
  let bytes = s.as_bytes();

  let kw_tag = buffer.tag_table().lookup("rhai_kw");
  let builtin_tag = buffer.tag_table().lookup("rhai_builtin");
  let cmt_tag = buffer.tag_table().lookup("rhai_cmt");
  let str_tag = buffer.tag_table().lookup("rhai_str");
  let num_tag = buffer.tag_table().lookup("rhai_num");

  let mut i: usize = 0;
  while i < len {
    let b = bytes[i];
    // whitespace
    if b.is_ascii_whitespace() {
      i += 1;
      continue;
    }

    // line comment //
    if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
      let tok_start = i;
      i += 2;
      while i < len && bytes[i] != b'\n' {
        i += 1;
      }
      if let Some(tag) = &cmt_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // block comment /* */
    if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
      let tok_start = i;
      i += 2;
      while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
        i += 1;
      }
      if i + 1 < len {
        i += 2;
      }
      if let Some(tag) = &cmt_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // double-quoted string "..."
    if b == b'"' {
      let tok_start = i;
      i += 1;
      while i < len && bytes[i] != b'"' {
        if bytes[i] == b'\\' && i + 1 < len {
          i += 2;
        } else {
          i += 1;
        }
      }
      if i < len {
        i += 1;
      }
      if let Some(tag) = &str_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // backtick string `...`
    if b == b'`' {
      let tok_start = i;
      i += 1;
      while i < len && bytes[i] != b'`' {
        if bytes[i] == b'\\' && i + 1 < len {
          i += 2;
        } else {
          i += 1;
        }
      }
      if i < len {
        i += 1;
      }
      if let Some(tag) = &str_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // hex number 0x...
    if b == b'0' && i + 1 < len && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
      let tok_start = i;
      i += 2;
      while i < len && bytes[i].is_ascii_hexdigit() {
        i += 1;
      }
      if let Some(tag) = &num_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // decimal number
    if b.is_ascii_digit() {
      let tok_start = i;
      while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        i += 1;
      }
      if let Some(tag) = &num_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // identifier / keyword / builtin
    if b.is_ascii_alphabetic() || b == b'_' {
      let tok_start = i;
      while i < len && is_word_char(bytes[i]) {
        i += 1;
      }
      let word = &s[tok_start..i];
      if KEYWORDS.contains(&word) {
        if let Some(tag) = &kw_tag {
          apply_tag(buffer, tag, tok_start, i);
        }
      } else if black_box::RHAI_FUNCTIONS.contains(&word) {
        if let Some(tag) = &builtin_tag {
          apply_tag(buffer, tag, tok_start, i);
        }
      }
      continue;
    }

    // skip single char
    i += 1;
  }
}

fn apply_tag(buffer: &gtk::TextBuffer, tag: &gtk::TextTag, start_byte: usize, end_byte: usize) {
  let ts = buffer.iter_at_offset(start_byte as i32);
  let te = buffer.iter_at_offset(end_byte as i32);
  buffer.apply_tag(tag, &ts, &te);
}

// ── BBS syntax highlighting ──────────────────────────────────────────

pub(crate) fn setup_bbs_tags(table: &gtk::TextTagTable, colors: &EditorSyntaxColors) {
  let kw = gtk::TextTag::new(Some("bbs_kw"));
  kw.set_foreground(Some(&colors.keyword));
  table.add(&kw);

  let builtin = gtk::TextTag::new(Some("bbs_builtin"));
  builtin.set_foreground(Some(&colors.builtin));
  table.add(&builtin);

  let ty = gtk::TextTag::new(Some("bbs_type"));
  ty.set_foreground(Some(&colors.type_));
  table.add(&ty);

  let cmt = gtk::TextTag::new(Some("bbs_cmt"));
  cmt.set_foreground(Some(&colors.comment));
  table.add(&cmt);

  let str_tag = gtk::TextTag::new(Some("bbs_str"));
  str_tag.set_foreground(Some(&colors.string));
  table.add(&str_tag);

  let num = gtk::TextTag::new(Some("bbs_num"));
  num.set_foreground(Some(&colors.number));
  table.add(&num);
}

pub(crate) fn highlight_bbs(buffer: &gtk::TextBuffer) {
  let start = buffer.start_iter();
  let end = buffer.end_iter();
  buffer.remove_all_tags(&start, &end);

  let text = buffer.text(&start, &end, false);
  let s = text.as_str();
  let len = s.len();
  let bytes = s.as_bytes();

  let kw_tag = buffer.tag_table().lookup("bbs_kw");
  let builtin_tag = buffer.tag_table().lookup("bbs_builtin");
  let type_tag = buffer.tag_table().lookup("bbs_type");
  let cmt_tag = buffer.tag_table().lookup("bbs_cmt");
  let str_tag = buffer.tag_table().lookup("bbs_str");
  let num_tag = buffer.tag_table().lookup("bbs_num");

  let mut i = 0;
  while i < len {
    let b = bytes[i];
    if b.is_ascii_whitespace() { i += 1; continue; }

    // line comment //
    if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
      let tok_start = i;
      i += 2;
      while i < len && bytes[i] != b'\n' { i += 1; }
      if let Some(tag) = &cmt_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // string "..."
    if b == b'"' {
      let tok_start = i;
      i += 1;
      while i < len && bytes[i] != b'"' {
        if bytes[i] == b'\\' && i + 1 < len { i += 2; } else { i += 1; }
      }
      if i < len { i += 1; }
      if let Some(tag) = &str_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // hex number
    if b == b'0' && i + 1 < len && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
      let tok_start = i;
      i += 2;
      while i < len && bytes[i].is_ascii_hexdigit() { i += 1; }
      if let Some(tag) = &num_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // decimal number
    if b.is_ascii_digit() {
      let tok_start = i;
      while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') { i += 1; }
      if let Some(tag) = &num_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // identifier
    if b.is_ascii_alphabetic() || b == b'_' {
      let tok_start = i;
      while i < len && is_word_char(bytes[i]) { i += 1; }
      let word = &s[tok_start..i];
      if black_box::BBS_KEYWORDS.contains(&word) {
        if let Some(tag) = &kw_tag { apply_tag(buffer, tag, tok_start, i); }
      } else if black_box::BBS_BUILTINS.contains(&word) {
        if let Some(tag) = &builtin_tag { apply_tag(buffer, tag, tok_start, i); }
      } else if black_box::BBS_TYPES.contains(&word) {
        if let Some(tag) = &type_tag { apply_tag(buffer, tag, tok_start, i); }
      }
      continue;
    }

    i += 1;
  }
}

// ── CE syntax highlighting ──────────────────────────────────────────

pub(crate) fn setup_ce_tags(table: &gtk::TextTagTable, colors: &EditorSyntaxColors) {
  let cmd = gtk::TextTag::new(Some("ce_cmd"));
  cmd.set_foreground(Some(&colors.keyword));
  table.add(&cmd);

  let section = gtk::TextTag::new(Some("ce_section"));
  section.set_foreground(Some(&colors.section));
  section.set_weight(700);
  table.add(&section);

  let directive = gtk::TextTag::new(Some("ce_directive"));
  directive.set_foreground(Some(&colors.directive));
  table.add(&directive);

  let builtin = gtk::TextTag::new(Some("ce_builtin"));
  builtin.set_foreground(Some(&colors.builtin));
  table.add(&builtin);

  let typ = gtk::TextTag::new(Some("ce_type"));
  typ.set_foreground(Some(&colors.type_));
  table.add(&typ);

  let cmt = gtk::TextTag::new(Some("ce_cmt"));
  cmt.set_foreground(Some(&colors.comment));
  table.add(&cmt);

  let str_tag = gtk::TextTag::new(Some("ce_str"));
  str_tag.set_foreground(Some(&colors.string));
  table.add(&str_tag);

  let num = gtk::TextTag::new(Some("ce_num"));
  num.set_foreground(Some(&colors.number));
  table.add(&num);
}

pub(crate) fn highlight_ce(buffer: &gtk::TextBuffer) {
  let start = buffer.start_iter();
  let end = buffer.end_iter();
  buffer.remove_all_tags(&start, &end);

  let text = buffer.text(&start, &end, false);
  let s = text.as_str();
  let len = s.len();
  let bytes = s.as_bytes();

  let cmd_tag = buffer.tag_table().lookup("ce_cmd");
  let section_tag = buffer.tag_table().lookup("ce_section");
  let directive_tag = buffer.tag_table().lookup("ce_directive");
  let builtin_tag = buffer.tag_table().lookup("ce_builtin");
  let type_tag = buffer.tag_table().lookup("ce_type");
  let cmt_tag = buffer.tag_table().lookup("ce_cmt");
  let str_tag = buffer.tag_table().lookup("ce_str");
  let num_tag = buffer.tag_table().lookup("ce_num");

  let mut i = 0;
  while i < len {
    let b = bytes[i];
    if b.is_ascii_whitespace() { i += 1; continue; }

    // line comment //
    if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
      let tok_start = i;
      i += 2;
      while i < len && bytes[i] != b'\n' { i += 1; }
      if let Some(tag) = &cmt_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // string "..."
    if b == b'"' {
      let tok_start = i;
      i += 1;
      while i < len && bytes[i] != b'"' {
        if bytes[i] == b'\\' && i + 1 < len { i += 2; } else { i += 1; }
      }
      if i < len { i += 1; }
      if let Some(tag) = &str_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // hex number 0x...
    if b == b'0' && i + 1 < len && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
      let tok_start = i;
      i += 2;
      while i < len && bytes[i].is_ascii_hexdigit() { i += 1; }
      if let Some(tag) = &num_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // decimal number
    if b.is_ascii_digit() {
      let tok_start = i;
      while i < len && bytes[i].is_ascii_digit() { i += 1; }
      if let Some(tag) = &num_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // section markers — only [ENABLE] / [DISABLE] (case-insensitive)
    if b == b'[' {
      let tok_start = i;
      i += 1;
      let content_start = i;
      while i < len && bytes[i] != b']' && bytes[i] != b'\n' { i += 1; }
      let content = s[content_start..i].trim();
      if i < len && bytes[i] == b']' { i += 1; }
      let upper = content.to_uppercase();
      if upper == "ENABLE" || upper == "DISABLE" {
        if let Some(tag) = &section_tag { apply_tag(buffer, tag, tok_start, i); }
      }
      // otherwise: no highlight for arbitrary [...] (memory references)
      continue;
    }

    // preprocessor directives {$...}
    if b == b'{' && i + 1 < len && bytes[i + 1] == b'$' {
      let tok_start = i;
      i += 2;
      while i < len && bytes[i] != b'}' && bytes[i] != b'\n' { i += 1; }
      if i < len && bytes[i] == b'}' { i += 1; }
      if let Some(tag) = &directive_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // block comment { ... } — multi-line
    if b == b'{' {
      let tok_start = i;
      i += 1;
      let mut depth = 1u32;
      while i < len && depth > 0 {
        if bytes[i] == b'{' { depth += 1; }
        else if bytes[i] == b'}' { depth -= 1; }
        i += 1;
      }
      if let Some(tag) = &cmt_tag { apply_tag(buffer, tag, tok_start, i); }
      continue;
    }

    // identifier / label / register / mnemonic / CE command / data directive
    if b.is_ascii_alphabetic() || b == b'_' {
      let tok_start = i;
      while i < len && is_word_char(bytes[i]) { i += 1; }
      let word = &s[tok_start..i];

      // Label: identifier followed by : (at word boundary)
      if i < len && bytes[i] == b':' {
        i += 1;
        if let Some(tag) = &type_tag { apply_tag(buffer, tag, tok_start, i); }
        continue;
      }

      let lower = word.to_lowercase();
      let lower_str = lower.as_str();

      // Register
      if CE_REGISTERS.contains(&lower_str) {
        if let Some(tag) = &builtin_tag { apply_tag(buffer, tag, tok_start, i); }
        continue;
      }

      // Mnemonic
      if CE_MNEMONICS.contains(&lower_str) {
        if let Some(tag) = &cmd_tag { apply_tag(buffer, tag, tok_start, i); }
        continue;
      }

      // CE command
      if black_box::CE_COMMANDS.contains(&lower_str) {
        if let Some(tag) = &cmd_tag { apply_tag(buffer, tag, tok_start, i); }
        continue;
      }

      // Data directive (db, dd, dq, dw, dt)
      if CE_DATA_DIRECTIVES.contains(&lower_str) {
        if let Some(tag) = &directive_tag { apply_tag(buffer, tag, tok_start, i); }
        continue;
      }

      // Size / pointer qualifier (byte, word, dword, qword, tbyte, ptr)
      if CE_SIZE_DIRECTIVES.contains(&lower_str) {
        if let Some(tag) = &directive_tag { apply_tag(buffer, tag, tok_start, i); }
        continue;
      }

      continue;
    }

    i += 1;
  }
}

// ── Lua (CE-faithful, lang == 3) ────────────────────────────────

static LUA_KEYWORDS: &[&str] = &[
  "and", "break", "do", "else", "elseif", "end", "false", "for", "function",
  "goto", "if", "in", "local", "nil", "not", "or", "repeat", "return",
  "then", "true", "until", "while",
];

// The Lua CE globals come from the `ce` crate's `LUA_FUNCTIONS`, which lives
// beside the registrations; `LUA_METHODS` covers the object-model methods.
// There is no local copy to fall out of date.

pub(crate) fn setup_lua_tags(table: &gtk::TextTagTable, colors: &EditorSyntaxColors) {
  let kw = gtk::TextTag::new(Some("lua_kw"));
  kw.set_foreground(Some(&colors.keyword));
  table.add(&kw);

  let cefunc = gtk::TextTag::new(Some("lua_cefunc"));
  cefunc.set_foreground(Some(&colors.builtin));
  table.add(&cefunc);

  let cmt = gtk::TextTag::new(Some("lua_cmt"));
  cmt.set_foreground(Some(&colors.comment));
  table.add(&cmt);

  let str_tag = gtk::TextTag::new(Some("lua_str"));
  str_tag.set_foreground(Some(&colors.string));
  table.add(&str_tag);

  let num = gtk::TextTag::new(Some("lua_num"));
  num.set_foreground(Some(&colors.number));
  table.add(&num);
}

pub(crate) fn highlight_lua(buffer: &gtk::TextBuffer) {
  let start = buffer.start_iter();
  let end = buffer.end_iter();
  buffer.remove_all_tags(&start, &end);

  let text = buffer.text(&start, &end, false);
  let s = text.as_str();
  let len = s.len();
  let bytes = s.as_bytes();

  let kw_tag = buffer.tag_table().lookup("lua_kw");
  let cefunc_tag = buffer.tag_table().lookup("lua_cefunc");
  let cmt_tag = buffer.tag_table().lookup("lua_cmt");
  let str_tag = buffer.tag_table().lookup("lua_str");
  let num_tag = buffer.tag_table().lookup("lua_num");

  let mut i: usize = 0;
  while i < len {
    let b = bytes[i];
    // whitespace
    if b.is_ascii_whitespace() {
      i += 1;
      continue;
    }

    // line comment --
    if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
      let tok_start = i;
      i += 2;
      // long comment --[[ ... ]]
      if i + 1 < len && bytes[i] == b'[' && bytes[i + 1] == b'[' {
        i += 2;
        while i + 1 < len && !(bytes[i] == b']' && bytes[i + 1] == b']') {
          i += 1;
        }
        if i + 1 < len {
          i += 2;
        }
      } else {
        while i < len && bytes[i] != b'\n' {
          i += 1;
        }
      }
      if let Some(tag) = &cmt_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // single/double quoted strings '...' "..."
    if b == b'"' || b == b'\'' {
      let tok_start = i;
      let quote = b;
      i += 1;
      while i < len && bytes[i] != quote {
        if bytes[i] == b'\\' && i + 1 < len {
          i += 2;
        } else {
          i += 1;
        }
      }
      if i < len {
        i += 1;
      }
      if let Some(tag) = &str_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // long string [[ ... ]]
    if b == b'[' && i + 1 < len && bytes[i + 1] == b'[' {
      let tok_start = i;
      i += 2;
      while i + 1 < len && !(bytes[i] == b']' && bytes[i + 1] == b']') {
        i += 1;
      }
      if i + 1 < len {
        i += 2;
      }
      if let Some(tag) = &str_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // hex number 0x...
    if b == b'0' && i + 1 < len && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
      let tok_start = i;
      i += 2;
      while i < len && bytes[i].is_ascii_hexdigit() {
        i += 1;
      }
      if let Some(tag) = &num_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // decimal number
    if b.is_ascii_digit() {
      let tok_start = i;
      while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        i += 1;
      }
      if let Some(tag) = &num_tag {
        apply_tag(buffer, tag, tok_start, i);
      }
      continue;
    }

    // identifier / keyword / CE global
    if b.is_ascii_alphabetic() || b == b'_' {
      let tok_start = i;
      while i < len && is_word_char(bytes[i]) {
        i += 1;
      }
      let word = &s[tok_start..i];
      if LUA_KEYWORDS.contains(&word) {
        if let Some(tag) = &kw_tag {
          apply_tag(buffer, tag, tok_start, i);
        }
      } else if black_box::LUA_FUNCTIONS.contains(&word) || black_box::LUA_METHODS.contains(&word) {
        if let Some(tag) = &cefunc_tag {
          apply_tag(buffer, tag, tok_start, i);
        }
      }
      continue;
    }

    // skip single char
    i += 1;
  }
}

pub(crate) fn lua_completions(prefix: &str) -> Vec<String> {
  let mut results = Vec::new();
  for kw in LUA_KEYWORDS {
    if kw.starts_with(prefix) {
      results.push(kw.to_string());
    }
  }
  for f in black_box::LUA_FUNCTIONS.iter().chain(black_box::LUA_METHODS.iter()) {
    if f.starts_with(prefix) && !results.contains(&f.to_string()) {
      results.push(f.to_string());
    }
  }
  results
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CssToken {
  Comment,
  Selector,
  Directive,
  Variable,
  Function,
  Keyword,
  Number,
  String,
}

static CSS_TAGS: &[(CssToken, &str)] = &[
  (CssToken::Comment, "css_cmt"),
  (CssToken::Selector, "css_selector"),
  (CssToken::Directive, "css_directive"),
  (CssToken::Variable, "css_var"),
  (CssToken::Function, "css_func"),
  (CssToken::Keyword, "css_keyword"),
  (CssToken::Number, "css_num"),
  (CssToken::String, "css_str"),
];

impl CssToken {
  fn tag_name(self) -> &'static str {
    match self {
      Self::Comment => "css_cmt",
      Self::Selector => "css_selector",
      Self::Directive => "css_directive",
      Self::Variable => "css_var",
      Self::Function => "css_func",
      Self::Keyword => "css_keyword",
      Self::Number => "css_num",
      Self::String => "css_str",
    }
  }

  fn color<'a>(self, colors: &'a EditorSyntaxColors) -> &'a str {
    match self {
      Self::Comment => &colors.comment,
      Self::Selector => &colors.section,
      Self::Directive => &colors.directive,
      Self::Variable => &colors.keyword,
      Self::Function => &colors.builtin,
      Self::Keyword => &colors.type_,
      Self::Number => &colors.number,
      Self::String => &colors.string,
    }
  }
}

#[derive(Clone, Copy)]
enum CssContext {
  Selector,
  Declaration,
}

fn is_css_word_char(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' || b == b'-' }

fn is_css_function(word: &str) -> bool {
  matches!(word, "var" | "color-mix" | "calc" | "rgb" | "rgba" | "hsl" | "hsla")
}

fn skip_css_comment(bytes: &[u8], i: &mut usize) -> bool {
  if *i + 1 >= bytes.len() || bytes[*i] != b'/' || bytes[*i + 1] != b'*' {
    return false;
  }
  *i += 2;
  while *i + 1 < bytes.len() && !(bytes[*i] == b'*' && bytes[*i + 1] == b'/') {
    *i += 1;
  }
  if *i + 1 < bytes.len() { *i += 2; } else { *i = bytes.len(); }
  true
}

fn trim_css_end(bytes: &[u8], start: usize, mut end: usize) -> usize {
  while end > start && bytes[end - 1].is_ascii_whitespace() { end -= 1; }
  end
}

fn css_tokens(text: &str) -> Vec<(CssToken, Range<usize>)> {
  let bytes = text.as_bytes();
  let len = bytes.len();
  let mut out = Vec::new();
  let mut i = 0;
  let mut context = CssContext::Selector;
  let mut contexts: Vec<CssContext> = Vec::new();
  let mut prelude_at_rule = false;

  while i < len {
    let b = bytes[i];
    let start = i;

    if skip_css_comment(bytes, &mut i) {
      out.push((CssToken::Comment, start..i));
      continue;
    }

    if b == b'"' || b == b'\'' {
      let quote = b;
      i += 1;
      while i < len {
        if bytes[i] == b'\\' && i + 1 < len { i += 2; continue; }
        if bytes[i] == quote { i += 1; break; }
        i += 1;
      }
      out.push((CssToken::String, start..i));
      continue;
    }

    if b == b'{' {
      contexts.push(context);
      context = if prelude_at_rule { CssContext::Selector } else { CssContext::Declaration };
      prelude_at_rule = false;
      i += 1;
      continue;
    }

    if b == b'}' {
      context = contexts.pop().unwrap_or(CssContext::Selector);
      prelude_at_rule = false;
      i += 1;
      continue;
    }

    if b == b';' {
      prelude_at_rule = false;
      i += 1;
      continue;
    }

    match context {
      CssContext::Selector => {
        if b == b'@' {
          i += 1;
          while i < len && is_css_word_char(bytes[i]) { i += 1; }
          while i < len && !matches!(bytes[i], b'{' | b'}' | b';') { i += 1; }
          let end = trim_css_end(bytes, start, i);
          out.push((CssToken::Directive, start..end));
          prelude_at_rule = true;
          continue;
        }

        if matches!(b, b':' | b'.' | b'#' | b'[' | b'*') || b.is_ascii_alphabetic() {
          while i < len && !matches!(bytes[i], b'{' | b'}' | b';') { i += 1; }
          let end = trim_css_end(bytes, start, i);
          out.push((CssToken::Selector, start..end));
          prelude_at_rule = false;
          continue;
        }
      }
      CssContext::Declaration => {
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
          i += 2;
          while i < len && is_css_word_char(bytes[i]) { i += 1; }
          out.push((CssToken::Variable, start..i));
          continue;
        }

        if b == b'#' {
          i += 1;
          while i < len && bytes[i].is_ascii_hexdigit() { i += 1; }
          out.push((CssToken::Number, start..i));
          continue;
        }

        if b == b'0' && i + 2 < len && matches!(bytes[i + 1], b'x' | b'X') && bytes[i + 2].is_ascii_hexdigit() {
          i += 2;
          while i < len && bytes[i].is_ascii_hexdigit() { i += 1; }
          out.push((CssToken::Number, start..i));
          continue;
        }

        if b.is_ascii_digit() || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
          i += 1;
          while i < len {
            let c = bytes[i];
            if c.is_ascii_digit() || matches!(c, b'.' | b'%' | b'e' | b'E') || ((c == b'+' || c == b'-') && matches!(bytes[i - 1], b'e' | b'E')) {
              i += 1;
            } else {
              break;
            }
          }
          out.push((CssToken::Number, start..i));
          continue;
        }

        if b.is_ascii_alphabetic() || b == b'_' || b == b'-' {
          while i < len && is_css_word_char(bytes[i]) { i += 1; }
          let word = &text[start..i];
          let token = if is_css_function(word) { CssToken::Function } else { CssToken::Keyword };
          out.push((token, start..i));
          continue;
        }
      }
    }

    i += 1;
  }

  out
}

pub(crate) fn setup_css_tags(table: &gtk::TextTagTable, colors: &EditorSyntaxColors) {
  for (token, name) in CSS_TAGS {
    let tag = gtk::TextTag::new(Some(name));
    tag.set_foreground(Some(token.color(colors)));
    table.add(&tag);
  }
}

pub(crate) fn setup_css_highlighting(buffer: &gtk::TextBuffer, colors: &EditorSyntaxColors) {
  let table = buffer.tag_table();
  setup_css_tags(&table, colors);

  let guard = Rc::new(RefCell::new(false));
  let guard_c = guard.clone();
  buffer.connect_changed(move |buf| {
    if *guard_c.borrow() { return; }
    *guard_c.borrow_mut() = true;
    highlight_css(buf);
    *guard_c.borrow_mut() = false;
  });
}

pub(crate) fn highlight_css(buffer: &gtk::TextBuffer) {
  let start = buffer.start_iter();
  let end = buffer.end_iter();
  let table = buffer.tag_table();
  for (_, name) in CSS_TAGS {
    if let Some(tag) = table.lookup(name) {
      buffer.remove_tag(&tag, &start, &end);
    }
  }

  let text = buffer.text(&start, &end, false);
  for (token, range) in css_tokens(&text) {
    if let Some(tag) = table.lookup(token.tag_name()) {
      apply_tag(buffer, &tag, range.start, range.end);
    }
  }
}

#[cfg(test)]
mod css_tests {
  use super::*;

  fn spans(text: &str) -> Vec<(CssToken, String)> {
    css_tokens(text).into_iter().map(|(token, range)| (token, text[range].to_string())).collect()
  }

  #[test]
  fn css_tokens_cover_theme_palette() {
    let css = "/* Muramasa theme: Test */\n:root {\n  --bg-main: #112233;\n  --danger: color-mix(in oklab, #445566, var(--fg-main) 25%);\n}\n@media (prefers-color-scheme: dark) {\n  :root {\n    --bg-main: #000;\n  }\n}\n";
    let got = spans(css);
    assert!(got.contains(&(CssToken::Comment, "/* Muramasa theme: Test */".into())));
    assert!(got.contains(&(CssToken::Selector, ":root".into())));
    assert!(got.contains(&(CssToken::Variable, "--bg-main".into())));
    assert!(got.contains(&(CssToken::Number, "#112233".into())));
    assert!(got.contains(&(CssToken::Function, "color-mix".into())));
    assert!(got.contains(&(CssToken::Keyword, "in".into())));
    assert!(got.contains(&(CssToken::Keyword, "oklab".into())));
    assert!(got.contains(&(CssToken::Function, "var".into())));
    assert!(got.contains(&(CssToken::Number, "25%".into())));
    assert!(got.contains(&(CssToken::Directive, "@media (prefers-color-scheme: dark)".into())));
  }

  #[test]
  fn css_tokens_keep_strings_and_comments_whole() {
    let got = spans("/* a */ :root { --x: \"a/*b\"; }");
    assert!(got.contains(&(CssToken::Comment, "/* a */".into())));
    assert!(got.contains(&(CssToken::String, "\"a/*b\"".into())));
    assert!(!got.iter().any(|(token, text)| *token == CssToken::Comment && text == "/*b\"; }"));
  }

  #[test]
  fn css_tokens_finish_unterminated_comments() {
    assert_eq!(spans("/* unfinished"), vec![(CssToken::Comment, "/* unfinished".into())]);
  }
}

/// Update the foreground colours of all editor syntax tags in an existing
/// tag table without recreating them.  Works for any language.
pub(crate) fn update_tag_colors(table: &gtk::TextTagTable, colors: &EditorSyntaxColors) {
  for (name, c) in [
    ("rhai_kw", &colors.keyword),
    ("rhai_builtin", &colors.builtin),
    ("rhai_cmt", &colors.comment),
    ("rhai_str", &colors.string),
    ("rhai_num", &colors.number),
    ("bbs_kw", &colors.keyword),
    ("bbs_builtin", &colors.builtin),
    ("bbs_type", &colors.type_),
    ("bbs_cmt", &colors.comment),
    ("bbs_str", &colors.string),
    ("bbs_num", &colors.number),
    ("ce_cmd", &colors.keyword),
    ("ce_section", &colors.section),
    ("ce_directive", &colors.directive),
    ("ce_builtin", &colors.builtin),
    ("ce_type", &colors.type_),
    ("ce_cmt", &colors.comment),
    ("ce_str", &colors.string),
    ("ce_num", &colors.number),
    ("lua_kw", &colors.keyword),
    ("lua_cefunc", &colors.builtin),
    ("lua_cmt", &colors.comment),
    ("lua_str", &colors.string),
    ("lua_num", &colors.number),
  ] {
    if let Some(tag) = table.lookup(name) {
      tag.set_foreground(Some(c));
    }
  }
  for (token, name) in CSS_TAGS {
    if let Some(tag) = table.lookup(name) {
      tag.set_foreground(Some(token.color(colors)));
    }
  }
}

pub(crate) fn rhai_completions(prefix: &str) -> Vec<String> {
  let mut results = Vec::new();
  for kw in KEYWORDS {
    if kw.starts_with(prefix) {
      results.push(kw.to_string());
    }
  }
  for bi in black_box::RHAI_FUNCTIONS {
    if bi.starts_with(prefix) && !results.contains(&bi.to_string()) {
      results.push(bi.to_string());
    }
  }
  results
}

pub fn script_eng(aps: Arc<RwLock<AppState>>, mwin: &gtk::ApplicationWindow) -> gtk::ApplicationWindow {
  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(false).resizable(true).title(&Strings::ScrTitle.get()).default_width(700).default_height(700).build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::ScriptEngine, &win);

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let notebook = gtk::Notebook::new();
  notebook.set_margin_all(consts.margin);
  win.set_child(Some(&notebook));

  // ── Script tab ──
  let grid = gtk::Grid::new();
  grid.set_row_spacing(consts.upad);
  grid.set_column_spacing(consts.upad);
  notebook.append_page(&grid, Some(&gtk::Label::new(Some(&Strings::ScrTabScript.get()))));

  // Output text view (read-only results)
  let output_buffer = gtk::TextBuffer::new(None);
  output_buffer.set_text(&Strings::ScrOutputInit.get());
  let output_view = gtk::TextView::with_buffer(&output_buffer);
  output_view.set_editable(false);
  output_view.set_wrap_mode(gtk::WrapMode::Word);
  output_view.set_monospace(true);
  output_view.add_css_class("ed-mono");
  let output_sw = gtk::ScrolledWindow::new();
  output_sw.set_vexpand(true);
  output_sw.set_hexpand(true);
  output_sw.set_child(Some(&output_view));
  grid.attach(&output_sw, 0, 0, 2, 1);

  // Input text view (script code)
  let placeholder = &Strings::ScrPhScript.get();
  let input_buffer = gtk::TextBuffer::new(None);
  input_buffer.set_text(placeholder);
  let es_colors = aps.read().set.editor_syntax_colors.clone();
  setup_rhai_highlighting(&input_buffer, &es_colors);

  // Live-refresh editor syntax colours via 1-second poll
  {
    let aps_c = aps.clone();
    let table = input_buffer.tag_table();
    let last = std::cell::RefCell::new(ron::to_string(&es_colors).unwrap_or_default());
    gtk::glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
      let cur = ron::to_string(&aps_c.read().set.editor_syntax_colors).unwrap_or_default();
      if cur != *last.borrow() {
        last.replace(cur);
        update_tag_colors(&table, &aps_c.read().set.editor_syntax_colors);
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  let input_view = gtk::TextView::with_buffer(&input_buffer);
  input_view.set_wrap_mode(gtk::WrapMode::Word);
  input_view.set_monospace(true);
  input_view.add_css_class("ed-mono");
  let placeholder_active = Cell::new(true);
  let focus_ctrl = gtk::EventControllerFocus::new();
  let input_view_c = input_view.clone();
  focus_ctrl.connect_enter(move |_| {
    if placeholder_active.get() {
      placeholder_active.set(false);
      input_view_c.buffer().set_text("");
    }
  });
  input_view.add_controller(focus_ctrl);
  let input_sw = gtk::ScrolledWindow::new();
  input_sw.set_vexpand(true);
  input_sw.set_hexpand(true);
  input_sw.set_min_content_height(150);
  input_sw.set_child(Some(&input_view));
  grid.attach(&input_sw, 0, 1, 2, 1);

  // Execute button
  {
    let aps_c = aps.clone();
    let output_buf = output_buffer.clone();
    let input_buf = input_buffer.clone();
    let btn = gtk::Button::with_label(&Strings::ScrBtnExecute.get());
    btn.add_css_class("suggested-action");
    header.pack_end(&btn);
    win.set_default_widget(Some(&btn));
    let placeholder_str = placeholder.to_string();
    // Owned, and taken before the handler: the handler is a 'static closure, so it
    // cannot hold a borrow of the 'mwin' parameter.
    let mwin_c = (*mwin).clone();
    btn.connect_clicked(move |_| {
      let script = input_buf.text(&input_buf.start_iter(), &input_buf.end_iter(), false).to_string();
      if script.trim().is_empty() || script == placeholder_str {
        return;
      }

      let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
      if pid <= 0 {
        output_buf.set_text(&Strings::ScrMsgNoProc.get());
        return;
      }

      // Same dispatcher as the scroll rows: shares the in-flight latch, and the
      // reply comes back over the idle bridge instead of blocking the GTK
      // thread with `recv()` for the length of the activation.
      let out_buf = output_buf.clone();
      crate::ui::gtk::scroll::dispatch_activation(
        None,
        &aps_c,
        mwin_c.clone(),
        || {},
        "Script console",
        script,
        2,
        0,
        true,
        false,
        move |out| out_buf.set_text(&out),
      );
    });

  }

  // ── Documentation tab ──
  {
    let docs_buffer = gtk::TextBuffer::new(None);
    docs_buffer.set_text(black_box::api_docs());
    let docs_view = gtk::TextView::with_buffer(&docs_buffer);
    docs_view.set_editable(false);
    docs_view.set_cursor_visible(false);
    docs_view.set_monospace(true);
    docs_view.add_css_class("ed-mono");
    docs_view.set_wrap_mode(gtk::WrapMode::Word);
    let docs_sw = gtk::ScrolledWindow::new();
    docs_sw.set_vexpand(true);
    docs_sw.set_hexpand(true);
    docs_sw.set_child(Some(&docs_view));
    notebook.append_page(&docs_sw, Some(&gtk::Label::new(Some(&Strings::ScrTabDocumentation.get()))));
  }

  win
}
