use super::*;

fn texts(doc: &Document) -> Vec<String> {
    doc.blocks().iter().map(|b| b.plain_text()).collect()
}

fn type_str(doc: &mut Document, s: &str) {
    for ch in s.chars() {
        doc.insert_char(ch);
    }
}

#[test]
fn typing_and_unicode_backspace() {
    let mut doc = Document::new();
    doc.insert_char('h');
    doc.insert_char('é');
    doc.insert_char('🙂');
    assert_eq!(texts(&doc), ["hé🙂"]);
    assert_eq!(doc.cursor().byte_offset, "hé🙂".len());
    doc.backspace();
    assert_eq!(texts(&doc), ["hé"]);
    doc.move_left(false);
    assert_eq!(doc.cursor().byte_offset, "h".len());
    doc.backspace();
    assert_eq!(texts(&doc), ["é"]);
}

#[test]
fn split_and_merge() {
    let mut doc = Document::new();
    type_str(&mut doc, "hello");
    doc.move_left(false);
    doc.move_left(false);
    doc.split_block();
    assert_eq!(texts(&doc), ["hel", "lo"]);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 1,
            column: None,
            byte_offset: 0
        }
    );
    doc.backspace();
    assert_eq!(texts(&doc), ["hello"]);
    assert_eq!(doc.cursor().byte_offset, 3);
}

#[test]
fn delete_forward_merges_blocks() {
    let mut doc = Document::new();
    type_str(&mut doc, "ab");
    doc.split_block();
    type_str(&mut doc, "cd");
    doc.set_cursor(0, 2);
    doc.delete_forward();
    assert_eq!(texts(&doc), ["abcd"]);
    doc.set_cursor(0, 4);
    doc.delete_forward();
    assert_eq!(texts(&doc), ["abcd"]);
}

#[test]
fn home_end_and_word_motion() {
    let mut doc = Document::new();
    type_str(&mut doc, "foo  bar baz");
    doc.move_home(false);
    assert_eq!(doc.cursor().byte_offset, 0);
    doc.move_word_right(false);
    assert_eq!(doc.cursor().byte_offset, 3);
    doc.move_word_right(false);
    assert_eq!(doc.cursor().byte_offset, 8);
    doc.move_end(false);
    assert_eq!(doc.cursor().byte_offset, 12);
    doc.move_word_left(false);
    assert_eq!(doc.cursor().byte_offset, 9);
    doc.delete_word_left();
    assert_eq!(texts(&doc), ["foo  baz"]);
    assert_eq!(doc.cursor().byte_offset, 5);
    doc.delete_word_right();
    assert_eq!(texts(&doc), ["foo  "]);
}

#[test]
fn selection_extend_replace_and_text() {
    let mut doc = Document::new();
    type_str(&mut doc, "abcd");
    doc.split_block();
    type_str(&mut doc, "efgh");
    doc.set_cursor(0, 2);
    doc.move_down(true);
    doc.move_right(true);
    assert!(doc.has_selection());
    assert_eq!(doc.selected_text(), "cd\nefg");
    doc.insert_char('X');
    assert_eq!(texts(&doc), ["abXh"]);
    assert!(!doc.has_selection());
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 0,
            column: None,
            byte_offset: 3
        }
    );
}

#[test]
fn select_word_and_select_all() {
    let mut doc = Document::new();
    type_str(&mut doc, "hello world");
    doc.set_cursor(0, 2);
    doc.select_word_at_cursor();
    assert_eq!(doc.selected_text(), "hello");
    doc.select_all();
    assert_eq!(doc.selected_text(), "hello world");
    assert!(doc.delete_selection());
    assert_eq!(texts(&doc), [""]);
}

#[test]
fn set_cursor_clamps_to_boundary() {
    let mut doc = Document::new();
    doc.insert_char('é');
    doc.set_cursor(99, 99);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 0,
            column: None,
            byte_offset: 2
        }
    );
    doc.set_cursor(0, 1);
    assert_eq!(doc.cursor().byte_offset, 0);
}

#[test]
fn undo_groups_typing_and_deleting() {
    let mut doc = Document::new();
    type_str(&mut doc, "abc");
    assert!(doc.undo());
    assert_eq!(texts(&doc), [""]);
    assert!(doc.redo());
    assert_eq!(texts(&doc), ["abc"]);

    // Consecutive backspaces coalesce into one undo step.
    doc.backspace();
    doc.backspace();
    assert_eq!(texts(&doc), ["a"]);
    assert!(doc.undo());
    assert_eq!(texts(&doc), ["abc"]);
    // The typing run is still its own step underneath.
    assert!(doc.undo());
    assert_eq!(texts(&doc), [""]);
}

#[test]
fn undo_history_is_capped() {
    let mut doc = Document::new();
    for _ in 0..300 {
        doc.press_enter();
    }
    let mut undone = 0;
    while doc.undo() {
        undone += 1;
    }
    assert!(undone <= 200, "expected cap, got {undone}");
    assert!(undone > 100);
}

#[test]
fn undo_byte_cap_counts_table_cells() {
    // Regression: snapshot byte accounting ignored table cell
    // contents (table blocks have empty `content`), so a
    // megabyte-table document retained 200 full snapshots while
    // reporting ~96 bytes each. The byte cap must now engage
    // well below the 200-step cap.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "x")]);
    assert!(doc.set_block_kind_at(&Cursor::new(0, 0), BlockKind::Table));
    doc.blocks[0].table.as_mut().unwrap().rows[0][0] =
        vec![InlineSpan::new("y".repeat(1024 * 1024))];
    for _ in 0..250 {
        doc.press_enter();
    }
    let mut undone = 0;
    while doc.undo() {
        undone += 1;
    }
    assert!(undone < 100, "byte cap should engage, got {undone}");
    assert!(undone > 10, "expected some undo history, got {undone}");
}

#[test]
fn undo_split_and_paste_multiline() {
    let mut doc = Document::new();
    type_str(&mut doc, "ab");
    doc.set_cursor(0, 1);
    doc.insert_text("x\ny");
    assert_eq!(texts(&doc), ["ax", "yb"]);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 1,
            column: None,
            byte_offset: 1
        }
    );
    assert!(doc.undo());
    assert_eq!(texts(&doc), ["ab"]);
    assert!(doc.redo());
    assert_eq!(texts(&doc), ["ax", "yb"]);
}

#[test]
fn movement_does_not_break_redo_but_edit_does() {
    let mut doc = Document::new();
    type_str(&mut doc, "ab");
    doc.split_block();
    assert!(doc.undo());
    assert_eq!(texts(&doc), ["ab"]);
    doc.move_left(false);
    assert!(doc.redo());
    assert_eq!(texts(&doc), ["ab", ""]);
}

#[test]
fn markdown_shortcuts_convert_blocks() {
    let mut doc = Document::new();
    type_str(&mut doc, "# Title");
    assert_eq!(doc.blocks()[0].kind, BlockKind::Heading1);
    assert_eq!(texts(&doc), ["Title"]);

    let mut doc = Document::new();
    type_str(&mut doc, "- [ ] buy milk");
    assert_eq!(doc.blocks()[0].kind, BlockKind::Todo);
    assert!(!doc.blocks()[0].checked);
    doc.toggle_checked(&Cursor::new(0, 0));
    assert!(doc.blocks()[0].checked);

    let mut doc = Document::new();
    type_str(&mut doc, "---");
    assert_eq!(doc.blocks()[0].kind, BlockKind::Divider);
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);

    let mut doc = Document::new();
    type_str(&mut doc, "```");
    assert_eq!(doc.blocks()[0].kind, BlockKind::Code);
}

#[test]
fn enter_semantics_by_kind() {
    // Heading -> paragraph below.
    let mut doc = Document::new();
    type_str(&mut doc, "# Head");
    doc.press_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);

    // Bullet -> bullet; empty bullet -> paragraph.
    let mut doc = Document::new();
    type_str(&mut doc, "- one");
    doc.press_enter();
    assert_eq!(doc.blocks()[1].kind, BlockKind::BulletList);
    doc.press_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);

    // Todo -> new unchecked todo.
    let mut doc = Document::new();
    type_str(&mut doc, "- [ ] task");
    doc.toggle_checked(&Cursor::new(0, 0));
    doc.press_enter();
    assert_eq!(doc.blocks()[1].kind, BlockKind::Todo);
    assert!(!doc.blocks()[1].checked);

    // Code: Shift+Enter inserts a newline inside the same block;
    // plain Enter at the end exits to a paragraph below.
    let mut doc = Document::new();
    type_str(&mut doc, "```");
    type_str(&mut doc, "ab");
    doc.press_shift_enter();
    type_str(&mut doc, "c");
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(texts(&doc), ["ab\nc"]);
    doc.press_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(doc.cursor().block_index, 1);
}

#[test]
fn backspace_at_start_converts_kind_first() {
    // Even at the very start of the document, Backspace converts a
    // heading to a paragraph instead of doing nothing.
    let mut doc = Document::new();
    type_str(&mut doc, "# Head");
    doc.set_cursor(0, 0);
    doc.backspace();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(texts(&doc), ["Head"]);

    // In a later block it converts instead of merging with the previous.
    let mut doc = Document::new();
    type_str(&mut doc, "para");
    doc.press_enter();
    type_str(&mut doc, "# Head");
    doc.set_cursor(1, 0);
    doc.backspace();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(texts(&doc), ["para", "Head"]);
}

#[test]
fn tab_indents_or_inserts_spaces() {
    let mut doc = Document::new();
    doc.press_tab(); // at block start -> indent
    assert_eq!(doc.blocks()[0].level, 1);
    assert_eq!(texts(&doc), [""]);

    let mut doc = Document::new();
    type_str(&mut doc, "- item");
    doc.press_tab(); // list item mid-text -> indent
    assert_eq!(doc.blocks()[0].level, 1);
    assert_eq!(texts(&doc), ["item"]);
    doc.outdent();
    assert_eq!(doc.blocks()[0].level, 0);

    let mut doc = Document::new();
    type_str(&mut doc, "ab");
    doc.press_tab(); // paragraph mid-text -> spaces
    assert_eq!(texts(&doc), ["ab  "]); // tab stop: pads to column 4
    assert_eq!(doc.blocks()[0].level, 0);
}

#[test]
fn inline_markdown_transforms() {
    let mut doc = Document::new();
    type_str(&mut doc, "**bold**");
    assert_eq!(texts(&doc), ["bold"]);
    assert_eq!(doc.blocks()[0].content.len(), 1);
    assert!(doc.blocks()[0].content[0].bold);

    let mut doc = Document::new();
    type_str(&mut doc, "a ==hi== b");
    assert_eq!(texts(&doc), ["a hi b"]);
    // ("hi" is highlighted; the following space/`b` inherit the
    // highlight because typing continues the marks at the caret.)
    let span = doc.blocks()[0]
        .content
        .iter()
        .find(|s| s.text.contains("hi"))
        .unwrap();
    assert_eq!(span.highlight, Some(NamedColor::Yellow));

    let mut doc = Document::new();
    type_str(&mut doc, "[red]{color=red}");
    assert_eq!(texts(&doc), ["red"]);
    assert_eq!(doc.blocks()[0].content[0].color, Some(NamedColor::Red));
}

#[test]
fn parse_inline_markdown_nested_and_link() {
    let spans = parse_inline_markdown("a **b `c` d** [x](https://example.com)");
    let plain: String = spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(plain, "a b c d x");
    assert!(spans.iter().any(|s| s.text == "b " && s.bold));
    assert!(spans.iter().any(|s| s.text == "c" && s.code && s.bold));
    let link = spans.iter().find(|s| s.text == "x").unwrap();
    assert_eq!(link.link.as_deref(), Some("https://example.com"));
}

#[test]
fn parse_inline_invalid_openers_do_not_block_later_valid() {
    // A bad first link (whitespace in URL) is emitted literally,
    // and a later valid link on the same line still parses.
    let spans = parse_inline_markdown("[a](bad url) [b](https://example.com)");
    let link = spans.iter().find(|s| s.text == "b").unwrap();
    assert_eq!(link.link.as_deref(), Some("https://example.com"));
    // Repeated invalid openers before one valid closer: the valid
    // math span still forms (and openers revalidate against the
    // position index instead of rescanning the tail each time).
    let spans = parse_inline_markdown("[[[[ $ $ $x$");
    assert!(spans.iter().any(|s| s.math && s.text == "x"));
    // Outer link whose URL is valid wins over the broken tail.
    let spans = parse_inline_markdown("[a [b](https://example.com)](bad url)");
    assert!(
        spans
            .iter()
            .any(|s| s.link.as_deref() == Some("https://example.com"))
    );
}

#[test]
fn media_block_enter_and_backspace() {
    let mut block = Block::new(BlockKind::Image, "");
    block.attachment_id = Some("att-1".to_string());
    let mut doc = Document::from_blocks(vec![block]);
    doc.press_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Image);
    assert_eq!(doc.blocks()[0].attachment_id.as_deref(), Some("att-1"));
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);

    // Backspace at a media block start converts it to a paragraph and
    // drops the attachment reference.
    doc.set_cursor(0, 0);
    doc.backspace();
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[0].attachment_id, None);
}

#[test]
fn code_enter_exits_at_end_and_newlines_mid_block() {
    // At the end of a code block, Enter moves into the existing
    // next block without creating a new one.
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Code, "let x;"),
        Block::new(BlockKind::Paragraph, "after"),
    ]);
    doc.set_cursor(0, "let x;".len());
    doc.press_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 1,
            column: None,
            byte_offset: 0
        }
    );

    // As the last block, Enter creates a paragraph below.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Code, "let x;")]);
    doc.set_cursor(0, "let x;".len());
    doc.press_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(doc.cursor().block_index, 1);

    // Mid-block, Enter inserts an in-block newline.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Code, "let x;")]);
    doc.set_cursor(0, 3);
    doc.press_enter();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(texts(&doc), ["let\n x;"]);
    assert_eq!(doc.cursor().byte_offset, 4);
}

#[test]
fn shift_enter_soft_newline_in_multiline_kinds() {
    // Paragraph: newline inside the block, no split.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "hello")]);
    doc.set_cursor(0, 2);
    doc.press_shift_enter();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(texts(&doc), ["he\nllo"]);
    assert_eq!(doc.cursor().byte_offset, 3);

    // Quote: newline inside the block, no split.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Quote, "hi")]);
    doc.set_cursor(0, 2);
    doc.press_shift_enter();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Quote);
    assert_eq!(texts(&doc), ["hi\n"]);

    // Code at end: newline inside (does not exit).
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Code, "let x;")]);
    doc.set_cursor(0, "let x;".len());
    doc.press_shift_enter();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(texts(&doc), ["let x;\n"]);

    // Heading is single-line: Shift+Enter behaves like Enter (split).
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Heading1, "Title")]);
    doc.set_cursor(0, "Title".len());
    doc.press_shift_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(doc.cursor().block_index, 1);

    // List item likewise continues the list.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::BulletList, "item")]);
    doc.set_cursor(0, "item".len());
    doc.press_shift_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::BulletList);
}

#[test]
fn callout_enter_backspace_and_shortcut() {
    // Enter continues the callout; Shift+Enter soft-breaks inside.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Callout, "note")]);
    doc.set_cursor(0, 2);
    doc.press_shift_enter();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(texts(&doc), ["no\nte"]);
    doc.set_cursor(0, "no\nte".len());
    doc.press_enter();
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Callout);

    // Empty callout Enter converts to a paragraph.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Callout, "")]);
    doc.press_enter();
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);

    // GitHub-style prefix converts to a callout.
    let mut doc = Document::new();
    type_str(&mut doc, "> [!note] ");
    assert_eq!(doc.blocks()[0].kind, BlockKind::Callout);
    assert_eq!(texts(&doc), [""]);

    // Backspace at start converts back to a paragraph.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Callout, "x")]);
    doc.set_cursor(0, 0);
    doc.backspace();
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(texts(&doc), ["x"]);
}

#[test]
fn block_reorder_duplicate_delete() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "one"),
        Block::new(BlockKind::Paragraph, "two"),
        Block::new(BlockKind::Paragraph, "three"),
    ]);
    doc.set_cursor(1, 1);
    assert!(doc.reorder_block_up());
    assert_eq!(texts(&doc), ["two", "one", "three"]);
    assert_eq!(doc.cursor().block_index, 0);
    assert!(!doc.reorder_block_up());
    assert!(doc.reorder_block_down());
    assert!(doc.reorder_block_down());
    assert_eq!(texts(&doc), ["one", "three", "two"]);
    assert!(!doc.reorder_block_down());

    // Duplicate lands below the original with the caret inside.
    doc.set_cursor(0, 1);
    assert!(doc.duplicate_block());
    assert_eq!(texts(&doc), ["one", "one", "three", "two"]);
    assert_eq!(doc.cursor().block_index, 1);

    // Delete moves the caret to the end of the previous block.
    assert!(doc.delete_block());
    assert_eq!(texts(&doc), ["one", "three", "two"]);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 0,
            column: None,
            byte_offset: 3
        }
    );

    // Deleting the sole block resets it instead of emptying the doc.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Heading1, "Title")]);
    assert!(doc.delete_block());
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(texts(&doc), [""]);
}

#[test]
fn toggle_marks_and_link_on_selection() {
    let mut doc = Document::new();
    type_str(&mut doc, "hello");
    doc.select_all();
    doc.toggle_bold();
    assert!(doc.blocks()[0].content[0].bold);
    doc.toggle_italic();
    assert!(doc.blocks()[0].content[0].italic);
    doc.toggle_bold();
    assert!(!doc.blocks()[0].content[0].bold);
    assert!(doc.blocks()[0].content[0].italic);

    assert!(doc.set_link_on_selection("https://example.com".to_string()));
    assert_eq!(
        doc.blocks()[0].content[0].link.as_deref(),
        Some("https://example.com")
    );

    // No selection: toggles and link marking are no-ops.
    doc.clear_selection();
    let revision = doc.revision();
    doc.toggle_bold();
    assert!(!doc.set_link_on_selection("https://x.example".to_string()));
    assert_eq!(doc.revision(), revision);
}

#[test]
fn slash_command_transforms_block() {
    let mut doc = Document::new();
    doc.insert_char('/');
    assert!(doc.execute_slash_command(BlockKind::Heading1));
    assert_eq!(doc.blocks()[0].kind, BlockKind::Heading1);
    assert_eq!(texts(&doc), [""]);

    let mut doc = Document::new();
    doc.insert_char('/');
    assert!(doc.execute_slash_command(BlockKind::Divider));
    assert_eq!(doc.blocks()[0].kind, BlockKind::Divider);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(doc.cursor().block_index, 1);

    // Without the leading slash it refuses.
    let mut doc = Document::new();
    type_str(&mut doc, "hello");
    assert!(!doc.execute_slash_command(BlockKind::Heading1));
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
}

#[test]
fn grapheme_movement_and_backspace() {
    let mut doc = Document::new();
    // "e" + combining acute (2 scalars, 1 grapheme), then a ZWJ
    // family emoji (several scalars, 1 grapheme).
    doc.insert_str("e\u{301}");
    doc.insert_str("X");
    assert_eq!(doc.cursor().byte_offset, "e\u{301}X".len());
    doc.move_left(false);
    assert_eq!(doc.cursor().byte_offset, "e\u{301}".len());
    doc.move_left(false);
    assert_eq!(doc.cursor().byte_offset, 0);

    let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    doc.insert_str(family);
    doc.backspace();
    assert_eq!(texts(&doc), ["e\u{301}X"]);
}

#[test]
fn stepwise_backspace_semantics() {
    // Indented bullet: outdent first, then convert at level 0.
    let mut doc = Document::new();
    type_str(&mut doc, "- item");
    doc.press_tab();
    assert_eq!(doc.blocks()[0].level, 1);
    doc.set_cursor(0, 0);
    doc.backspace();
    assert_eq!(doc.blocks()[0].kind, BlockKind::BulletList);
    assert_eq!(doc.blocks()[0].level, 0);
    doc.backspace();
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(texts(&doc), ["item"]);

    // Code block converts instead of merging into the previous block.
    let mut doc = Document::new();
    type_str(&mut doc, "```");
    type_str(&mut doc, "code");
    doc.set_cursor(0, 0);
    doc.backspace();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(texts(&doc), ["code"]);

    // Media block is deleted outright.
    let mut image = Block::new(BlockKind::Image, "");
    image.attachment_id = Some("a1".to_string());
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "before"),
        image,
        Block::new(BlockKind::Paragraph, "after"),
    ]);
    doc.set_cursor(1, 0);
    doc.backspace();
    assert_eq!(texts(&doc), ["before", "after"]);
    assert_eq!(doc.cursor().block_index, 0);
}

#[test]
fn arrow_collapses_selection_to_edge() {
    let mut doc = Document::new();
    type_str(&mut doc, "hello");
    doc.set_cursor(0, 1);
    doc.move_right(true);
    doc.move_right(true);
    assert_eq!(doc.selected_text(), "el");
    doc.move_left(false);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 0,
            column: None,
            byte_offset: 1
        }
    );
    assert!(!doc.has_selection());
    doc.move_right(true);
    doc.move_right(true);
    doc.move_right(false);
    assert_eq!(doc.cursor().byte_offset, 3);
    assert!(!doc.has_selection());
}

#[test]
fn tab_advances_to_tab_stop() {
    let mut doc = Document::new();
    type_str(&mut doc, "a");
    doc.press_tab();
    assert_eq!(texts(&doc), ["a   "]);
    doc.press_tab();
    assert_eq!(texts(&doc), ["a       "]);
}

#[test]
fn word_jump_crosses_block_boundaries() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "first block"),
        Block::new(BlockKind::Paragraph, "second block"),
    ]);
    doc.set_cursor(1, 0);
    doc.move_word_left(false);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 0,
            column: None,
            byte_offset: "first ".len()
        }
    );
    doc.set_cursor(0, "first block".len());
    doc.move_word_right(false);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 1,
            column: None,
            byte_offset: "second".len()
        }
    );
}

#[test]
fn block_jump_moves() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "one"),
        Block::new(BlockKind::Paragraph, "two"),
    ]);
    doc.set_cursor(0, 2);
    doc.move_block_down(false);
    assert_eq!(doc.cursor().byte_offset, 3);
    doc.move_block_down(false);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 1,
            column: None,
            byte_offset: 3
        }
    );
    doc.move_block_up(false);
    assert_eq!(
        doc.cursor(),
        Cursor {
            block_index: 1,
            column: None,
            byte_offset: 0
        }
    );
    doc.move_block_up(false);
    assert_eq!(doc.cursor().block_index, 0);
}

#[test]
fn typing_in_divider_converts_and_delete_adjacent_nontextual() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "before"),
        Block::new(BlockKind::Divider, ""),
        Block::new(BlockKind::Paragraph, "after"),
    ]);
    // Typing in the divider converts it to a paragraph.
    doc.set_cursor(1, 0);
    doc.insert_char('x');
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(texts(&doc), ["before", "x", "after"]);

    // Forward-delete at the end of "before" removes the divider
    // block converted back to a divider... (use a fresh divider)
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "before"),
        Block::new(BlockKind::Divider, ""),
        Block::new(BlockKind::Paragraph, "after"),
    ]);
    doc.set_cursor(0, "before".len());
    doc.delete_forward();
    assert_eq!(texts(&doc), ["before", "after"]);
    assert_eq!(doc.cursor().block_index, 0);

    // Backspace at the start of "after" removes a preceding media
    // block instead of merging into it.
    let mut image = Block::new(BlockKind::Image, "");
    image.attachment_id = Some("a1".to_string());
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "before"),
        image,
        Block::new(BlockKind::Paragraph, "after"),
    ]);
    doc.set_cursor(2, 0);
    doc.backspace();
    assert_eq!(texts(&doc), ["before", "after"]);
    assert_eq!(doc.cursor().block_index, 1);
}

#[test]
fn code_fence_language_capture() {
    let mut doc = Document::new();
    type_str(&mut doc, "```rust ");
    assert_eq!(doc.blocks()[0].kind, BlockKind::Code);
    assert_eq!(doc.blocks()[0].language.as_deref(), Some("rust"));
    assert_eq!(texts(&doc), [""]);
    // Ordinary first-line code is untouched once a language is set.
    type_str(&mut doc, "let x = 1;");
    assert_eq!(texts(&doc), ["let x = 1;"]);
    assert_eq!(doc.blocks()[0].language.as_deref(), Some("rust"));
}

#[test]
fn typing_inherits_marks() {
    let mut doc = Document::new();
    doc.insert_text("**ab**");
    doc.insert_char('c');
    assert_eq!(texts(&doc), ["abc"]);
    assert_eq!(doc.blocks()[0].content.len(), 1);
    assert!(doc.blocks()[0].content[0].bold);
}

#[test]
fn move_block_to_reorders_and_follows_caret() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "a"),
        Block::new(BlockKind::Paragraph, "b"),
        Block::new(BlockKind::Paragraph, "c"),
        Block::new(BlockKind::Paragraph, "d"),
    ]);
    // caret on "c"; move it to the top
    doc.place_cursor(
        Cursor {
            block_index: 2,
            column: None,
            byte_offset: 1,
        },
        false,
    );
    assert!(doc.move_block_to(&Cursor::new(2, 0), &Cursor::new(0, 0)));
    assert_eq!(texts(&doc), ["c", "a", "b", "d"]);
    assert_eq!(doc.cursor().block_index, 0);
    // move "c" (now first) to the end
    assert!(doc.move_block_to(&Cursor::new(0, 0), &Cursor::new(4, 0)));
    assert_eq!(texts(&doc), ["a", "b", "d", "c"]);
    assert_eq!(doc.cursor().block_index, 3);
    // no-op: drop onto itself
    assert!(!doc.move_block_to(&Cursor::new(3, 0), &Cursor::new(3, 0)));
    assert!(!doc.move_block_to(&Cursor::new(3, 0), &Cursor::new(4, 0)));
    assert_eq!(texts(&doc), ["a", "b", "d", "c"]);
    // caret on another block shifts correctly
    doc.place_cursor(
        Cursor {
            block_index: 0,
            column: None,
            byte_offset: 0,
        },
        false,
    );
    assert!(doc.move_block_to(&Cursor::new(3, 0), &Cursor::new(0, 0)));
    assert_eq!(texts(&doc), ["c", "a", "b", "d"]);
    assert_eq!(doc.cursor().block_index, 1);
}

#[test]
fn move_block_to_moves_toggle_subtree_and_coalesces_undo() {
    let mut t = Block::new(BlockKind::Toggle, "parent");
    t.level = 0;
    let mut c1 = Block::new(BlockKind::Paragraph, "child1");
    c1.level = 1;
    let mut c2 = Block::new(BlockKind::Paragraph, "child2");
    c2.level = 1;
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "top"),
        t,
        c1,
        c2,
        Block::new(BlockKind::Paragraph, "bottom"),
    ]);
    assert_eq!(doc.block_subtree_end(&Cursor::new(1, 0)), 4);
    assert!(doc.move_block_to(&Cursor::new(1, 0), &Cursor::new(0, 0)));
    assert_eq!(texts(&doc), ["parent", "child1", "child2", "top", "bottom"]);
    // second live-drag step back down coalesces into the same undo unit
    assert!(doc.move_block_to(&Cursor::new(0, 0), &Cursor::new(5, 0)));
    assert_eq!(texts(&doc), ["top", "bottom", "parent", "child1", "child2"]);
    assert!(doc.undo());
    assert_eq!(
        texts(&doc),
        ["top", "parent", "child1", "child2", "bottom"],
        "one undo reverts the whole drag"
    );
}

#[test]
fn restore_block_order_reverts_drag() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "a"),
        Block::new(BlockKind::Paragraph, "b"),
        Block::new(BlockKind::Paragraph, "c"),
    ]);
    let ids: Vec<String> = doc.blocks().iter().map(|b| b.id.clone()).collect();
    assert!(doc.move_block_to(&Cursor::new(0, 0), &Cursor::new(3, 0)));
    assert_eq!(texts(&doc), ["b", "c", "a"]);
    doc.restore_block_order(&ids);
    assert_eq!(texts(&doc), ["a", "b", "c"]);
}

#[test]
fn duplicate_and_delete_at() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Todo, "task"),
        Block::new(BlockKind::Paragraph, "other"),
    ]);
    doc.blocks[0].checked = true;
    assert!(doc.duplicate_at(&Cursor::new(0, 0)));
    assert_eq!(texts(&doc), ["task", "task", "other"]);
    assert!(!doc.blocks[1].checked, "todos copy unchecked");
    assert_eq!(doc.cursor().block_index, 1);
    assert!(doc.delete_at(&Cursor::new(0, 0)));
    assert_eq!(texts(&doc), ["task", "other"]);
}

#[test]
fn set_block_kind_at_converts_and_divider_adds_paragraph() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "hello"),
        Block::new(BlockKind::Paragraph, "world"),
    ]);
    assert!(doc.set_block_kind_at(&Cursor::new(0, 0), BlockKind::Heading1));
    assert_eq!(doc.blocks[0].kind, BlockKind::Heading1);
    assert_eq!(texts(&doc), ["hello", "world"]);
    assert!(doc.set_block_kind_at(&Cursor::new(1, 0), BlockKind::Divider));
    assert_eq!(doc.blocks[1].kind, BlockKind::Divider);
    assert_eq!(doc.blocks[2].kind, BlockKind::Paragraph);
    assert!(doc.set_block_kind_at(&Cursor::new(0, 0), BlockKind::Table));
    assert!(doc.blocks[0].table.is_some());
    assert!(doc.blocks[0].content.is_empty());
}

#[test]
fn select_block_at_selects_whole_block() {
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "hello"),
        Block::new(BlockKind::Paragraph, "world!"),
    ]);
    doc.select_block_at(&Cursor::new(1, 0));
    assert_eq!(doc.selected_text(), "world!");
}

#[test]
fn block_to_markdown_serializes_kinds() {
    use super::markdown::block_to_markdown;
    let mut h = Block::new(BlockKind::Heading2, "Title");
    h.content = vec![InlineSpan::new("Title")];
    assert_eq!(block_to_markdown(&h), "## Title");

    let mut todo = Block::new(BlockKind::Todo, "done thing");
    todo.checked = true;
    assert_eq!(block_to_markdown(&todo), "- [x] done thing");

    let mut code = Block::new(BlockKind::Code, "let x = 1;");
    code.language = Some("rust".to_string());
    assert_eq!(block_to_markdown(&code), "```rust\nlet x = 1;\n```");

    let mut p = Block::new(BlockKind::Paragraph, "");
    let mut bold = InlineSpan::new("bold");
    bold.bold = true;
    let mut coded = InlineSpan::new("x=1");
    coded.code = true;
    p.content = vec![InlineSpan::new("a "), bold, InlineSpan::new(" and "), coded];
    assert_eq!(block_to_markdown(&p), "a **bold** and `x=1`");

    let mut callout = Block::new(BlockKind::Callout, "watch out");
    callout.callout_kind = CalloutKind::Warning;
    assert_eq!(block_to_markdown(&callout), "> [!WARNING]\n> watch out");
}

#[test]
fn markdown_export_whitespace_span_and_huge_level_are_safe() {
    use super::markdown::block_to_markdown;
    // Whitespace-only bold span: lead/trail split must not
    // underflow (regression: panic on crafted segment).
    let mut bold_space = InlineSpan::new("   ");
    bold_space.bold = true;
    let mut p = Block::new(BlockKind::Paragraph, "");
    p.content = vec![InlineSpan::new("a"), bold_space, InlineSpan::new("b")];
    assert_eq!(block_to_markdown(&p), "a   b");

    // Crafted level = u32::MAX must not allocate gigabytes of
    // indent on export.
    let mut deep = Block::new(BlockKind::BulletList, "x");
    deep.level = u32::MAX;
    let out = block_to_markdown(&deep);
    assert!(out.len() < 300, "indent exploded: {} bytes", out.len());
    assert!(out.ends_with("- x"));
}

#[test]
fn wiki_and_inline_math_markdown_roundtrip() {
    let spans = parse_inline_markdown("see [[Quantum Computing]] and [[Head|the head]] $x^2$ end");
    let wiki: Vec<&InlineSpan> = spans.iter().filter(|s| s.link.is_some()).collect();
    assert_eq!(wiki.len(), 2);
    assert_eq!(wiki[0].text, "Quantum Computing");
    assert_eq!(
        wiki[0].link_target(),
        Some(LinkTarget::Wiki("Quantum Computing".into()))
    );
    assert_eq!(wiki[1].text, "the head");
    let math: Vec<&InlineSpan> = spans.iter().filter(|s| s.math).collect();
    assert_eq!(math.len(), 1);
    assert_eq!(math[0].text, "x^2");

    let mut p = Block::new(BlockKind::Paragraph, "");
    p.content = spans;
    let out = block_to_markdown(&p);
    assert!(out.contains("[[Quantum Computing]]"), "{out}");
    assert!(out.contains("[[Head|the head]]"), "{out}");
    assert!(out.contains("$x^2$"), "{out}");
}

#[test]
fn typed_inline_math_converts_and_currency_does_not() {
    let mut doc = Document::new();
    type_str(&mut doc, "costs $5 and $10 then $x^2$ done");
    assert!(doc.convert_inline_math_in_block(&Cursor::new(0, 0)));
    let block = &doc.blocks()[0];
    let math: Vec<&InlineSpan> = block.content.iter().filter(|s| s.math).collect();
    assert_eq!(math.len(), 1);
    assert_eq!(math[0].text, "x^2");
    // Delimiters removed; surrounding currency text intact.
    assert_eq!(block.plain_text(), "costs $5 and $10 then x^2 done");
    assert_eq!(doc.cursor().byte_offset, block.byte_len());
}

#[test]
fn replace_range_with_link_span() {
    let mut doc = Document::new();
    type_str(&mut doc, "go to [[Quant");
    let start = doc.cursor().byte_offset - "[[Quant".len();
    let mut span = InlineSpan::new("Quantum");
    span.link = Some(LinkTarget::Page("PAGE1".into()).href());
    assert!(doc.replace_block_range_with_span(
        &Cursor::new(0, 0),
        start,
        doc.cursor().byte_offset,
        span
    ));
    assert_eq!(doc.blocks()[0].plain_text(), "go to Quantum");
    assert_eq!(
        doc.blocks()[0].content[1].link_target(),
        Some(LinkTarget::Page("PAGE1".into()))
    );
    assert_eq!(doc.cursor().byte_offset, "go to Quantum".len());
}

#[test]
fn equation_numbers_and_labels() {
    let mut m1 = Block::new(BlockKind::Math, "a+b");
    m1.set_equation_label(Some("sum"));
    let p = Block::new(BlockKind::Paragraph, "x");
    let m2 = Block::new(BlockKind::Math, "c \\label{eq:prod}");
    let doc = Document::from_blocks(vec![m1.clone(), p, m2.clone()]);
    let numbers = doc.equation_numbers();
    assert_eq!(numbers[&m1.id], 1);
    assert_eq!(numbers[&m2.id], 2);
    assert_eq!(doc.blocks()[0].equation_label().as_deref(), Some("sum"));
    assert_eq!(doc.blocks()[2].equation_label().as_deref(), Some("eq:prod"));
    // Export carries the label for label-only blocks.
    assert!(block_to_markdown(&doc.blocks()[0]).contains("\\label{sum}"));
}

#[test]
fn block_format_setters_apply_to_all_spans() {
    let mut doc = Document::new();
    type_str(&mut doc, "hello world");
    assert!(doc.set_block_align_at(&Cursor::new(0, 0), BlockAlign::Center));
    assert_eq!(doc.blocks()[0].align, BlockAlign::Center);
    assert!(!doc.set_block_align_at(&Cursor::new(0, 0), BlockAlign::Center));
    assert!(doc.set_block_font_at(&Cursor::new(0, 0), Some("IBM Plex Sans".into())));
    assert_eq!(doc.blocks()[0].font.as_deref(), Some("IBM Plex Sans"));
    assert!(doc.set_block_text_color(&Cursor::new(0, 0), Some(NamedColor::Red)));
    assert!(
        doc.blocks()[0]
            .all_spans()
            .iter()
            .all(|s| s.color == Some(NamedColor::Red))
    );
    assert!(doc.set_block_highlight(&Cursor::new(0, 0), Some(NamedColor::Yellow)));
    assert!(
        doc.blocks()[0]
            .all_spans()
            .iter()
            .all(|s| s.highlight == Some(NamedColor::Yellow))
    );
    assert!(doc.set_block_text_color(&Cursor::new(0, 0), None));
    assert!(
        doc.blocks()[0]
            .all_spans()
            .iter()
            .all(|s| s.color.is_none())
    );
    // Split: the new block starts from defaults (Left + global
    // font); the original keeps its formatting, and text moved
    // into the new block keeps its inline span styles.
    doc.set_cursor(0, 5);
    doc.split_block();
    assert_eq!(doc.blocks()[0].align, BlockAlign::Center);
    assert_eq!(doc.blocks()[0].font.as_deref(), Some("IBM Plex Sans"));
    assert_eq!(doc.blocks()[1].align, BlockAlign::Left);
    assert_eq!(doc.blocks()[1].font, None);
    assert!(
        doc.blocks()[1]
            .all_spans()
            .iter()
            .all(|s| s.highlight == Some(NamedColor::Yellow))
    );
    // Align names round-trip.
    for a in [
        BlockAlign::Left,
        BlockAlign::Center,
        BlockAlign::Right,
        BlockAlign::Justify,
    ] {
        assert_eq!(BlockAlign::from_name(a.name()), Some(a));
    }
}

#[test]
fn enter_new_block_and_emptying_reset_block_format() {
    // Enter at end of a formatted block: new block gets defaults,
    // original keeps its formatting.
    let mut doc = Document::new();
    type_str(&mut doc, "centered");
    doc.set_block_align_at(&Cursor::new(0, 0), BlockAlign::Center);
    doc.set_block_font_at(&Cursor::new(0, 0), Some("Charter".into()));
    doc.press_enter();
    assert_eq!(doc.blocks()[0].align, BlockAlign::Center);
    assert_eq!(doc.blocks()[1].align, BlockAlign::Left);
    assert_eq!(doc.blocks()[1].font, None);

    // Backspace-to-empty resets align/font on the emptied block.
    type_str(&mut doc, "x");
    doc.set_block_align_at(&Cursor::new(1, 0), BlockAlign::Right);
    doc.set_block_font_at(&Cursor::new(1, 0), Some("Charter".into()));
    doc.backspace();
    assert_eq!(doc.blocks()[1].plain_text(), "");
    assert_eq!(doc.blocks()[1].align, BlockAlign::Left);
    assert_eq!(doc.blocks()[1].font, None);
    // Undo restores text and formatting together.
    doc.undo();
    assert_eq!(doc.blocks()[1].plain_text(), "x");
    assert_eq!(doc.blocks()[1].align, BlockAlign::Right);
    assert_eq!(doc.blocks()[1].font.as_deref(), Some("Charter"));

    // Select-all + delete also resets.
    doc.select_all();
    assert!(doc.delete_selection());
    assert_eq!(doc.blocks()[0].align, BlockAlign::Left);
    assert_eq!(doc.blocks()[0].font, None);
}

#[test]
fn backspace_conversion_and_merge_format_rules() {
    // Backspace at start of a heading converts to paragraph and
    // drops align/font.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Heading1, "Title")]);
    doc.set_block_align_at(&Cursor::new(0, 0), BlockAlign::Center);
    doc.set_block_font_at(&Cursor::new(0, 0), Some("Charter".into()));
    doc.set_cursor(0, 0);
    doc.backspace();
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[0].align, BlockAlign::Left);
    assert_eq!(doc.blocks()[0].font, None);

    // Merge (Backspace at start of B into A): A keeps its
    // align/font; B's text keeps its span colors.
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "A"),
        Block::new(BlockKind::Paragraph, "B"),
    ]);
    doc.set_block_text_color(&Cursor::new(1, 0), Some(NamedColor::Red));
    doc.set_block_align_at(&Cursor::new(1, 0), BlockAlign::Right);
    doc.set_block_font_at(&Cursor::new(1, 0), Some("Charter".into()));
    doc.set_cursor(1, 0);
    doc.backspace();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(doc.blocks()[0].plain_text(), "AB");
    assert_eq!(doc.blocks()[0].align, BlockAlign::Left);
    assert_eq!(doc.blocks()[0].font, None);
    assert!(
        doc.blocks()[0]
            .all_spans()
            .iter()
            .any(|s| s.color == Some(NamedColor::Red))
    );
}

#[test]
fn columns_create_split_and_backspace_jump() {
    let mut doc = Document::new();
    type_str(&mut doc, "left");
    assert!(doc.create_columns(2));
    assert_eq!(doc.blocks().len(), 1);
    let container = &doc.blocks()[0];
    assert_eq!(container.kind, BlockKind::Columns);
    let cols = container.columns.as_ref().unwrap();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0].blocks()[0].plain_text(), "left");
    assert_eq!(cols[1].blocks()[0].plain_text(), "");
    assert_eq!(container.column_weights, vec![1.0, 1.0]);
    // Cursor is inside column 0.
    assert_eq!(doc.cursor().column, Some((0, 0)));

    // Enter splits inside the same column.
    doc.press_enter();
    // (cursor was at end of "left" -> split keeps "left", new empty below in col 0)
    let cols = doc.blocks()[0].columns.as_ref().unwrap();
    assert_eq!(cols[0].blocks().len(), 2);
    assert_eq!(cols[1].blocks().len(), 1);

    // Type in column 1, then Backspace at its start jumps (no merge)
    // to the end of column 0's last block.
    doc.place_cursor(
        Cursor {
            block_index: 0,
            byte_offset: 0,
            column: Some((0, 1)),
        },
        false,
    );
    type_str(&mut doc, "right");
    doc.set_cursor(0, 0);
    // set_cursor went top-level; re-place into column 1 start.
    doc.place_cursor(
        Cursor {
            block_index: 0,
            byte_offset: 0,
            column: Some((0, 1)),
        },
        false,
    );
    doc.backspace();
    assert_eq!(doc.cursor().column, Some((0, 0)));
    // Column 1 text preserved (jump, not merge/delete).
    let cols = doc.blocks()[0].columns.as_ref().unwrap();
    assert_eq!(cols[1].blocks()[0].plain_text(), "right");
}

#[test]
fn columns_move_remove_and_ungroup() {
    let mut doc = Document::new();
    type_str(&mut doc, "a");
    assert!(doc.create_columns(2));
    // Put text in column 1.
    doc.place_cursor(
        Cursor {
            block_index: 0,
            byte_offset: 0,
            column: Some((0, 1)),
        },
        false,
    );
    type_str(&mut doc, "b");

    // Move col0's "a" into column 1 (append): col0 empties and is
    // removed by normalization, container dissolves to one column.
    let from = Cursor {
        block_index: 0,
        byte_offset: 0,
        column: Some((0, 0)),
    };
    let to = Cursor {
        block_index: 1,
        byte_offset: 0,
        column: Some((0, 1)),
    };
    assert!(doc.move_block_to(&from, &to));
    // One column left -> dissolved into top-level blocks in order.
    assert_eq!(texts(&doc), ["b", "a"]);

    // Remove-column appends blocks to the left neighbour.
    let mut doc = Document::new();
    type_str(&mut doc, "x");
    assert!(doc.create_columns(3));
    doc.place_cursor(
        Cursor {
            block_index: 0,
            byte_offset: 0,
            column: Some((0, 1)),
        },
        false,
    );
    type_str(&mut doc, "y");
    let mid = Cursor {
        block_index: 0,
        byte_offset: 0,
        column: Some((0, 1)),
    };
    assert!(doc.remove_column(&mid));
    let cols = doc.blocks()[0].columns.as_ref().unwrap();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0].blocks()[0].plain_text(), "x");
    assert_eq!(cols[1].blocks()[0].plain_text(), "");
    // "y" appended to left neighbour (col 0) as its second block.
    assert_eq!(cols[0].blocks()[1].plain_text(), "y");

    // Ungroup splices all columns in reading order.
    let inside = Cursor {
        block_index: 0,
        byte_offset: 0,
        column: Some((0, 0)),
    };
    assert!(doc.ungroup_columns(&inside));
    assert!(doc.blocks().iter().all(|b| b.kind != BlockKind::Columns));
    assert_eq!(texts(&doc), ["x", "y", ""]);
}

#[test]
fn columns_turn_into_and_weights_undo() {
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "body")]);
    let p = Cursor::new(0, 0);
    assert!(doc.set_block_kind_at(&p, BlockKind::Columns));
    assert_eq!(doc.blocks()[0].kind, BlockKind::Columns);
    assert_eq!(doc.blocks()[0].columns.as_ref().unwrap().len(), 2);
    // Nested wrap refused inside a column.
    let inner = Cursor {
        block_index: 0,
        byte_offset: 0,
        column: Some((0, 0)),
    };
    assert!(!doc.set_block_kind_at(&inner, BlockKind::Columns));
    // Resize is one undo step.
    doc.begin_column_resize();
    doc.set_column_weights(0, vec![2.0, 1.0]);
    assert_eq!(doc.blocks()[0].column_weights, vec![2.0, 1.0]);
    doc.undo();
    assert_eq!(doc.blocks()[0].column_weights, vec![1.0, 1.0]);
    // Exact-count stepper: grow with empties, shrink appends blocks.
    let inner = Cursor {
        block_index: 0,
        byte_offset: 0,
        column: Some((0, 0)),
    };
    assert!(doc.set_column_count(&inner, 4));
    assert_eq!(doc.blocks()[0].columns.as_ref().unwrap().len(), 4);
    assert_eq!(doc.blocks()[0].column_weights.len(), 4);
    assert!(doc.set_column_count(&inner, 2));
    assert_eq!(doc.blocks()[0].columns.as_ref().unwrap().len(), 2);
    assert!(!doc.set_column_count(&inner, 2));
}

#[test]
fn remove_column_first_column_merges_into_next() {
    // Regression: removing column 0 indexed cols[1] AFTER removal
    // (panic with 2 columns, wrong column with 3+).
    let make = |texts: &[&str]| {
        let mut block = Block::new(BlockKind::Columns, "");
        block.columns = Some(
            texts
                .iter()
                .map(|t| Document::from_blocks(vec![Block::new(BlockKind::Paragraph, t)]))
                .collect(),
        );
        block.column_weights = vec![1.0; texts.len()];
        Document::from_blocks(vec![block])
    };
    let col_path = |col: usize| Cursor {
        block_index: 0,
        byte_offset: 0,
        column: Some((0, col)),
    };

    let mut two = make(&["a", "b"]);
    assert!(two.remove_column(&col_path(0)));
    // One column left: dissolves into plain blocks, removed "a"
    // appended after the surviving column's "b".
    assert!(two.blocks().iter().all(|b| b.kind != BlockKind::Columns));
    assert_eq!(texts(&two), ["b", "a"]);

    let mut three = make(&["a", "b", "c"]);
    assert!(three.remove_column(&col_path(0)));
    assert_eq!(three.blocks()[0].kind, BlockKind::Columns);
    let cols = three.blocks()[0].columns.as_ref().unwrap();
    assert_eq!(cols.len(), 2);
    let flat: Vec<String> = cols
        .iter()
        .flat_map(|d| d.blocks().iter().map(|b| b.plain_text()))
        .collect();
    assert_eq!(flat, ["b", "a", "c"]);
}

#[test]
fn sparse_table_normalizes_to_header_width() {
    // Regression: one crafted wide body row forced every row to
    // pad to its width (262k-cell amplification from a tiny file).
    let mut rows: Vec<Vec<Vec<InlineSpan>>> = vec![vec![Vec::new()]];
    for _ in 1..64 {
        rows.push(vec![Vec::new()]);
    }
    rows[40] = vec![Vec::new(); 4096];
    let table = TableData {
        align: vec![CellAlign::Left],
        rows,
    }
    .normalized();
    assert!(table.rows.iter().all(|r| r.len() == 1));
    assert_eq!(table.align.len(), 1);
}

#[test]
fn paste_into_code_block_is_verbatim_single_block() {
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Code, "")]);
    doc.insert_text("**x**\nsecond `y` line");
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Code);
    assert_eq!(doc.blocks()[0].plain_text(), "**x**\nsecond `y` line");
}

#[test]
fn paste_into_heading_continues_as_paragraph() {
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Heading1, "")]);
    doc.insert_text("Title line\nbody line");
    assert_eq!(doc.blocks().len(), 2);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Heading1);
    assert_eq!(texts(&doc), ["Title line", "body line"]);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
}

#[test]
fn set_block_kind_same_kind_noop_and_container_splice() {
    // Same-kind Turn into is a no-op (false), never a wipe.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "hello")]);
    assert!(!doc.set_block_kind_at(&Cursor::new(0, 0), BlockKind::Paragraph));
    assert_eq!(texts(&doc), ["hello"]);
    assert!(doc.set_block_kind_at(&Cursor::new(0, 0), BlockKind::Table));
    assert!(doc.set_table_cell(&Cursor::new(0, 0), 0, 0, vec![InlineSpan::new("cell")],));
    assert!(!doc.set_block_kind_at(&Cursor::new(0, 0), BlockKind::Table));
    let cell_text: String = doc.blocks()[0].table.as_ref().unwrap().rows[0][0]
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(cell_text, "cell");

    // Converting a container splices its children back into the
    // parent list instead of dropping them.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "body")]);
    assert!(doc.set_block_kind_at(&Cursor::new(0, 0), BlockKind::Columns));
    doc.place_cursor(
        Cursor {
            block_index: 0,
            byte_offset: 0,
            column: Some((0, 1)),
        },
        false,
    );
    assert!(doc.set_block_kind_at(&Cursor::new(0, 0), BlockKind::Paragraph));
    assert!(doc.blocks().iter().all(|b| b.kind != BlockKind::Columns));
    assert_eq!(texts(&doc), ["body", ""]);
    // The caret (was inside the removed container) is clamped to
    // a real block.
    assert!(doc.block_at_cursor_path(&doc.cursor()).is_some());
}

#[test]
fn columns_backspace_merge_keeps_placeholder_column() {
    // "above" top block + 2-col group whose col0 has one block.
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "above")]);
    doc.set_cursor(0, 5);
    doc.split_block();
    type_str(&mut doc, "left");
    assert!(doc.create_columns(2));
    // Cursor is in col0 after "left"; go to its start and Backspace:
    // merges into "above" but column 0 survives with a placeholder.
    doc.place_cursor(
        Cursor {
            block_index: 0,
            byte_offset: 0,
            column: Some((1, 0)),
        },
        false,
    );
    doc.backspace();
    assert_eq!(doc.blocks()[0].plain_text(), "aboveleft");
    assert_eq!(doc.blocks()[1].kind, BlockKind::Columns);
    let cols = doc.blocks()[1].columns.as_ref().unwrap();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0].blocks().len(), 1);
    assert_eq!(cols[0].blocks()[0].plain_text(), "");
}

#[test]
fn columns_delete_forward_merges_down_symmetrically() {
    let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "above")]);
    doc.set_cursor(0, 5);
    doc.split_block();
    type_str(&mut doc, "left");
    assert!(doc.create_columns(2));
    // Caret at end of "above" (top-level block above the group):
    // Delete pulls col0's first block up into it.
    doc.place_cursor(Cursor::new(0, 5), false);
    doc.delete_forward();
    assert_eq!(doc.blocks()[0].plain_text(), "aboveleft");
    let cols = doc.blocks()[1].columns.as_ref().unwrap();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0].blocks()[0].plain_text(), "");
}

#[test]
fn resized_weights_clamps_to_min() {
    let w = Document::resized_weights(&[1.0, 1.0, 1.0], 0, 0.5, 0.2);
    assert_eq!(w, vec![1.5, 0.5, 1.0]);
    // Dragging past the limit clamps at min_weight.
    let w = Document::resized_weights(&[1.0, 1.0], 0, 5.0, 0.25);
    assert_eq!(w, vec![1.75, 0.25]);
    let w = Document::resized_weights(&[1.0, 1.0], 0, -5.0, 0.25);
    assert_eq!(w, vec![0.25, 1.75]);
}

fn multi_doc() -> Document {
    Document::from_blocks(
        ["a", "b", "c", "d"]
            .iter()
            .map(|t| Block::new(BlockKind::Paragraph, t))
            .collect(),
    )
}

fn selected_texts(doc: &Document) -> Vec<String> {
    doc.selected_block_paths()
        .iter()
        .filter_map(|p| doc.block_at_cursor_path(p))
        .map(|b| b.plain_text())
        .collect()
}

#[test]
fn block_selection_toggle_and_range() {
    let mut doc = multi_doc();
    assert!(doc.toggle_block_selected(&Cursor::new(0, 0)));
    assert!(doc.toggle_block_selected(&Cursor::new(2, 0)));
    assert_eq!(selected_texts(&doc), ["a", "c"]);
    assert!(doc.is_block_selected(&Cursor::new(2, 0)));
    assert!(!doc.toggle_block_selected(&Cursor::new(2, 0)));
    assert_eq!(selected_texts(&doc), ["a"]);
    // Shift-style range: endpoints in either order, inclusive.
    doc.select_blocks_between(&Cursor::new(3, 0), &Cursor::new(1, 0));
    assert_eq!(selected_texts(&doc), ["b", "c", "d"]);
    assert_eq!(doc.selected_block_run(&Cursor::new(2, 0)), Some((1, 4)));
    assert_eq!(doc.selected_blocks_markdown(), "b\nc\nd");
    doc.select_all_blocks();
    assert_eq!(doc.selected_block_count(), 4);
}

#[test]
fn block_selection_exits_on_typing_and_caret_moves() {
    let mut doc = multi_doc();
    doc.toggle_block_selected(&Cursor::new(0, 0));
    doc.insert_char('x');
    assert!(!doc.has_block_selection());
    doc.toggle_block_selected(&Cursor::new(1, 0));
    doc.place_cursor(Cursor::new(0, 0), false);
    assert!(!doc.has_block_selection());
    // A text range selection also exits block mode.
    doc.toggle_block_selected(&Cursor::new(1, 0));
    doc.select_all();
    assert!(!doc.has_block_selection());
    assert!(doc.has_selection());
}

#[test]
fn delete_selected_blocks_is_one_undo_and_restores_selection() {
    let mut doc = multi_doc();
    doc.toggle_block_selected(&Cursor::new(0, 0));
    doc.toggle_block_selected(&Cursor::new(2, 0));
    assert!(doc.delete_selected_blocks());
    assert_eq!(texts(&doc), ["b", "d"]);
    assert!(!doc.has_block_selection());
    assert_eq!(doc.cursor().block_index, 0);
    assert!(doc.undo());
    assert_eq!(texts(&doc), ["a", "b", "c", "d"]);
    assert_eq!(selected_texts(&doc), ["a", "c"]);
    // Deleting everything leaves one empty paragraph.
    doc.select_all_blocks();
    assert!(doc.delete_selected_blocks());
    assert_eq!(texts(&doc), [""]);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
}

#[test]
fn duplicate_selected_blocks_copies_below_and_selects_copies() {
    let mut doc = multi_doc();
    let original_ids: Vec<String> = doc.blocks().iter().map(|b| b.id.clone()).collect();
    doc.toggle_block_selected(&Cursor::new(0, 0));
    doc.toggle_block_selected(&Cursor::new(2, 0));
    assert!(doc.duplicate_selected_blocks());
    assert_eq!(texts(&doc), ["a", "a", "b", "c", "c", "d"]);
    assert_eq!(selected_texts(&doc), ["a", "c"]);
    // Copies carry fresh ids; none of the selection is original.
    assert!(
        doc.selected_block_ids()
            .iter()
            .all(|id| !original_ids.contains(id))
    );
}

#[test]
fn move_selected_run_and_bulk_align_are_single_steps() {
    let mut doc = multi_doc();
    doc.select_blocks_between(&Cursor::new(1, 0), &Cursor::new(2, 0));
    assert!(doc.move_selected_blocks_to(&Cursor::new(2, 0), &Cursor::new(0, 0)));
    assert_eq!(texts(&doc), ["b", "c", "a", "d"]);
    assert_eq!(selected_texts(&doc), ["b", "c"]);
    assert_eq!(
        doc.selected_block_run(&doc.selected_block_paths()[0]),
        Some((0, 2))
    );
    // Dropping the run onto itself is a no-op.
    assert!(
        !doc.move_selected_blocks_to(&doc.selected_block_paths()[0].clone(), &Cursor::new(1, 0))
    );
    assert!(doc.set_selected_blocks_align(BlockAlign::Center));
    assert_eq!(doc.blocks()[0].align, BlockAlign::Center);
    assert_eq!(doc.blocks()[1].align, BlockAlign::Center);
    assert_eq!(doc.blocks()[2].align, BlockAlign::Left);
    // One undo reverts the bulk alignment (not one per block).
    assert!(doc.undo());
    assert_eq!(doc.blocks()[0].align, BlockAlign::Left);
    assert_eq!(doc.blocks()[1].align, BlockAlign::Left);
    assert_eq!(doc.selected_block_count(), 2);
}

#[test]
fn insert_blocks_after_uses_fresh_ids() {
    let mut doc = multi_doc();
    let payload = vec![
        Block::new(BlockKind::Paragraph, "x"),
        Block::new(BlockKind::Heading1, "h"),
    ];
    let payload_ids: Vec<String> = payload.iter().map(|b| b.id.clone()).collect();
    assert!(doc.insert_blocks_after(&Cursor::new(0, 0), payload));
    assert_eq!(texts(&doc), ["a", "x", "h", "b", "c", "d"]);
    assert_eq!(doc.cursor().block_index, 1);
    assert!(
        doc.blocks()[1..3]
            .iter()
            .all(|b| !payload_ids.contains(&b.id))
    );
    assert!(!doc.has_block_selection());
}

#[test]
fn database_button_is_not_text_editable() {
    let mut doc = Document::new();
    type_str(&mut doc, "Tasks");
    let path = doc.cursor();
    assert!(doc.set_block_kind_at(&path, BlockKind::DatabaseView));
    doc.set_block_database_ref(
        &path,
        Some(DatabaseRef {
            database_id: "db-1".into(),
            view_id: None,
        }),
    );
    doc.set_database_view_label(&path, "Tasks");
    doc.insert_blocks_after(&path, vec![Block::new(BlockKind::Paragraph, "body")]);

    // Cursor placement on the button is redirected to an editable block.
    doc.place_cursor(Cursor::new(0, 2), false);
    assert_eq!(doc.cursor().block_index, 1);

    // Navigation never lands on the button.
    doc.move_up(false);
    assert_eq!(doc.cursor().block_index, 1);
    doc.move_left(false);
    assert_eq!(doc.cursor().block_index, 1);

    assert_eq!(doc.blocks()[0].kind, BlockKind::DatabaseView);
    assert_eq!(
        doc.blocks()[0]
            .database_ref
            .as_ref()
            .map(|r| r.database_id.as_str()),
        Some("db-1")
    );

    // Text-range selection across the button never mutates it.
    doc.place_cursor(Cursor::new(0, 0), false);
    doc.place_cursor(Cursor::new(1, 0), true);
    doc.backspace();
    assert_eq!(doc.blocks()[0].plain_text(), "Tasks");

    // Bulk block deletion skips the button.
    doc.select_block_at(&Cursor::new(0, 0));
    doc.delete_selected_blocks();
    assert_eq!(doc.blocks()[0].kind, BlockKind::DatabaseView);
}

#[test]
fn whole_block_page_link_skips_caret_and_is_not_editable() {
    let mut span = InlineSpan::new("Other Page");
    span.link = Some(LinkTarget::Page("p-1".into()).href());
    let mut doc = Document::from_blocks(vec![
        Block::new(BlockKind::Paragraph, "before"),
        Block {
            content: vec![span],
            ..Block::new(BlockKind::Paragraph, "")
        },
        Block::new(BlockKind::Paragraph, "after"),
    ]);
    assert!(doc.blocks()[1].is_non_editable_link());
    assert!(!doc.blocks()[0].is_non_editable_link());

    doc.place_cursor(Cursor::new(1, 0), false);
    assert_eq!(doc.cursor().block_index, 2);

    doc.move_up(false);
    assert_eq!(doc.cursor().block_index, 0);
    doc.move_down(false);
    assert_eq!(doc.cursor().block_index, 2);
    doc.move_left(false);
    assert_eq!(doc.cursor().block_index, 0);
    doc.move_left(false);
    assert_eq!(doc.cursor().block_index, 0);
    doc.move_right(false);
    doc.move_right(false);
    assert_eq!(doc.cursor().block_index, 2);

    // Editing from an adjacent block cannot alter the link block.
    doc.place_cursor(Cursor::new(0, 6), false);
    doc.backspace();
    doc.insert_str("x");
    assert_eq!(doc.blocks()[1].plain_text(), "Other Page");
    assert_eq!(
        doc.blocks()[1].content[0].link.as_deref(),
        Some("page:p-1")
    );
    // Block-menu / Alt+Backspace deletion still removes it.
    assert!(doc.delete_at(&Cursor::new(1, 0)));
    assert_eq!(texts(&doc), ["beforx", "after"]);
}

#[test]
fn upgrade_database_buttons_converts_links_and_syncs_labels() {
    let mut link = InlineSpan::new("Old Name");
    link.link = Some(LinkTarget::Page("db-page-1".into()).href());
    let mut mixed = InlineSpan::new("see ");
    let mut link2 = InlineSpan::new("Old Name");
    link2.link = Some(LinkTarget::Page("db-page-1".into()).href());
    let mut existing = Block::new(BlockKind::DatabaseView, "Stale Title");
    existing.database_ref = Some(DatabaseRef {
        database_id: "db-1".into(),
        view_id: None,
    });
    let mut doc = Document::from_blocks(vec![
        Block {
            content: vec![link],
            ..Block::new(BlockKind::Paragraph, "")
        },
        Block {
            content: vec![mixed, link2],
            ..Block::new(BlockKind::Paragraph, "")
        },
        existing,
    ]);

    let db_by_page: HashMap<String, (String, String)> = [(
        "db-page-1".into(),
        ("db-1".into(), "Current Name".into()),
    )]
    .into_iter()
    .collect();
    let title_by_db: HashMap<String, String> =
        [("db-1".into(), "Current Name".into())].into_iter().collect();

    assert!(doc.upgrade_database_buttons(&db_by_page, &title_by_db));
    assert_eq!(doc.blocks()[0].kind, BlockKind::DatabaseView);
    assert_eq!(doc.blocks()[0].plain_text(), "Current Name");
    assert_eq!(
        doc.blocks()[0].database_ref.as_ref().map(|r| r.database_id.as_str()),
        Some("db-1")
    );
    // Mixed-content paragraphs stay ordinary links.
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    // Existing buttons refresh their label.
    assert_eq!(doc.blocks()[2].plain_text(), "Current Name");
    assert!(!doc.upgrade_database_buttons(&db_by_page, &title_by_db));
}
