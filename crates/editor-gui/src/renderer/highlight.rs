//! Tree-sitter syntax highlighting for code blocks: parses the block
//! text and maps leaf tokens onto the named colour palette.

use editor_core::{InlineSpan, NamedColor};

/// Syntax-highlighted spans for a code block, via tree-sitter.
/// Colours map onto the named palette; unhighlighted text is plain.
pub(super) fn highlight_code_spans(text: &str, language: Option<&str>) -> Vec<InlineSpan> {
    fn classify(node: tree_sitter::Node) -> Option<NamedColor> {
        let kind = node.kind();
        if kind.contains("comment") {
            return Some(NamedColor::Gray);
        }
        if kind.contains("string") {
            return Some(NamedColor::Green);
        }
        if kind.contains("number") {
            return Some(NamedColor::Orange);
        }
        if matches!(kind, "true" | "false" | "null" | "nil") {
            return Some(NamedColor::Orange);
        }
        if matches!(
            kind,
            "type_identifier" | "primitive_type" | "class_name" | "type_name"
        ) {
            return Some(NamedColor::Blue);
        }
        if !node.is_named()
            && kind.len() >= 2
            && kind.chars().all(|c| c.is_alphabetic() || c == '_')
        {
            const KEYWORDS: &[&str] = &[
                "fn",
                "let",
                "mut",
                "pub",
                "const",
                "static",
                "struct",
                "enum",
                "trait",
                "impl",
                "match",
                "if",
                "else",
                "return",
                "for",
                "while",
                "loop",
                "in",
                "break",
                "continue",
                "use",
                "mod",
                "where",
                "async",
                "await",
                "move",
                "ref",
                "dyn",
                "unsafe",
                "extern",
                "crate",
                "type",
                "def",
                "class",
                "lambda",
                "pass",
                "and",
                "or",
                "not",
                "is",
                "import",
                "from",
                "export",
                "default",
                "new",
                "function",
                "var",
                "func",
                "package",
                "go",
                "defer",
                "chan",
                "select",
                "range",
                "public",
                "private",
                "protected",
                "final",
                "abstract",
                "virtual",
                "override",
                "extends",
                "implements",
                "interface",
                "switch",
                "case",
                "try",
                "catch",
                "finally",
                "throw",
                "throws",
                "void",
                "int",
                "float",
                "double",
                "char",
                "bool",
                "string",
                "void",
                "template",
                "namespace",
                "using",
                "typedef",
                "sizeof",
                "inline",
                "operator",
                "this",
                "self",
                "super",
                "yield",
                "async",
                "await",
                "extern",
                "fallthrough",
            ];
            if KEYWORDS.contains(&kind) {
                return Some(NamedColor::Purple);
            }
        }
        if kind == "identifier"
            && let Some(parent) = node.parent()
            && (parent.kind().contains("function") || parent.kind().contains("call"))
        {
            return Some(NamedColor::Blue);
        }
        None
    }

    fn walk(
        root: tree_sitter::Node,
        segments: &mut Vec<(usize, usize, Option<NamedColor>)>,
        cursor: &mut usize,
    ) {
        // Iterative DFS with an explicit stack (children pushed
        // in reverse to preserve leaf order): deeply nested code
        // (e.g. 200k nested brackets in a crafted JSON block)
        // would otherwise overflow the call stack and abort.
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.child_count() == 0 {
                let (start, end) = (node.start_byte(), node.end_byte());
                if start > *cursor {
                    segments.push((*cursor, start, None));
                }
                if end > start {
                    segments.push((start, end, classify(node)));
                }
                *cursor = end.max(*cursor);
                continue;
            }
            for i in (0..node.child_count()).rev() {
                if let Some(child) = node.child(i) {
                    stack.push(child);
                }
            }
        }
    }

    let plain = || vec![InlineSpan::new(text)];
    let grammar_fn = match language.map(str::to_ascii_lowercase).as_deref() {
        Some("rust" | "rs") => tree_sitter_rust::LANGUAGE,
        Some("javascript" | "js" | "jsx") => tree_sitter_javascript::LANGUAGE,
        Some("typescript" | "ts") => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        Some("tsx") => tree_sitter_typescript::LANGUAGE_TSX,
        Some("python" | "py") => tree_sitter_python::LANGUAGE,
        Some("c" | "h") => tree_sitter_c::LANGUAGE,
        Some("cpp" | "c++" | "cxx" | "hpp") => tree_sitter_cpp::LANGUAGE,
        Some("go" | "golang") => tree_sitter_go::LANGUAGE,
        Some("java") => tree_sitter_java::LANGUAGE,
        Some("json") => tree_sitter_json::LANGUAGE,
        Some("html" | "xml") => tree_sitter_html::LANGUAGE,
        Some("css") => tree_sitter_css::LANGUAGE,
        Some("bash" | "sh" | "shell" | "zsh") => tree_sitter_bash::LANGUAGE,
        Some("toml") => return plain(),
        _ => return plain(),
    };
    let grammar: tree_sitter::Language = grammar_fn.into();
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&grammar).is_err() {
        return plain();
    }
    let Some(tree) = parser.parse(text, None) else {
        return plain();
    };
    let mut segments: Vec<(usize, usize, Option<NamedColor>)> = Vec::new();
    let mut cursor = 0usize;
    walk(tree.root_node(), &mut segments, &mut cursor);
    if cursor < text.len() {
        segments.push((cursor, text.len(), None));
    }
    let mut out: Vec<InlineSpan> = Vec::new();
    for (start, end, color) in segments {
        if start >= end {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.color == color => last.text.push_str(&text[start..end]),
            _ => out.push(InlineSpan {
                text: text[start..end].to_owned(),
                color,
                ..InlineSpan::default()
            }),
        }
    }
    if out.is_empty() { plain() } else { out }
}
