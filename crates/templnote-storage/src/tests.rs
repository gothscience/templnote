use super::*;
use editor_core::InlineSpan;
use editor_core::{BlockKind, NamedColor};

fn temp_workspace() -> (Workspace, PathBuf) {
    let dir = std::env::temp_dir().join(format!("templnote-test-{}", generate_id()));
    let ws = Workspace::open(&dir).unwrap();
    (ws, dir)
}

#[test]
fn create_save_load_roundtrip() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("Trip plan").unwrap();
    assert_eq!(page.revision, 1);

    let mut span = InlineSpan::new("flights");
    span.bold = true;
    span.color = Some(NamedColor::Red);
    let mut doc = Document::new();
    doc.insert_text("Book ");
    // Replace the whole doc with a two-block page via DTOs.
    let dtos = vec![
        BlockDto {
            id: generate_id(),
            kind: "heading".into(),
            level: 1,
            checked: false,
            language: None,
            attachment_id: None,
            table: None,
            callout: None,
            collapsed: false,
            content: vec![SegmentDto {
                text: "Trip plan".into(),
                ..Default::default()
            }],
        },
        BlockDto {
            id: generate_id(),
            kind: "todo".into(),
            level: 0,
            checked: true,
            language: None,
            attachment_id: None,
            table: None,
            callout: None,
            collapsed: false,
            content: vec![
                SegmentDto {
                    text: "Book ".into(),
                    ..Default::default()
                },
                SegmentDto::from(&span),
            ],
        },
    ];
    let rev = ws.save_blocks(&page.id, &dtos, Some(1)).unwrap();
    assert_eq!(rev, 2);
    std::mem::drop(doc);

    let (title, loaded, revision) = ws.load_document(&page.id).unwrap().unwrap();
    assert_eq!(title, "Trip plan");
    assert_eq!(revision, 2);
    assert_eq!(loaded.blocks().len(), 2);
    assert_eq!(loaded.blocks()[0].kind, BlockKind::Heading1);
    assert_eq!(loaded.blocks()[1].content[1].color, Some(NamedColor::Red));
    assert!(loaded.blocks()[1].checked);

    // Stale revision is rejected.
    let err = ws.save_blocks(&page.id, &dtos, Some(1)).unwrap_err();
    assert!(matches!(
        err,
        StorageError::RevisionConflict {
            expected: 1,
            actual: 2
        }
    ));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn apply_block_changes_upserts_and_deletes() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("P").unwrap();
    let dto = |text: &str| BlockDto {
        id: generate_id(),
        kind: "paragraph".into(),
        level: 0,
        checked: false,
        language: None,
        attachment_id: None,
        table: None,
        callout: None,
        collapsed: false,
        content: vec![SegmentDto {
            text: text.into(),
            ..Default::default()
        }],
    };
    let (a, b, c) = (dto("a"), dto("b"), dto("c"));
    let rev = ws
        .save_blocks(&page.id, &[a.clone(), b.clone(), c.clone()], Some(1))
        .unwrap();
    assert_eq!(rev, 2);

    let mut a2 = a.clone();
    a2.content[0].text = "a2".into();
    let x = dto("x");
    let new_rev = ws
        .apply_block_changes(
            &page.id,
            &[
                BlockUpsert {
                    block: a2.clone(),
                    pos: 0.0,
                },
                BlockUpsert {
                    block: x.clone(),
                    pos: 512.0,
                },
            ],
            &[&b.id],
            Some(2),
        )
        .unwrap();
    assert_eq!(new_rev, 3);

    let loaded = ws.get_page(&page.id).unwrap().unwrap();
    let ids: Vec<&str> = loaded.blocks.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, [&a.id, &x.id, &c.id]);
    assert_eq!(loaded.blocks[0].content[0].text, "a2");
    assert_eq!(loaded.blocks[2].content[0].text, "c");

    // Empty change set does not bump the revision.
    let rev = ws.apply_block_changes(&page.id, &[], &[], Some(3)).unwrap();
    assert_eq!(rev, 3);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn attachments_dedupe_and_roundtrip() {
    let (mut ws, dir) = temp_workspace();
    let first = ws.add_attachment("a.png", "image/png", b"hello").unwrap();
    let second = ws
        .add_attachment("renamed.png", "image/png", b"hello")
        .unwrap();
    assert_eq!(first.id, second.id);
    let data = ws.get_attachment(&first.id).unwrap().unwrap();
    assert_eq!(data.data, b"hello");
    assert_eq!(data.filename, "a.png");
    assert_eq!(ws.list_attachments().unwrap().len(), 1);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn markdown_import_creates_templ_file() {
    let base = std::env::temp_dir().join(format!("templnote-import-{}", generate_id()));
    std::fs::create_dir_all(&base).unwrap();
    let src = base.join("notes.md");
    std::fs::write(
        &src,
        "# Title\n\n- [ ] buy **milk**\n\n```rust\nfn main() {}\n```\n\n---\n\nplain\n",
    )
    .unwrap();
    let dest = import_markdown_file(&src, &base).unwrap();
    assert_eq!(dest, base.join("notes.templ"));
    assert!(src.exists(), "source must be untouched");

    let ws = Workspace::open(&dest).unwrap();
    let pages = ws.list_pages().unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].title, "notes");
    let blocks = ws.get_blocks(&pages[0].id).unwrap();
    let kinds: Vec<&str> = blocks.iter().map(|b| b.kind.as_str()).collect();
    assert_eq!(kinds, ["heading", "todo", "code", "divider", "paragraph"]);
    assert_eq!(blocks[2].language.as_deref(), Some("rust"));
    std::fs::remove_dir_all(base).ok();
}

#[test]
fn database_rows_and_properties() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("Tasks").unwrap();
    let schema = vec![
        PropertyDef {
            id: "title".into(),
            name: "Name".into(),
            kind: "title".into(),
            options: vec![],
        },
        PropertyDef {
            id: "status".into(),
            name: "Status".into(),
            kind: "select".into(),
            options: vec!["Todo".into(), "Done".into()],
        },
    ];
    let db = ws.create_database(&page.id, "Tasks", schema).unwrap();
    let row = ws.create_row(&page.id, "Write docs").unwrap();
    assert_eq!(row.parent_id.as_deref(), Some(page.id.as_str()));
    ws.set_property(&row.page_id, &db.id, "status", &serde_json::json!("Todo"))
        .unwrap();
    ws.set_property(
        &row.page_id,
        &db.id,
        "title",
        &serde_json::json!("Write better docs"),
    )
    .unwrap();

    let rows = ws.list_rows(&page.id).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Write better docs");
    assert_eq!(rows[0].properties["status"], serde_json::json!("Todo"));
    assert_eq!(
        rows[0].properties["title"],
        serde_json::json!("Write better docs")
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn library_index_searches_templ_files() {
    let base = std::env::temp_dir().join(format!("templnote-index-{}", generate_id()));
    std::fs::create_dir_all(&base).unwrap();
    let src = base.join("notes.md");
    std::fs::write(&src, "# Grocery list\n\nbuy oat milk\n").unwrap();
    let templ = import_markdown_file(&src, &base).unwrap();

    let mut index = LibraryIndex::open(&base).unwrap();
    assert_eq!(index.reindex_all(&base).unwrap(), 1);
    let hits = index.search("oat", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].file_path, templ.to_string_lossy());
    assert_eq!(hits[0].title, "notes");
    assert!(hits[0].snippet.contains("oat"));
    assert!(!index.list_pages().unwrap().is_empty());
    std::fs::remove_dir_all(base).ok();
}

#[test]
fn legacy_workspace_migrates_to_templ_files() {
    let base = std::env::temp_dir().join(format!("templnote-legacy-{}", generate_id()));
    std::fs::create_dir_all(&base).unwrap();
    let legacy_db = base.join("workspace.db");
    {
        let mut ws = Workspace::open(&legacy_db).unwrap();
        let page = ws.create_page("My Doc").unwrap();
        let child = ws.create_child_page("Child", &page.id.clone()).unwrap();
        let _ = child;
    }
    let created = migrate_legacy_workspace(&legacy_db, &base).unwrap();
    assert_eq!(created, 1);
    let templ = base.join("my-doc.templ");
    assert!(templ.exists());
    let ws = Workspace::open(&templ).unwrap();
    let pages = ws.list_pages().unwrap();
    assert_eq!(pages.len(), 2);
    let root = pages.iter().find(|p| p.parent_id.is_none()).unwrap();
    let child = pages.iter().find(|p| p.parent_id.is_some()).unwrap();
    assert_eq!(child.parent_id.as_deref(), Some(root.id.as_str()));
    std::fs::remove_dir_all(base).ok();
}

#[test]
fn ensure_default_page_creates_once() {
    let (mut ws, dir) = temp_workspace();
    let first = ws.ensure_default_page().unwrap();
    let second = ws.ensure_default_page().unwrap();
    assert_eq!(first.id, second.id);
    assert_eq!(first.title, "Untitled");
    assert_eq!(ws.list_pages().unwrap().len(), 1);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn import_table_headings_and_typed_callout() {
    let md = "# Title\n\n#### Deep heading\n\n> [!warning] Watch out\n\n| Name | Status | Score |\n| :--- | :---: | ---: |\n| **Ada** | Done | 42 |\n| Grace | Doing | 7 |\n";
    let blocks = crate::parse_markdown_document(md);
    assert_eq!(blocks[0].kind, "heading");
    assert_eq!(blocks[0].level, 1);
    assert_eq!(blocks[1].kind, "heading");
    assert_eq!(blocks[1].level, 4);
    assert_eq!(blocks[2].kind, "callout");
    assert_eq!(blocks[2].callout.as_deref(), Some("warning"));
    let table = blocks[3].table.as_ref().expect("table payload");
    assert_eq!(table.align, vec!["left", "center", "right"]);
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.rows[1][0][0].text, "Ada");
    assert!(table.rows[1][0][0].bold);
    // Round-trip through the core model keeps the grid intact.
    let block = blocks[3].to_block().unwrap();
    assert_eq!(block.table_cell_text(2, 1), "Doing");
}

#[test]
fn import_details_becomes_toggle() {
    let md = "<details>\n<summary>More</summary>\nChild line\n</details>\nAfter\n";
    let blocks = crate::parse_markdown_document(md);
    assert_eq!(blocks.len(), 3, "{blocks:?}");
    assert_eq!(blocks[0].kind, "toggle");
    assert_eq!(blocks[0].content[0].text, "More");
    assert_eq!(blocks[1].level, 1);
    assert_eq!(blocks[2].level, 0);
}
