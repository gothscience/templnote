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
            align: None,
            font: None,
            parent_id: None,
            column: 0,
            columns: None,
            column_weights: Vec::new(),
        database_ref: None,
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
            align: None,
            font: None,
            parent_id: None,
            column: 0,
            columns: None,
            column_weights: Vec::new(),
        database_ref: None,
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
        align: None,
        font: None,
        parent_id: None,
        column: 0,
        columns: None,
        column_weights: Vec::new(),
        database_ref: None,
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
            target_database_id: None,
        },
        PropertyDef {
            id: "status".into(),
            name: "Status".into(),
            kind: "select".into(),
            options: vec!["Todo".into(), "Done".into()],
            target_database_id: None,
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
fn deleting_database_page_cascades_rows_database_and_properties() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("Tasks").unwrap();
    let schema = vec![
        PropertyDef {
            id: "title".into(),
            name: "Name".into(),
            kind: "title".into(),
            options: vec![],
            target_database_id: None,
        },
        PropertyDef {
            id: "status".into(),
            name: "Status".into(),
            kind: "select".into(),
            options: vec!["Todo".into()],
            target_database_id: None,
        },
    ];
    let db = ws.create_database(&page.id, "Tasks", schema).unwrap();
    let row = ws.create_row(&page.id, "Row one").unwrap();
    ws.set_property(&row.page_id, &db.id, "status", &serde_json::json!("Todo"))
        .unwrap();
    assert!(ws.get_database_for_page(&page.id).unwrap().is_some());
    assert_eq!(ws.list_rows(&page.id).unwrap().len(), 1);

    assert!(ws.delete_page(&page.id).unwrap());

    assert!(ws.get_database_for_page(&page.id).unwrap().is_none());
    assert!(ws.list_rows(&page.id).unwrap().is_empty());
    assert!(
        ws.list_pages()
            .unwrap()
            .iter()
            .all(|p| p.id != page.id && p.id != row.page_id)
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn global_search_groups_pages_blocks_files_folders_and_db_items() {
    let base = std::env::temp_dir().join(format!("templnote-global-{}", generate_id()));
    let groceries = base.join("groceries");
    std::fs::create_dir_all(&groceries).unwrap();
    let src = groceries.join("notes.md");
    std::fs::write(
        &src,
        "# Grocery list\n\nbuy oat milk\n\noat oat oat\n\nmore oat here\n",
    )
    .unwrap();
    // SQLite sidecars must never surface as file hits.
    std::fs::write(groceries.join("notes.templ-shm"), b"").unwrap();
    std::fs::write(groceries.join("notes.templ-wal"), b"").unwrap();
    let _templ = import_markdown_file(&src, &groceries).unwrap();
    // A database (separate .templ in the same library folder).
    {
        let mut ws = Workspace::open(&base.join("tasks.templ")).unwrap();
        let page = ws.create_page("Tasks").unwrap();
        let schema = vec![
            PropertyDef {
                id: "title".into(),
                name: "Name".into(),
                kind: "title".into(),
                options: vec![],
            target_database_id: None,
            },
            PropertyDef {
                id: "status".into(),
                name: "Status".into(),
                kind: "select".into(),
                options: vec!["Todo".into(), "Done".into()],
            target_database_id: None,
            },
        ];
        let db = ws.create_database(&page.id, "Tasks", schema).unwrap();
        let row = ws.create_row(&page.id, "Zebra task").unwrap();
        ws.set_property(
            &row.page_id,
            &db.id,
            "status",
            &serde_json::json!("Quixotic"),
        )
        .unwrap();
    }

    let mut index = LibraryIndex::open(&base).unwrap();
    index.reindex_all(&base).unwrap();

    // Block hit carries a block id.
    let hits = index.search_global("oat", 10).unwrap();
    assert!(
        hits.iter()
            .any(|h| h.kind == GlobalHitKind::Block && !h.block_id.is_empty()),
        "expected a block hit: {hits:?}"
    );
    // Block hits carry the exact matched line as their title.
    let block_hit = hits
        .iter()
        .find(|h| h.kind == GlobalHitKind::Block)
        .expect("block hit");
    assert!(
        block_hit.title.contains("oat"),
        "expected matched line as block title: {block_hit:?}"
    );
    // Every occurrence is listed separately (1 + 3 + 1 = 5).
    let occurrences = hits
        .iter()
        .filter(|h| h.kind == GlobalHitKind::Block)
        .count();
    assert!(occurrences >= 4, "expected per-occurrence hits: {hits:?}");
    assert!(
        hits.iter()
            .filter(|h| h.kind == GlobalHitKind::Block)
            .all(|h| h.match_end > h.match_start),
        "occurrences must carry a match range: {hits:?}"
    );
    // Body-only matches never produce a Pages-group hit.
    assert!(
        hits.iter().all(|h| h.kind != GlobalHitKind::Page),
        "body-only match leaked into Pages group: {hits:?}"
    );
    // File + folder hits by name.
    let hits = index.search_global("notes", 10).unwrap();
    assert!(
        hits.iter()
            .any(|h| h.kind == GlobalHitKind::File && h.title == "notes.templ"),
        "expected a file hit: {hits:?}"
    );
    assert!(
        hits.iter().all(|h| h.kind != GlobalHitKind::File
            || !(h.title.ends_with("-shm") || h.title.ends_with("-wal"))),
        "sidecars leaked into file hits: {hits:?}"
    );
    // Title matches DO produce a Pages-group hit (page title is the
    // file stem "notes" from the import).
    assert!(
        hits.iter().any(|h| h.kind == GlobalHitKind::Page),
        "expected a page hit for title match: {hits:?}"
    );
    let hits = index.search_global("groceries", 10).unwrap();
    assert!(
        hits.iter()
            .any(|h| h.kind == GlobalHitKind::Folder && h.title == "groceries"),
        "expected a folder hit: {hits:?}"
    );
    // Database-item hit via the row title (property-only matches no
    // longer surface in the Database items group).
    let hits = index.search_global("zebra", 10).unwrap();
    assert!(
        hits.iter()
            .any(|h| h.kind == GlobalHitKind::DatabaseItem && h.context == "Tasks"),
        "expected a database-item hit: {hits:?}"
    );
    let hits = index.search_global("quixotic", 10).unwrap();
    assert!(
        hits.iter().all(|h| h.kind != GlobalHitKind::DatabaseItem),
        "property-only match leaked into Database items group: {hits:?}"
    );
    // Empty query: recent pages (no blocks/files).
    let hits = index.search_global("", 10).unwrap();
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|h| h.kind == GlobalHitKind::Page));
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

#[test]
fn table_align_amplification_is_truncated() {
    // Regression: a crafted align vector (500k entries) forced
    // normalized() to pad every row to 500k cells (~GBs from a
    // ~4 MB file). Align beyond the longest row is meaningless
    // and must be truncated on conversion.
    use crate::dto::TableDataDto;
    let dto = TableDataDto {
        align: vec!["left".to_string(); 500_000],
        rows: vec![vec![
            vec![crate::dto::SegmentDto::default()],
            vec![crate::dto::SegmentDto::default()],
        ]],
    };
    let table = dto.to_table().unwrap();
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0].len(), 2);
    assert_eq!(table.align.len(), 2);
}

#[test]
fn block_align_and_font_roundtrip() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("Formatted").unwrap();
    let dtos = vec![BlockDto {
        id: generate_id(),
        kind: "paragraph".into(),
        level: 0,
        checked: false,
        language: None,
        attachment_id: None,
        table: None,
        callout: None,
        collapsed: false,
        align: Some("center".into()),
        font: Some("Charter".into()),
        parent_id: None,
        column: 0,
        columns: None,
        column_weights: Vec::new(),
        database_ref: None,
        content: vec![SegmentDto {
            text: "centered".into(),
            color: Some("red".to_string()),
            highlight: Some("yellow".to_string()),
            ..Default::default()
        }],
    }];
    ws.save_blocks(&page.id, &dtos, Some(1)).unwrap();
    let (_, doc, _) = ws.load_document(&page.id).unwrap().unwrap();
    assert_eq!(doc.blocks()[0].align, editor_core::BlockAlign::Center);
    assert_eq!(doc.blocks()[0].font.as_deref(), Some("Charter"));
    assert_eq!(doc.blocks()[0].content[0].color, Some(NamedColor::Red));
    assert_eq!(
        doc.blocks()[0].content[0].highlight,
        Some(NamedColor::Yellow)
    );
    // Incremental path (apply_block_changes) persists them too.
    let mut block = doc.blocks()[0].clone();
    block.align = editor_core::BlockAlign::Justify;
    block.font = None;
    let rev = ws.page_revision(&page.id).unwrap().unwrap();
    let upserts = vec![BlockUpsert {
        block: crate::block_to_dto(&block),
        pos: 0.0,
    }];
    ws.apply_block_changes(&page.id, &upserts, &[], Some(rev))
        .unwrap();
    let (_, doc2, _) = ws.load_document(&page.id).unwrap().unwrap();
    assert_eq!(doc2.blocks()[0].align, editor_core::BlockAlign::Justify);
    assert_eq!(doc2.blocks()[0].font, None);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn page_meta_tags_and_flags_roundtrip() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("Paper").unwrap();
    ws.set_page_meta(&page.id, "status", &serde_json::json!("draft"))
        .unwrap();
    ws.set_page_meta(&page.id, "goal", &serde_json::json!(2000))
        .unwrap();
    let meta = ws.get_page_meta(&page.id).unwrap();
    assert_eq!(meta["status"], serde_json::json!("draft"));
    assert_eq!(meta["goal"], serde_json::json!(2000));
    ws.delete_page_meta(&page.id, "goal").unwrap();
    assert!(!ws.get_page_meta(&page.id).unwrap().contains_key("goal"));

    let tags = ws
        .set_page_tags(
            &page.id,
            &[
                "Quantum".into(),
                " quantum ".into(),
                "#Qubits".into(),
                "".into(),
            ],
        )
        .unwrap();
    assert_eq!(tags, vec!["Quantum".to_string(), "Qubits".to_string()]);
    assert_eq!(ws.list_page_tags(&page.id).unwrap(), tags);
    assert_eq!(ws.all_page_tags().unwrap().len(), 2);

    assert_eq!(ws.page_flags(&page.id).unwrap(), Some((false, false)));
    ws.set_page_favorite(&page.id, true).unwrap();
    ws.set_page_archived(&page.id, true).unwrap();
    assert_eq!(ws.page_flags(&page.id).unwrap(), Some((true, true)));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn math_label_and_inline_math_roundtrip_through_storage() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("Notes").unwrap();
    let dtos = vec![BlockDto {
        id: generate_id(),
        kind: "math".into(),
        level: 0,
        checked: false,
        language: Some("eq:schrodinger".into()),
        attachment_id: None,
        table: None,
        callout: None,
        collapsed: false,
        align: None,
        font: None,
        parent_id: None,
        column: 0,
        columns: None,
        column_weights: Vec::new(),
        database_ref: None,
        content: vec![SegmentDto {
            text: "i\\hbar x".into(),
            math: true,
            ..Default::default()
        }],
    }];
    ws.save_blocks(&page.id, &dtos, Some(1)).unwrap();
    let (_, doc, _) = ws.load_document(&page.id).unwrap().unwrap();
    assert_eq!(doc.blocks()[0].kind, BlockKind::Math);
    assert_eq!(
        doc.blocks()[0].equation_label().as_deref(),
        Some("schrodinger")
    );
    assert!(doc.blocks()[0].content[0].math);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn import_parses_display_math_and_mermaid() {
    let text = "# T\n\n$$\nE=mc^2 \\label{eq:e}\n$$\n\n```mermaid\ngraph TD\n A --> B\n```\n\n```rust\nfn main() {}\n```\n";
    let blocks = parse_markdown_document(text);
    let kinds: Vec<&str> = blocks.iter().map(|b| b.kind.as_str()).collect();
    assert!(kinds.contains(&"math"), "{kinds:?}");
    assert!(kinds.contains(&"diagram"), "{kinds:?}");
    assert!(kinds.contains(&"code"), "{kinds:?}");
    let math = blocks.iter().find(|b| b.kind == "math").unwrap();
    assert_eq!(math.language.as_deref(), Some("eq:eq:e"));
}

#[test]
fn library_index_tracks_links_backlinks_and_broken() {
    let dir = std::env::temp_dir().join(format!("templnote-test-{}", generate_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut ws = Workspace::open(&dir.join("a.templ")).unwrap();
    let target = ws.create_page("Quantum Computing").unwrap();
    let source = ws.create_page("Notes").unwrap();
    let seg = |text: &str, link: &str| {
        let mut s = SegmentDto {
            text: text.into(),
            ..Default::default()
        };
        s.link = Some(link.into());
        s
    };
    let blocks = vec![BlockDto {
        id: generate_id(),
        kind: "paragraph".into(),
        level: 0,
        checked: false,
        language: None,
        attachment_id: None,
        table: None,
        callout: None,
        collapsed: false,
        align: None,
        font: None,
        parent_id: None,
        column: 0,
        columns: None,
        column_weights: Vec::new(),
        database_ref: None,
        content: vec![
            seg("target page", &format!("page:{}", target.id)),
            seg("wiki works", "wiki:Quantum Computing"),
            seg("missing wiki", "wiki:No Such Page"),
            seg("missing page", "page:01MISSING000000000000000"),
            seg("external", "https://example.com"),
        ],
    }];
    ws.save_blocks(&source.id, &blocks, Some(1)).unwrap();
    drop(ws);

    let mut index = LibraryIndex::open(&dir).unwrap();
    index.reindex_all(&dir).unwrap();
    let backlinks = index.backlinks_to(&target.id).unwrap();
    assert_eq!(backlinks.len(), 2, "{backlinks:?}");
    assert!(backlinks.iter().all(|l| l.source_page_id == source.id));
    assert!(backlinks.iter().any(|l| l.href.starts_with("page:")));
    assert!(backlinks.iter().any(|l| l.href.starts_with("wiki:")));

    let outgoing = index.outgoing_from(&source.id).unwrap();
    assert_eq!(outgoing.len(), 4, "{outgoing:?}"); // external excluded

    let broken = index.broken_links().unwrap();
    assert_eq!(broken.len(), 2, "{broken:?}");
    assert!(broken.iter().any(|l| l.target_ref == "No Such Page"));
    assert!(broken.iter().any(|l| l.target_ref.contains("MISSING")));
    let page_broken = index.broken_links_from(&source.id).unwrap();
    assert_eq!(page_broken.len(), broken.len());
    assert!(
        page_broken
            .iter()
            .all(|link| link.source_page_id == source.id)
    );
    assert!(index.broken_links_from(&target.id).unwrap().is_empty());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn schema_v4_file_migrates_to_v5_page_meta() {
    use rusqlite::Connection;
    let dir = std::env::temp_dir().join(format!("templnote-test-{}", generate_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.templ");
    // A v4 file: the pre-v5 schema (no page_meta/page_tags),
    // user_version=4, one page row.
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE pages (
                 id TEXT PRIMARY KEY, parent_id TEXT, title TEXT NOT NULL DEFAULT '',
                 icon TEXT, archived INTEGER NOT NULL DEFAULT 0,
                 favorite INTEGER NOT NULL DEFAULT 0, revision INTEGER NOT NULL DEFAULT 1,
                 created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE blocks (
                 id TEXT PRIMARY KEY, page_id TEXT NOT NULL, parent_block_id TEXT,
                 pos REAL NOT NULL, kind TEXT NOT NULL, level INTEGER NOT NULL DEFAULT 0,
                 checked INTEGER NOT NULL DEFAULT 0, language TEXT, attachment_id TEXT,
                 table_data TEXT, callout_kind TEXT NOT NULL DEFAULT 'note',
                 collapsed INTEGER NOT NULL DEFAULT 0, content_json TEXT NOT NULL,
                 created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE attachments (
                 id TEXT PRIMARY KEY, filename TEXT NOT NULL, mime TEXT NOT NULL,
                 size INTEGER NOT NULL, sha256 TEXT NOT NULL, data BLOB NOT NULL,
                 created_at INTEGER NOT NULL);
             CREATE TABLE databases (
                 id TEXT PRIMARY KEY, page_id TEXT NOT NULL UNIQUE, title TEXT NOT NULL DEFAULT '',
                 schema_json TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE page_properties (
                 page_id TEXT NOT NULL, database_id TEXT NOT NULL, property_id TEXT NOT NULL,
                 value_json TEXT NOT NULL, PRIMARY KEY (page_id, database_id, property_id));
             CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             PRAGMA user_version=4;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pages (id, title, created_at, updated_at) VALUES ('P1', 'Old', 1, 1)",
            [],
        )
        .unwrap();
    }
    let mut ws = Workspace::open(&path).unwrap();
    let version: i64 = ws
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 8);
    ws.set_page_tags("P1", &["legacy".to_string()]).unwrap();
    assert_eq!(ws.list_page_tags("P1").unwrap(), vec!["legacy".to_string()]);
    ws.set_page_meta("P1", "status", &serde_json::json!("draft"))
        .unwrap();
    assert_eq!(
        ws.get_page_meta("P1").unwrap()["status"],
        serde_json::json!("draft")
    );
    // Existing data survived; reopening is a no-op migration.
    assert_eq!(ws.list_pages().unwrap().len(), 1);
    drop(ws);
    let ws2 = Workspace::open(&path).unwrap();
    assert_eq!(
        ws2.list_page_tags("P1").unwrap(),
        vec!["legacy".to_string()]
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn civil_from_unix_known_dates() {
    assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
    assert_eq!(civil_from_unix(946_684_800), (2000, 1, 1, 0, 0, 0));
    assert_eq!(civil_from_unix(1_582_934_400), (2020, 2, 29, 0, 0, 0));
    assert_eq!(
        civil_from_unix(1_582_934_400 + 3661),
        (2020, 2, 29, 1, 1, 1)
    );
    // Pre-epoch handled by euclid division.
    assert_eq!(civil_from_unix(-1), (1969, 12, 31, 23, 59, 59));
}

#[test]
fn move_to_system_trash_at_moves_and_infoses() {
    let dir = std::env::temp_dir().join(format!("templnote-test-{}", generate_id()));
    let src_dir = dir.join("lib");
    std::fs::create_dir_all(&src_dir).unwrap();
    let file = src_dir.join("Notes.templ");
    std::fs::write(&file, b"hello").unwrap();
    let trash_dir = dir.join("Trash");
    let dest = move_to_system_trash_at(&file, &trash_dir).unwrap();
    assert!(!file.exists());
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    assert!(dest.starts_with(trash_dir.join("files")));
    let info = std::fs::read_to_string(trash_dir.join("info").join(format!(
        "{}.trashinfo",
        dest.file_name().unwrap().to_string_lossy()
    )))
    .unwrap();
    assert!(info.contains("[Trash Info]"), "{info}");
    assert!(
        info.contains("Path=") && info.contains("Notes.templ"),
        "{info}"
    );
    assert!(info.contains("DeletionDate="), "{info}");

    // Same-name collision gets a distinct destination.
    std::fs::write(&file, b"second").unwrap();
    let dest2 = move_to_system_trash_at(&file, &trash_dir).unwrap();
    assert_ne!(dest, dest2);
    assert_eq!(std::fs::read(&dest2).unwrap(), b"second");
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello");

    // Directories move recursively.
    let folder = src_dir.join("sub");
    std::fs::create_dir_all(folder.join("inner")).unwrap();
    std::fs::write(folder.join("inner").join("x.txt"), b"x").unwrap();
    let dest3 = move_to_system_trash_at(&folder, &trash_dir).unwrap();
    assert!(!folder.exists());
    assert_eq!(
        std::fs::read(dest3.join("inner").join("x.txt")).unwrap(),
        b"x"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn index_never_resurrects_deleted_items() {
    let dir = std::env::temp_dir().join(format!("templnote-test-{}", generate_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Notes.templ");
    let mut ws = Workspace::open(&file).unwrap();
    let page = ws.create_page("Zebra").unwrap();
    drop(ws);

    let mut index = LibraryIndex::open(&dir).unwrap();
    index.reindex_all(&dir).unwrap();
    assert_eq!(index.list_pages().unwrap().len(), 1);

    // Simulate the old app-trash: move the file into a hidden
    // `.trash` folder inside the library. Watcher-style per-file
    // reindex of the new location must NOT resurrect the page.
    let trash_file = dir.join(".trash").join("Notes.templ");
    std::fs::create_dir_all(trash_file.parent().unwrap()).unwrap();
    std::fs::rename(&file, &trash_file).unwrap();
    index.reindex_file(&trash_file).unwrap();
    index.reindex_file(&file).unwrap();
    assert!(
        index.list_pages().unwrap().is_empty(),
        "hidden-path file was indexed: {:?}",
        index.list_pages().unwrap()
    );
    assert!(index.search_global("", 10).unwrap().is_empty());

    // Moving it back and reindexing restores it (explicit user
    // action), then a page delete with a WAL-resident change
    // (connection still open, main file untouched) must vanish
    // from the index on the next plain reindex.
    std::fs::rename(&trash_file, &file).unwrap();
    let mut ws = Workspace::open(&file).unwrap();
    let other = ws.create_page("Other").unwrap();
    index.reindex_file(&file).unwrap();
    assert_eq!(index.list_pages().unwrap().len(), 2);
    ws.delete_page(&page.id).unwrap();
    index.reindex_file(&file).unwrap();
    let remaining = index.list_pages().unwrap();
    assert_eq!(remaining.len(), 1, "{remaining:?}");
    assert_eq!(remaining[0].page_id, other.id);
    let recent = index.search_global("", 10).unwrap();
    assert!(recent.iter().all(|h| h.title != "Zebra"), "{recent:?}");
    drop(ws);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn index_remove_tree_and_file_purge_search() {
    let dir = std::env::temp_dir().join(format!("templnote-test-{}", generate_id()));
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    for (path, title) in [
        (dir.join("root.templ"), "Root"),
        (sub.join("leaf.templ"), "Leaf"),
    ] {
        let mut ws = Workspace::open(&path).unwrap();
        ws.create_page(title).unwrap();
    }
    let mut index = LibraryIndex::open(&dir).unwrap();
    index.reindex_all(&dir).unwrap();
    assert_eq!(index.list_pages().unwrap().len(), 2);

    index.remove_tree(&sub).unwrap();
    let titles: Vec<String> = index
        .list_pages()
        .unwrap()
        .into_iter()
        .map(|p| p.title)
        .collect();
    assert_eq!(titles, vec!["Root".to_string()]);
    let hits = index.search_global("Leaf", 10).unwrap();
    assert!(hits.is_empty(), "{hits:?}");

    index.remove_file(&dir.join("root.templ")).unwrap();
    assert!(index.list_pages().unwrap().is_empty());
    assert!(index.search_global("", 10).unwrap().is_empty());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn columns_roundtrip_and_markdown_markers() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("Cols").unwrap();
    let seg = |text: &str| SegmentDto {
        text: text.to_owned(),
        ..Default::default()
    };
    let para = |text: &str| BlockDto {
        id: generate_id(),
        kind: "paragraph".into(),
        level: 0,
        checked: false,
        language: None,
        attachment_id: None,
        table: None,
        callout: None,
        collapsed: false,
        align: None,
        font: None,
        parent_id: None,
        column: 0,
        columns: None,
        column_weights: Vec::new(),
        database_ref: None,
        content: vec![seg(text)],
    };
    let container = BlockDto {
        id: generate_id(),
        kind: "columns".into(),
        level: 0,
        checked: false,
        language: None,
        attachment_id: None,
        table: None,
        callout: None,
        collapsed: false,
        align: None,
        font: None,
        parent_id: None,
        column: 0,
        columns: Some(vec![
            vec![para("left")],
            vec![para("right1"), para("right2")],
        ]),
        column_weights: vec![2.0, 1.0],
        database_ref: None,
        content: Vec::new(),
    };
    ws.save_blocks(
        &page.id,
        &[para("before"), container, para("after")],
        Some(1),
    )
    .unwrap();
    let (_, doc, _) = ws.load_document(&page.id).unwrap().unwrap();
    assert_eq!(doc.blocks().len(), 3);
    let cols = doc.blocks()[1].columns.as_ref().unwrap();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0].blocks()[0].plain_text(), "left");
    assert_eq!(cols[1].blocks().len(), 2);
    assert_eq!(cols[1].blocks()[1].plain_text(), "right2");
    assert_eq!(doc.blocks()[1].column_weights, vec![2.0, 1.0]);
    // Markdown export -> import round-trips the grouping.
    let md = doc
        .blocks()
        .iter()
        .map(editor_core::block_to_markdown)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(md.contains("<!-- columns:2 -->"), "{md}");
    let back = parse_markdown_document(&md);
    let container = back.iter().find(|b| b.kind == "columns").unwrap();
    let cols = container.columns.as_ref().unwrap();
    assert_eq!(cols[0][0].plain_text(), "left");
    assert_eq!(cols[1].len(), 2);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn rename_page_persists_and_bumps_revision() {
    let (mut ws, dir) = temp_workspace();
    let page = ws.create_page("Old Name").unwrap();
    assert_eq!(page.revision, 1);
    assert!(ws.rename_page(&page.id, "New Name").unwrap());
    let loaded = ws.get_page(&page.id).unwrap().unwrap();
    assert_eq!(loaded.title, "New Name");
    assert_eq!(loaded.revision, 2);
    assert_eq!(ws.page_revision(&page.id).unwrap(), Some(2));
    // Missing page reports false (callers must not treat it as saved).
    assert!(!ws.rename_page("no-such-page", "Ghost").unwrap());
    std::fs::remove_dir_all(dir).ok();
}
