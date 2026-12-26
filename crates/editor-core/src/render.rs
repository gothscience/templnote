//! View-only previews for Math and Diagram blocks.
//!
//! The canonical stored form stays the source text (LaTeX-ish math,
//! Mermaid diagram source); these functions turn it into display
//! text for the rendered preview. They are pure and total: unknown
//! commands pass through untouched, malformed input degrades to
//! the input with recognized fragments replaced. Source editing
//! always operates on the original text, never on a preview.

/// Greek letters and common symbols by LaTeX command name.
fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "\u{03b1}",
        "beta" => "\u{03b2}",
        "gamma" => "\u{03b3}",
        "delta" => "\u{03b4}",
        "epsilon" => "\u{03b5}",
        "varepsilon" => "\u{03b5}",
        "zeta" => "\u{03b6}",
        "eta" => "\u{03b7}",
        "theta" => "\u{03b8}",
        "vartheta" => "\u{03d1}",
        "iota" => "\u{03b9}",
        "kappa" => "\u{03ba}",
        "lambda" => "\u{03bb}",
        "mu" => "\u{03bc}",
        "nu" => "\u{03bd}",
        "xi" => "\u{03be}",
        "pi" => "\u{03c0}",
        "rho" => "\u{03c1}",
        "sigma" => "\u{03c3}",
        "tau" => "\u{03c4}",
        "upsilon" => "\u{03c5}",
        "phi" => "\u{03c6}",
        "varphi" => "\u{03c6}",
        "chi" => "\u{03c7}",
        "psi" => "\u{03c8}",
        "omega" => "\u{03c9}",
        "Gamma" => "\u{0393}",
        "Delta" => "\u{0394}",
        "Theta" => "\u{0398}",
        "Lambda" => "\u{039b}",
        "Xi" => "\u{039e}",
        "Pi" => "\u{03a0}",
        "Sigma" => "\u{03a3}",
        "Phi" => "\u{03a6}",
        "Psi" => "\u{03a8}",
        "Omega" => "\u{03a9}",
        "infty" => "\u{221e}",
        "sum" => "\u{2211}",
        "prod" => "\u{220f}",
        "int" => "\u{222b}",
        "oint" => "\u{222e}",
        "partial" => "\u{2202}",
        "nabla" => "\u{2207}",
        "cdot" => "\u{00b7}",
        "times" => "\u{00d7}",
        "div" => "\u{00f7}",
        "pm" => "\u{00b1}",
        "leq" | "le" => "\u{2264}",
        "geq" | "ge" => "\u{2265}",
        "neq" | "ne" => "\u{2260}",
        "approx" => "\u{2248}",
        "equiv" => "\u{2261}",
        "propto" => "\u{221d}",
        "rightarrow" | "to" => "\u{2192}",
        "leftarrow" => "\u{2190}",
        "leftrightarrow" => "\u{2194}",
        "Rightarrow" => "\u{21d2}",
        "Leftarrow" => "\u{21d0}",
        "implies" => "\u{21d2}",
        "in" => "\u{2208}",
        "notin" => "\u{2209}",
        "subset" => "\u{2282}",
        "supset" => "\u{2283}",
        "subseteq" => "\u{2286}",
        "cup" => "\u{222a}",
        "cap" => "\u{2229}",
        "emptyset" => "\u{2205}",
        "forall" => "\u{2200}",
        "exists" => "\u{2203}",
        "neg" | "lnot" => "\u{00ac}",
        "land" | "wedge" => "\u{2227}",
        "lor" | "vee" => "\u{2228}",
        "hbar" => "\u{210f}",
        "ell" => "\u{2113}",
        "Re" => "\u{211c}",
        "Im" => "\u{2111}",
        "aleph" => "\u{2135}",
        "angle" => "\u{2220}",
        "perp" => "\u{22a5}",
        "parallel" => "\u{2225}",
        "odot" => "\u{2299}",
        "otimes" => "\u{2297}",
        "oplus" => "\u{2295}",
        "dagger" => "\u{2020}",
        "prime" => "\u{2032}",
        "degree" => "\u{00b0}",
        _ => return None,
    })
}

fn superscript_char(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '\u{2070}',
        '1' => '\u{00b9}',
        '2' => '\u{00b2}',
        '3' => '\u{00b3}',
        '4' => '\u{2074}',
        '5' => '\u{2075}',
        '6' => '\u{2076}',
        '7' => '\u{2077}',
        '8' => '\u{2078}',
        '9' => '\u{2079}',
        '+' => '\u{207a}',
        '-' => '\u{207b}',
        '=' => '\u{207c}',
        '(' => '\u{207d}',
        ')' => '\u{207e}',
        'n' => '\u{207f}',
        'i' => '\u{2071}',
        'a' => '\u{1d43}',
        'b' => '\u{1d47}',
        'c' => '\u{1d9c}',
        'd' => '\u{1d48}',
        'e' => '\u{1d49}',
        'h' => '\u{02b0}',
        'k' => '\u{1d4f}',
        'l' => '\u{02e1}',
        'm' => '\u{1d50}',
        'o' => '\u{1d52}',
        'p' => '\u{1d56}',
        'r' => '\u{02b3}',
        's' => '\u{02e2}',
        't' => '\u{1d57}',
        'u' => '\u{1d58}',
        'v' => '\u{1d5b}',
        'w' => '\u{02b7}',
        'x' => '\u{02e3}',
        _ => return None,
    })
}

fn subscript_char(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '\u{2080}',
        '1' => '\u{2081}',
        '2' => '\u{2082}',
        '3' => '\u{2083}',
        '4' => '\u{2084}',
        '5' => '\u{2085}',
        '6' => '\u{2086}',
        '7' => '\u{2087}',
        '8' => '\u{2088}',
        '9' => '\u{2089}',
        '+' => '\u{208a}',
        '-' => '\u{208b}',
        '=' => '\u{208c}',
        '(' => '\u{209d}',
        ')' => '\u{209e}',
        'a' => '\u{2090}',
        'e' => '\u{2091}',
        'i' => '\u{1d62}',
        'o' => '\u{2092}',
        'x' => '\u{2093}',
        'h' => '\u{2095}',
        'k' => '\u{2096}',
        'l' => '\u{2097}',
        'm' => '\u{2098}',
        'n' => '\u{2099}',
        'p' => '\u{209a}',
        's' => '\u{209b}',
        't' => '\u{209c}',
        _ => return None,
    })
}

/// Reads a `{...}` group (nesting-aware) starting at `bytes[start]`
/// (which must be `{`). Returns (inner, index just past `}`).
fn read_group(chars: &[char], start: usize) -> Option<(String, usize)> {
    if chars.get(start) != Some(&'{') {
        return None;
    }
    let mut depth = 0usize;
    let mut inner = String::new();
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '{' => {
                depth += 1;
                if depth > 1 {
                    inner.push('{');
                }
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((inner, i + 1));
                }
                inner.push('}');
            }
            ch => inner.push(ch),
        }
        i += 1;
    }
    None
}

/// Reads a script group: `{...}`, a single token (char) or a
/// `\command`. Returns (rendered source of the group, next index).
fn read_script(chars: &[char], start: usize) -> Option<(String, usize)> {
    match chars.get(start) {
        Some('{') => read_group(chars, start),
        Some('\\') => {
            let mut i = start + 1;
            let mut name = String::new();
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                name.push(chars[i]);
                i += 1;
            }
            if name.is_empty() {
                None
            } else {
                Some((format!("\\{name}"), i))
            }
        }
        Some(&ch) => Some((ch.to_string(), start + 1)),
        None => None,
    }
}

/// Converts LaTeX-ish math source to display text: `\frac{a}{b}`
/// becomes `a⁄b` (fraction slash; parenthesised when either side
/// is complex), `\sqrt{x}` becomes `√x`, Greek/symbol commands
/// become Unicode, `^x`/`_x` become Unicode super/subscripts when
/// every character has one (otherwise kept as `^(x)`/`_(x)`),
/// `\left(…\right)` loses its sizing commands, and `\label{…}` is
/// dropped (the label is stored on the block, not displayed).
pub fn render_math_preview(src: &str) -> String {
    // Size cap: pathological inputs degrade to (truncated) source
    // text instead of unbounded recursive rendering.
    if src.len() > 65_536 {
        return src.chars().take(65_536).collect();
    }
    // A trailing \label{...} is block metadata, not display text.
    render_math_inner(strip_math_label(src), 0)
}

fn render_math_inner(src: &str, depth: usize) -> String {
    if depth > 32 {
        return src.to_owned();
    }
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' {
            // Command name.
            let mut j = i + 1;
            let mut name = String::new();
            while j < chars.len() && chars[j].is_ascii_alphabetic() {
                name.push(chars[j]);
                j += 1;
            }
            if name.is_empty() {
                // Escaped punctuation (\%, \{, \\, ...): literal char.
                if let Some(&next) = chars.get(j) {
                    out.push(next);
                    i = j + 1;
                } else {
                    i = j;
                }
                continue;
            }
            match name.as_str() {
                "frac" | "dfrac" | "tfrac" | "binom" => {
                    if let Some((num, after_num)) = read_group(&chars, j)
                        && let Some((den, after_den)) = read_group(&chars, after_num)
                    {
                        let num_r = render_math_inner(&num, depth + 1);
                        let den_r = render_math_inner(&den, depth + 1);
                        let complex = |s: &str| {
                            s.trim().chars().count() > 3
                                || s.contains([' ', '+', '-', '=', '/', '\u{2215}'])
                        };
                        if name == "binom" {
                            out.push_str(&format!("({num_r} choose {den_r})"));
                        } else if complex(&num_r) || complex(&den_r) {
                            out.push_str(&format!("({num_r})\u{2215}({den_r})"));
                        } else {
                            out.push_str(&format!("{num_r}\u{2215}{den_r}"));
                        }
                        i = after_den;
                        continue;
                    }
                    if chars.get(j) == Some(&'{') {
                        // Unclosed group: the rest of the input is
                        // literal — rescanning it per command is
                        // quadratic on crafted broken math.
                        out.push_str(&chars[j..].iter().collect::<String>());
                        break;
                    }
                    out.push_str(&format!("\\{name}"));
                    i = j;
                }
                "sqrt" => {
                    // Optional [root] then the group.
                    let mut k = j;
                    let mut root: Option<String> = None;
                    if chars.get(k) == Some(&'[') {
                        let mut bracket_depth = 0usize;
                        let mut inner = String::new();
                        while k < chars.len() {
                            match chars[k] {
                                '[' => {
                                    bracket_depth += 1;
                                    if bracket_depth > 1 {
                                        inner.push('[');
                                    }
                                }
                                ']' => {
                                    bracket_depth -= 1;
                                    if bracket_depth == 0 {
                                        k += 1;
                                        break;
                                    }
                                    inner.push(']');
                                }
                                c => inner.push(c),
                            }
                            k += 1;
                        }
                        root = Some(render_math_inner(&inner, depth + 1));
                    }
                    if chars.get(k) == Some(&'{') && read_group(&chars, k).is_none() {
                        out.push_str(&chars[j..].iter().collect::<String>());
                        break;
                    }
                    if let Some((inner, after)) = read_group(&chars, k) {
                        let inner_r = render_math_inner(&inner, depth + 1);
                        let complex = inner_r.trim().chars().count() > 3
                            || inner_r.contains([' ', '+', '-', '=']);
                        match (&root, complex) {
                            (Some(r), true) => out.push_str(&format!("\u{221a}[{r}]({inner_r})")),
                            (Some(r), false) => out.push_str(&format!("\u{221a}[{r}]{inner_r}")),
                            (None, true) => out.push_str(&format!("\u{221a}({inner_r})")),
                            (None, false) => out.push_str(&format!("\u{221a}{inner_r}")),
                        }
                        i = after;
                        continue;
                    }
                    out.push_str("\\sqrt");
                    i = j;
                }
                "left" | "right" => {
                    // Sizing commands vanish; the delimiter that
                    // follows is emitted by the main loop (`.` for
                    // invisible delimiters is dropped there).
                    i = j;
                }
                "label" | "tag" => {
                    // Metadata: consumes its group, renders nothing.
                    i = match read_group(&chars, j) {
                        Some((_, after)) => after,
                        None => j,
                    };
                }
                "hat" | "widehat" | "bar" | "overline" | "vec" | "tilde" | "widetilde" | "dot"
                | "ddot" | "acute" | "grave" | "check" | "breve" | "mathring" | "underline" => {
                    // Accent the group's first character with the
                    // combining mark (multi-char groups keep the
                    // rest plain after it).
                    if let Some((inner, after)) = read_group(&chars, j) {
                        let mark = match name.as_str() {
                            "hat" | "widehat" => "\u{0302}",
                            "bar" | "overline" => "\u{0305}",
                            "vec" => "\u{20d7}",
                            "tilde" | "widetilde" => "\u{0303}",
                            "dot" => "\u{0307}",
                            "ddot" => "\u{0308}",
                            "acute" => "\u{0301}",
                            "grave" => "\u{0300}",
                            "check" => "\u{030c}",
                            "breve" => "\u{0306}",
                            "mathring" => "\u{030a}",
                            _ => "\u{0332}",
                        };
                        let rendered = render_math_inner(&inner, depth + 1);
                        let mut cs = rendered.chars();
                        if let Some(first) = cs.next() {
                            out.push(first);
                            out.push_str(mark);
                            out.push_str(cs.as_str());
                        }
                        i = after;
                        continue;
                    }
                    out.push_str(&format!("\\{name}"));
                    i = j;
                }
                "text" | "mathrm" | "mathbf" | "mathit" | "operatorname" | "textbf" | "textit" => {
                    if let Some((inner, after)) = read_group(&chars, j) {
                        out.push_str(&inner);
                        i = after;
                        continue;
                    }
                    out.push_str(&format!("\\{name}"));
                    i = j;
                }
                _ => {
                    if let Some(sym) = symbol(&name) {
                        out.push_str(sym);
                    } else {
                        // Unknown command: keep it readable rather
                        // than dropping information.
                        out.push('\\');
                        out.push_str(&name);
                    }
                    i = j;
                }
            }
            continue;
        }
        if ch == '^' || ch == '_' {
            let (map, open, close): (fn(char) -> Option<char>, char, char) = if ch == '^' {
                (superscript_char, '(', ')')
            } else {
                (subscript_char, '(', ')')
            };
            if let Some((script, after)) = read_script(&chars, i + 1) {
                let rendered = render_math_inner(&script, depth + 1);
                // Map what has a super/subscript form and pass the
                // rest through (\pi has none, but `i` in `i\pi`
                // does) — only fall back to `^(…)` when nothing maps.
                let any_mapped = rendered.chars().any(|c| map(c).is_some());
                let mapped: Option<String> =
                    any_mapped.then(|| rendered.chars().map(|c| map(c).unwrap_or(c)).collect());
                match mapped {
                    Some(m) if !m.is_empty() => out.push_str(&m),
                    // A single symbol (e.g. \dagger) has no Unicode
                    // super/subscript form: keep it bare.
                    _ if rendered.chars().count() == 1 => out.push_str(&rendered),
                    _ => out.push_str(&format!("{ch}{open}{rendered}{close}")),
                }
                i = after;
                continue;
            }
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '.' && (out.ends_with('\u{2215}') || out.ends_with('(')) {
            // `\left.` invisible delimiter remnant: vanish.
            i += 1;
            continue;
        }
        if ch == '{' || ch == '}' {
            // Bare grouping braces are invisible in math.
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Removes a trailing `\label{name}` (and surrounding whitespace)
/// from math block source; the label itself is block metadata
/// (see `Block::equation_label`).
pub fn strip_math_label(src: &str) -> &str {
    let trimmed = src.trim_end();
    if trimmed.ends_with('}')
        && let Some(pos) = trimmed.rfind("\\label{")
    {
        let inner = &trimmed[pos + "\\label{".len()..trimmed.len() - 1];
        if !inner.contains('}') {
            return trimmed[..pos].trim_end();
        }
    }
    trimmed
}

/// Extracts `\label{name}` from math source, when present.
pub fn math_label(src: &str) -> Option<String> {
    let start = src.find("\\label{")? + "\\label{".len();
    let end = src[start..].find('}')? + start;
    let label = src[start..end].trim();
    (!label.is_empty()).then(|| label.to_owned())
}

/// Renders a Mermaid flowchart/graph source as aligned text:
///
/// ```text
/// graph TD
///   A[Start] --> B{Decision}
///   B -->|yes| C[Done]
/// ```
/// becomes
/// ```text
/// Start ──▶ Decision
/// Decision ──yes▶ Done
/// ```
///
/// Only the common flowchart edge forms are understood; node
/// declarations without edges render as their label, sequence
/// diagrams and other Mermaid types pass through line-by-line with
/// arrows normalised. This is a readable preview, not a layout
/// engine — the source remains canonical and editable.
pub fn render_diagram_preview(src: &str) -> String {
    if src.len() > 65_536 {
        return src.chars().take(65_536).collect();
    }
    // First pass: node id -> label (`A[Start]` defines A = "Start"),
    // so bare ids on later lines (`B --> A`) show their labels.
    let mut labels: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for raw in src.lines() {
        collect_node_labels(raw.trim(), &mut labels);
    }
    let mut out_lines: Vec<String> = Vec::new();
    for raw in src.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        // Header lines (graph TD, flowchart LR, sequenceDiagram...)
        // have no edges and are not nodes: skip a leading one.
        let first_word = line.split_whitespace().next().unwrap_or("");
        if out_lines.is_empty()
            && matches!(
                first_word,
                "graph"
                    | "flowchart"
                    | "sequenceDiagram"
                    | "classDiagram"
                    | "stateDiagram-v2"
                    | "erDiagram"
                    | "gantt"
                    | "pie"
                    | "mindmap"
                    | "timeline"
            )
        {
            continue;
        }
        out_lines.push(render_diagram_line(line, &labels));
    }
    if out_lines.is_empty() {
        // e.g. a header-only or empty diagram.
        return src.trim().to_owned();
    }
    out_lines.join("\n")
}

/// Scans one line for `id[label]` / `id(label)` / `id{label}`
/// (including doubled openers) and records id -> label.
fn collect_node_labels(line: &str, labels: &mut std::collections::HashMap<String, String>) {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if (chars[i].is_alphanumeric() || chars[i] == '_') && i + 1 < chars.len() {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let id: String = chars[start..i].iter().collect();
            if matches!(chars.get(i), Some('[' | '(' | '{')) {
                let open = chars[i];
                let close = match open {
                    '[' => ']',
                    '(' => ')',
                    _ => '}',
                };
                let mut j = i + 1;
                let mut doubled = false;
                if chars.get(j) == Some(&open) {
                    doubled = true;
                    j += 1;
                }
                let mut depth = 1usize;
                let mut inner = String::new();
                while j < chars.len() {
                    if chars[j] == close {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    } else if chars[j] == open {
                        depth += 1;
                    }
                    inner.push(chars[j]);
                    j += 1;
                }
                if depth == 0 {
                    let label = inner.trim().trim_matches(['(', '[', '{']);
                    let label = label.trim_end_matches([']', ')', '}']).trim();
                    if !label.is_empty() && label != id {
                        labels.insert(id, label.to_owned());
                    }
                    i = j + 1;
                    if doubled && chars.get(i) == Some(&close) {
                        i += 1;
                    }
                    continue;
                }
            }
            continue;
        }
        i += 1;
    }
}

fn render_diagram_line(line: &str, labels: &std::collections::HashMap<String, String>) -> String {
    // Edge operators, longest first so `---->` wins over `-->`.
    const ARROWS: &[(&str, &str)] = &[
        // Strictly longest-first: a shorter operator must never
        // partially consume a longer one.
        ("<--->", " ◀───▶ "),
        ("---->", " ────▶ "),
        ("<-->", " ◀──▶ "),
        ("===>", " ══▶ "),
        ("-.->", " ┄┄▶ "),
        ("==>", " ══▶ "),
        ("-->", " ──▶ "),
        ("---", " ─── "),
        ("-.-", " ┄┄┄ "),
        ("===", " ═══ "),
        ("~~~", " ~~~ "),
        ("->>", " ──▶ "),
        ("->", " ──▶ "),
        ("--", " ── "),
    ];
    let mut text = line.to_owned();
    // Labelled edges first: `-->|yes|`, `-->|yes|`, and the
    // `-- yes -->` spelling all become ` ──yes▶ ` with the label
    // glued between the shaft and the head.
    text = replace_labelled_edges(&text, "-->", "\u{2500}\u{2500}", "\u{25b6}");
    text = replace_labelled_edges(&text, "==>", "\u{2550}\u{2550}", "\u{25b6}");
    text = text.replace("-- ", " --\u{0004}"); // marker for the spaced form below
    // `-- label -->` was rewritten to ` --<label> -->` by the marker
    // pass only when it directly precedes an arrow; do it simply:
    text = spaced_edge_labels(&text);
    for (op, replacement) in ARROWS {
        if text.contains(op) {
            text = text.replace(op, replacement);
        }
    }
    // Collapse the double spaces left around replaced arrows.
    clean_node_syntax(text.trim_end_matches(';'), labels)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `A -->|yes| B` -> `A ──yes▶ B` (for the given arrow operator).
fn replace_labelled_edges(text: &str, arrow: &str, shaft: &str, head: &str) -> String {
    let mut out = text.to_owned();
    let mut search_from = 0usize;
    while let Some(rel_pos) = out[search_from..].find(arrow) {
        let pos = search_from + rel_pos;
        let after = &out[pos + arrow.len()..];
        if !after.starts_with('|') {
            // Unlabelled arrow: keep scanning past it (a later
            // labelled edge on the same line must still rewrite).
            search_from = pos + arrow.len();
            continue;
        }
        let Some(rel_end) = after[1..].find('|') else {
            search_from = pos + arrow.len();
            continue;
        };
        let label = &after[1..1 + rel_end];
        let inserted_len = 1 + shaft.len() + label.len() + head.len() + 1;
        let mut rebuilt = String::with_capacity(out.len());
        rebuilt.push_str(&out[..pos]);
        rebuilt.push_str(&format!(" {shaft}{label}{head} "));
        rebuilt.push_str(&after[1 + rel_end + 1..]);
        out = rebuilt;
        search_from = pos + inserted_len;
    }
    out
}

/// `-- label -->` -> ` ──label▶ ` (spaced-label edge spelling).
fn spaced_edge_labels(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("--\u{0004}") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        let Some(rel_end) = after.find(" -->") else {
            out.push_str("-- ");
            rest = after;
            continue;
        };
        let label = after[..rel_end].trim();
        out.push_str(&format!(" \u{2500}\u{2500}{label}\u{25b6} "));
        rest = &after[rel_end + " -->".len()..];
    }
    out.push_str(rest);
    out.replace('\u{0004}', "")
}

/// Strips Mermaid node shape syntax anywhere in a segment:
/// `A[Text]`, `A(Text)`, `A{Text}`, `A((Text))`, `A[[Text]]`,
/// `A[(Text)]` all become `Text`; a bare trailing `:::` class
/// annotation is dropped.
fn clean_node_syntax(segment: &str, labels: &std::collections::HashMap<String, String>) -> String {
    let chars: Vec<char> = segment.chars().collect();
    let mut out = String::with_capacity(segment.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        // Bare node id with a known label -> the label (only when
        // not followed by shape syntax; that case is the bracket
        // arm below, whose look-behind sees the id in `out`).
        if (ch.is_alphanumeric() || ch == '_')
            && !out
                .chars()
                .last()
                .is_some_and(|c: char| c.is_alphanumeric() || c == '_')
        {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let id: String = chars[start..i].iter().collect();
            if matches!(chars.get(i), Some('[' | '(' | '{')) {
                out.push_str(&id);
            } else if let Some(label) = labels.get(&id) {
                out.push_str(label);
            } else {
                out.push_str(&id);
            }
            continue;
        }
        match ch {
            '[' | '(' | '{' => {
                // Look back: node syntax starts after an id (alnum/_)
                // and the closer must match. Collect the inner text.
                let prev_is_id = out
                    .chars()
                    .last()
                    .is_some_and(|c: char| c.is_alphanumeric() || c == '_');
                if prev_is_id {
                    // Drop the trailing id from out.
                    while out
                        .chars()
                        .last()
                        .is_some_and(|c: char| c.is_alphanumeric() || c == '_')
                    {
                        out.pop();
                    }
                    let open = ch;
                    let close = match open {
                        '[' => ']',
                        '(' => ')',
                        _ => '}',
                    };
                    // Skip doubled openers ((, [[) and [( forms.
                    let mut j = i + 1;
                    let mut doubled = false;
                    if j < chars.len() && chars[j] == open {
                        doubled = true;
                        j += 1;
                    }
                    let mut depth = 1usize;
                    let mut inner = String::new();
                    while j < chars.len() {
                        if chars[j] == close {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        } else if chars[j] == open {
                            depth += 1;
                        }
                        inner.push(chars[j]);
                        j += 1;
                    }
                    // `(label)` in [(label)] keeps inner parens out.
                    let inner = inner.trim().trim_matches(['(', '[', '{']);
                    let inner = inner.trim_end_matches([']', ')', '}']);
                    out.push_str(inner.trim());
                    i = if j < chars.len() { j + 1 } else { j };
                    if doubled && chars.get(i) == Some(&close) {
                        i += 1;
                    }
                    continue;
                }
                out.push(ch);
                i += 1;
            }
            ':' if chars[i..].starts_with(&[':', ':', ':']) => {
                // `:::class` annotation: drop to end of the token.
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
            }
            '\u{0004}' => i += 1,
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_preview_fractions_and_roots() {
        assert_eq!(render_math_preview(r"\frac{1}{2}"), "1\u{2215}2");
        assert_eq!(
            render_math_preview(r"\frac{a+b}{c+d}"),
            "(a+b)\u{2215}(c+d)"
        );
        assert_eq!(render_math_preview(r"\sqrt{x}"), "\u{221a}x");
        assert_eq!(render_math_preview(r"\sqrt{x+1}"), "\u{221a}(x+1)");
        assert_eq!(render_math_preview(r"\sqrt[3]{x}"), "\u{221a}[3]x");
        assert_eq!(
            render_math_preview(r"E = \frac{-b \pm \sqrt{b^2-4ac}}{2a}"),
            "E = (-b \u{00b1} \u{221a}(b\u{00b2}-4ac))\u{2215}(2a)"
        );
    }

    #[test]
    fn math_preview_symbols_scripts_and_labels() {
        assert_eq!(
            render_math_preview(r"\alpha + \beta"),
            "\u{03b1} + \u{03b2}"
        );
        assert_eq!(render_math_preview("x^2 + y_i"), "x\u{00b2} + y\u{1d62}");
        assert_eq!(render_math_preview(r"x^{\dagger}"), "x\u{2020}");
        assert_eq!(
            render_math_preview(r"\sum_{i=1}^{n} i"),
            "\u{2211}\u{1d62}\u{208c}\u{2081}\u{207f} i"
        );
        assert_eq!(
            render_math_preview(r"e^{i\pi} + 1 = 0"),
            "e\u{2071}\u{03c0} + 1 = 0"
        );
        assert_eq!(render_math_preview(r"\left( x \right]"), "( x ]");
        assert_eq!(render_math_preview(r"a \label{eq:x}"), "a");
        assert_eq!(math_label(r"a+b \label{eq:x}"), Some("eq:x".into()));
        assert_eq!(math_label("a+b"), None);
        // Unknown commands survive.
        assert!(render_math_preview(r"\unknowncmd{x}").contains("unknowncmd"));
    }

    #[test]
    fn diagram_preview_edges_and_nodes() {
        let src = "graph TD\n    A[Start] --> B{Decision}\n    B -->|yes| C[Done]\n    B -->|no| A";
        let out = render_diagram_preview(src);
        assert_eq!(
            out,
            "Start \u{2500}\u{2500}\u{25b6} Decision\nDecision \u{2500}\u{2500}yes\u{25b6} Done\nDecision \u{2500}\u{2500}no\u{25b6} Start"
        );
    }

    #[test]
    fn diagram_preview_misc() {
        assert_eq!(render_diagram_preview("A((Circle))"), "Circle");
        assert_eq!(render_diagram_preview(""), "");
        assert_eq!(render_diagram_preview("graph TD"), "graph TD");
        let seq = "sequenceDiagram\nAlice->>Bob: hello";
        assert!(render_diagram_preview(seq).contains("Alice"));
    }
}
