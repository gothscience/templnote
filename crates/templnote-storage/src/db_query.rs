//! Pure query engine for database views: filtering, sorting, grouping
//! (for Kanban Board / grouped Table), and date bucketing (for Calendar).
//!
//! Shared between the GUI and MCP server so both evaluate identical
//! view semantics without mutating the underlying row order.

use crate::{DatabaseDto, DatabaseViewConfig, FilterOp, PropertyDef, PropertyFilter, RowDto};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// A group of rows sharing a bucket value (e.g. one Board column).
#[derive(Debug, Clone)]
pub struct RowGroup {
    /// Serialized key (`""` for empty/unassigned).
    pub key: String,
    /// Human-readable column header label.
    pub label: String,
    /// Indices into the original `rows` slice.
    pub row_indices: Vec<usize>,
}

/// Output of evaluating a `DatabaseViewConfig` over a database's rows.
#[derive(Debug, Clone, Default)]
pub struct QueryResult {
    /// Row indices matching all filters, ordered by `sorts`.
    pub row_indices: Vec<usize>,
    /// Populated when `group_by` is set (Board view or grouped Table).
    pub groups: Vec<RowGroup>,
    /// Populated when `date_property_id` is set (Calendar view):
    /// `YYYY-MM-DD` → matching row indices.
    pub calendar: BTreeMap<String, Vec<usize>>,
}

/// Evaluates `config` (filters, sorts, group_by, date_property_id)
/// against `rows` using `database.schema`.
pub fn query_rows(database: &DatabaseDto, rows: &[RowDto], config: &DatabaseViewConfig) -> QueryResult {
    let schema_by_id = |id: &str| database.schema.iter().find(|p| p.id == id);

    // 1. Filter
    let mut indices: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            config.filters.iter().all(|f| {
                let prop = schema_by_id(&f.property_id);
                matches_filter(row, prop, f)
            })
        })
        .map(|(i, _)| i)
        .collect();

    // 2. Multi-key sort
    if !config.sorts.is_empty() {
        indices.sort_by(|&a, &b| {
            for sort in &config.sorts {
                let prop = schema_by_id(&sort.property_id);
                let ord = compare_rows(&rows[a], &rows[b], prop, &sort.property_id);
                let ord = if sort.desc { ord.reverse() } else { ord };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.cmp(&b)
        });
    }

    // 3. Group (for Board / grouped Table)
    let groups = if let Some(group_prop_id) = &config.group_by {
        let prop = schema_by_id(group_prop_id);
        build_groups(rows, &indices, prop, group_prop_id)
    } else {
        Vec::new()
    };

    // 4. Calendar bucketing
    let mut calendar: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    if let Some(date_prop_id) = &config.date_property_id {
        let prop = schema_by_id(date_prop_id);
        for &idx in &indices {
            if let Some(day) = extract_date_key(&rows[idx], prop, date_prop_id) {
                calendar.entry(day).or_default().push(idx);
            }
        }
    }

    QueryResult {
        row_indices: indices,
        groups,
        calendar,
    }
}

/// Returns property value for a row, synthesizing `title`, `created_time`,
/// and `updated_time` from the row metadata.
pub fn effective_value(row: &RowDto, prop: Option<&PropertyDef>, prop_id: &str) -> Value {
    match prop.map(|p| p.kind.as_str()) {
        Some("title") => Value::String(row.title.clone()),
        Some("created_time") => Value::from(row.created_at),
        Some("updated_time") => Value::from(row.updated_at),
        _ => row.properties.get(prop_id).cloned().unwrap_or(Value::Null),
    }
}

fn value_as_text(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    }
}

fn is_empty_value(val: &Value) -> bool {
    match val {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(arr) => arr.is_empty(),
        _ => false,
    }
}

fn matches_filter(row: &RowDto, prop: Option<&PropertyDef>, filter: &PropertyFilter) -> bool {
    let val = effective_value(row, prop, &filter.property_id);
    match filter.op {
        FilterOp::IsEmpty => is_empty_value(&val),
        FilterOp::IsNotEmpty => !is_empty_value(&val),
        FilterOp::IsTrue => val.as_bool() == Some(true),
        FilterOp::IsFalse => val.as_bool() != Some(true),
        FilterOp::Eq => {
            if let (Some(a), Some(b)) = (val.as_f64(), filter.value.as_f64()) {
                (a - b).abs() < f64::EPSILON
            } else {
                value_as_text(&val).eq_ignore_ascii_case(&value_as_text(&filter.value))
            }
        }
        FilterOp::Neq => {
            if let (Some(a), Some(b)) = (val.as_f64(), filter.value.as_f64()) {
                (a - b).abs() >= f64::EPSILON
            } else {
                !value_as_text(&val).eq_ignore_ascii_case(&value_as_text(&filter.value))
            }
        }
        FilterOp::Contains => {
            let needle = value_as_text(&filter.value).to_lowercase();
            value_as_text(&val).to_lowercase().contains(&needle)
        }
        FilterOp::NotContains => {
            let needle = value_as_text(&filter.value).to_lowercase();
            !value_as_text(&val).to_lowercase().contains(&needle)
        }
        FilterOp::Includes => {
            let needle = value_as_text(&filter.value);
            match &val {
                Value::Array(arr) => arr
                    .iter()
                    .any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(&needle))),
                Value::String(s) => s.eq_ignore_ascii_case(&needle),
                _ => false,
            }
        }
        FilterOp::Gt | FilterOp::Gte | FilterOp::Lt | FilterOp::Lte => {
            let ord = if let (Some(a), Some(b)) = (val.as_f64(), filter.value.as_f64()) {
                a.partial_cmp(&b).unwrap_or(Ordering::Equal)
            } else {
                value_as_text(&val).cmp(&value_as_text(&filter.value))
            };
            match filter.op {
                FilterOp::Gt => ord == Ordering::Greater,
                FilterOp::Gte => ord != Ordering::Less,
                FilterOp::Lt => ord == Ordering::Less,
                FilterOp::Lte => ord != Ordering::Greater,
                _ => unreachable!(),
            }
        }
    }
}

fn compare_rows(a: &RowDto, b: &RowDto, prop: Option<&PropertyDef>, prop_id: &str) -> Ordering {
    let va = effective_value(a, prop, prop_id);
    let vb = effective_value(b, prop, prop_id);
    let empty_a = is_empty_value(&va);
    let empty_b = is_empty_value(&vb);
    match (empty_a, empty_b) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    match prop.map(|p| p.kind.as_str()) {
        Some("number" | "created_time" | "updated_time") => {
            let na = va.as_f64().unwrap_or(0.0);
            let nb = vb.as_f64().unwrap_or(0.0);
            na.partial_cmp(&nb).unwrap_or(Ordering::Equal)
        }
        Some("checkbox") => {
            let ba = va.as_bool().unwrap_or(false);
            let bb = vb.as_bool().unwrap_or(false);
            bb.cmp(&ba)
        }
        _ => value_as_text(&va)
            .to_lowercase()
            .cmp(&value_as_text(&vb).to_lowercase()),
    }
}

fn build_groups(
    rows: &[RowDto],
    indices: &[usize],
    prop: Option<&PropertyDef>,
    prop_id: &str,
) -> Vec<RowGroup> {
    let mut order: Vec<String> = Vec::new();
    let mut buckets: BTreeMap<String, Vec<usize>> = BTreeMap::new();

    // Seed known options first so Board columns always appear even when empty.
    if let Some(p) = prop {
        match p.kind.as_str() {
            "select" | "multi_select" | "status" => {
                for opt in &p.options {
                    if !buckets.contains_key(opt) {
                        order.push(opt.clone());
                        buckets.insert(opt.clone(), Vec::new());
                    }
                }
            }
            "checkbox" => {
                for key in ["false", "true"] {
                    order.push(key.to_owned());
                    buckets.insert(key.to_owned(), Vec::new());
                }
            }
            _ => {}
        }
    }

    let mut unassigned: Vec<usize> = Vec::new();
    for &idx in indices {
        let val = effective_value(&rows[idx], prop, prop_id);
        match prop.map(|p| p.kind.as_str()) {
            Some("multi_select") => {
                let items: Vec<String> = val
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                if items.is_empty() {
                    unassigned.push(idx);
                } else {
                    for key in items {
                        if !buckets.contains_key(&key) {
                            order.push(key.clone());
                        }
                        buckets.entry(key).or_default().push(idx);
                    }
                }
            }
            Some("checkbox") => {
                let key = if val.as_bool() == Some(true) {
                    "true"
                } else {
                    "false"
                };
                buckets.entry(key.to_owned()).or_default().push(idx);
            }
            _ => {
                let key = value_as_text(&val).trim().to_owned();
                if key.is_empty() {
                    unassigned.push(idx);
                } else {
                    if !buckets.contains_key(&key) {
                        order.push(key.clone());
                    }
                    buckets.entry(key).or_default().push(idx);
                }
            }
        }
    }

    let mut out: Vec<RowGroup> = Vec::new();
    if !unassigned.is_empty()
        || matches!(
            prop.map(|p| p.kind.as_str()),
            Some("select" | "multi_select" | "status")
        )
    {
        out.push(RowGroup {
            key: String::new(),
            label: "No value".to_owned(),
            row_indices: unassigned,
        });
    }
    for key in order {
        let label = match (prop.map(|p| p.kind.as_str()), key.as_str()) {
            (Some("checkbox"), "true") => "Checked".to_owned(),
            (Some("checkbox"), "false") => "Unchecked".to_owned(),
            _ => key.clone(),
        };
        out.push(RowGroup {
            row_indices: buckets.remove(&key).unwrap_or_default(),
            key,
            label,
        });
    }
    out
}

fn extract_date_key(row: &RowDto, prop: Option<&PropertyDef>, prop_id: &str) -> Option<String> {
    let val = effective_value(row, prop, prop_id);
    match prop.map(|p| p.kind.as_str()) {
        Some("created_time" | "updated_time") => {
            let ms = val.as_i64()?;
            let secs = ms.div_euclid(1000);
            let (y, m, d, _, _, _) = crate::civil_from_unix(secs);
            Some(format!("{y:04}-{m:02}-{d:02}"))
        }
        _ => {
            let s = val.as_str()?.trim();
            if s.len() >= 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' {
                Some(s[..10].to_owned())
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DatabaseViewConfig, FilterOp, PropertyDef, PropertyFilter, PropertySort};
    use serde_json::json;
    use std::collections::BTreeMap;

    fn sample_db() -> DatabaseDto {
        DatabaseDto {
            id: "db1".into(),
            page_id: "p0".into(),
            title: "Tasks".into(),
            schema: vec![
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
                    options: vec!["Todo".into(), "Doing".into(), "Done".into()],
                    target_database_id: None,
                },
                PropertyDef {
                    id: "prio".into(),
                    name: "Priority".into(),
                    kind: "number".into(),
                    options: vec![],
                    target_database_id: None,
                },
                PropertyDef {
                    id: "due".into(),
                    name: "Due".into(),
                    kind: "date".into(),
                    options: vec![],
                    target_database_id: None,
                },
                PropertyDef {
                    id: "tags".into(),
                    name: "Tags".into(),
                    kind: "multi_select".into(),
                    options: vec!["bug".into(), "ui".into()],
                    target_database_id: None,
                },
            ],
            created_at: 0,
            updated_at: 0,
        }
    }

    fn make_row(id: &str, title: &str, props: &[(&str, Value)]) -> RowDto {
        let mut map = BTreeMap::new();
        for (k, v) in props {
            map.insert((*k).to_owned(), v.clone());
        }
        RowDto {
            page_id: id.into(),
            parent_id: Some("p0".into()),
            title: title.into(),
            properties: map,
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_000_000,
        }
    }

    #[test]
    fn filter_sort_group_and_calendar() {
        let db = sample_db();
        let rows = vec![
            make_row("r1", "Beta", &[("status", json!("Todo")), ("prio", json!(2)), ("due", json!("2026-12-28")), ("tags", json!(["ui"]))]),
            make_row("r2", "Alpha", &[("status", json!("Done")), ("prio", json!(1)), ("due", json!("2026-12-27")), ("tags", json!(["bug"]))]),
            make_row("r3", "Gamma", &[("status", json!("Todo")), ("prio", json!(5)), ("due", json!("2026-12-28")), ("tags", json!(["bug", "ui"]))]),
        ];

        let cfg = DatabaseViewConfig {
            filters: vec![PropertyFilter {
                property_id: "status".into(),
                op: FilterOp::Neq,
                value: json!("Done"),
            }],
            sorts: vec![PropertySort {
                property_id: "prio".into(),
                desc: true,
            }],
            group_by: Some("status".into()),
            date_property_id: Some("due".into()),
            ..Default::default()
        };
        let res = query_rows(&db, &rows, &cfg);
        assert_eq!(res.row_indices, vec![2, 0]);
        assert_eq!(res.calendar.get("2026-12-28"), Some(&vec![2, 0]));
        let todo_group = res.groups.iter().find(|g| g.key == "Todo").unwrap();
        assert_eq!(todo_group.row_indices, vec![2, 0]);

        let tag_cfg = DatabaseViewConfig {
            filters: vec![PropertyFilter {
                property_id: "tags".into(),
                op: FilterOp::Includes,
                value: json!("bug"),
            }],
            ..Default::default()
        };
        assert_eq!(query_rows(&db, &rows, &tag_cfg).row_indices, vec![1, 2]);
    }
}
