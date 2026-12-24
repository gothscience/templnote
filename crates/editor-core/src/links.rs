//! Typed link targets: the canonical string stored in
//! `InlineSpan.link` is one of
//!   `page:<page_id>`                      (`LinkTarget::Page`)
//!   `page:<page_id>#block:<block_id>`     (`LinkTarget::PageBlock`)
//!   `wiki:<title>`                        (unresolved `[[Title]]`)
//!   `attachment:<attachment_id>`
//!   `cite:<bibliography key>`
//!   anything else                         (`LinkTarget::External`)
//! Keeping the storage format a plain string means old documents
//! (URL-only links) and external links keep working unchanged; the
//! scheme prefix is what makes a link *internal*.

/// A parsed link target. `Wiki` carries a page *title* (from
/// `[[Title]]` markdown) that resolvers match against page titles
/// at navigation/index time.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LinkTarget {
    External(String),
    Page(String),
    PageBlock { page: String, block: String },
    Wiki(String),
    Attachment(String),
    Citation(String),
}

impl LinkTarget {
    pub fn parse(href: &str) -> Self {
        let href = href.trim();
        if let Some(rest) = href.strip_prefix("page:") {
            if let Some((page, block)) = rest.split_once("#block:")
                && !page.is_empty()
                && !block.is_empty()
            {
                return LinkTarget::PageBlock {
                    page: page.to_owned(),
                    block: block.to_owned(),
                };
            }
            if !rest.is_empty() {
                return LinkTarget::Page(rest.to_owned());
            }
        } else if let Some(rest) = href.strip_prefix("wiki:") {
            if !rest.is_empty() {
                return LinkTarget::Wiki(rest.to_owned());
            }
        } else if let Some(rest) = href.strip_prefix("attachment:") {
            if !rest.is_empty() {
                return LinkTarget::Attachment(rest.to_owned());
            }
        } else if let Some(rest) = href.strip_prefix("cite:")
            && !rest.is_empty()
        {
            return LinkTarget::Citation(rest.to_owned());
        }
        LinkTarget::External(href.to_owned())
    }

    /// Canonical stored form (round-trips through `parse`).
    pub fn href(&self) -> String {
        match self {
            LinkTarget::External(url) => url.clone(),
            LinkTarget::Page(id) => format!("page:{id}"),
            LinkTarget::PageBlock { page, block } => format!("page:{page}#block:{block}"),
            LinkTarget::Wiki(title) => format!("wiki:{title}"),
            LinkTarget::Attachment(id) => format!("attachment:{id}"),
            LinkTarget::Citation(key) => format!("cite:{key}"),
        }
    }

    /// Stable kind tag used by the library link index.
    pub fn kind_name(&self) -> &'static str {
        match self {
            LinkTarget::External(_) => "external",
            LinkTarget::Page(_) => "page",
            LinkTarget::PageBlock { .. } => "page_block",
            LinkTarget::Wiki(_) => "wiki",
            LinkTarget::Attachment(_) => "attachment",
            LinkTarget::Citation(_) => "citation",
        }
    }

    /// Internal targets are resolved inside the library (every
    /// variant except `External`).
    pub fn is_internal(&self) -> bool {
        !matches!(self, LinkTarget::External(_))
    }

    /// Referenced page id, when the target carries one directly.
    pub fn page_id(&self) -> Option<&str> {
        match self {
            LinkTarget::Page(id) => Some(id),
            LinkTarget::PageBlock { page, .. } => Some(page),
            _ => None,
        }
    }

    /// Referenced block id (`PageBlock` only).
    pub fn block_id(&self) -> Option<&str> {
        match self {
            LinkTarget::PageBlock { block, .. } => Some(block),
            _ => None,
        }
    }

    /// The reference as indexed/displayed: page id, wiki title,
    /// attachment id, citation key, or the URL itself.
    pub fn target_ref(&self) -> &str {
        match self {
            LinkTarget::External(url) => url,
            LinkTarget::Page(id) => id,
            LinkTarget::PageBlock { page, .. } => page,
            LinkTarget::Wiki(title) => title,
            LinkTarget::Attachment(id) => id,
            LinkTarget::Citation(key) => key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn href_roundtrips_every_variant() {
        for target in [
            LinkTarget::External("https://example.com/a?b=c".into()),
            LinkTarget::Page("01JXYZ".into()),
            LinkTarget::PageBlock {
                page: "01JXYZ".into(),
                block: "01JABC".into(),
            },
            LinkTarget::Wiki("Quantum Computing".into()),
            LinkTarget::Attachment("01JATT".into()),
            LinkTarget::Citation("einstein1905".into()),
        ] {
            assert_eq!(LinkTarget::parse(&target.href()), target);
        }
    }

    #[test]
    fn plain_urls_and_garbage_stay_external() {
        assert_eq!(
            LinkTarget::parse("https://example.com"),
            LinkTarget::External("https://example.com".into())
        );
        assert_eq!(
            LinkTarget::parse("mailto:a@b.c"),
            LinkTarget::External("mailto:a@b.c".into())
        );
        // Empty scheme payloads degrade to external rather than an
        // internal link to nothing.
        assert!(matches!(
            LinkTarget::parse("page:"),
            LinkTarget::External(_)
        ));
        assert!(!LinkTarget::parse("https://x.y").is_internal());
        assert!(LinkTarget::parse("wiki:Some Page").is_internal());
    }
}
