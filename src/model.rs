//! Core document model shared by the extractor, layout engine and UI.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpanStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub code: bool,
    pub link: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: SpanStyle,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: SpanStyle::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Heading(u8),
    Paragraph,
    ListItem { ordered: bool, number: u32, depth: u8 },
    Quote,
    Code,
    Rule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    pub spans: Vec<Span>,
}

impl Block {
    pub fn new(kind: BlockKind, spans: Vec<Span>) -> Self {
        Self { kind, spans }
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            kind: BlockKind::Paragraph,
            spans: vec![Span::plain(text)],
        }
    }

    /// Text of the block, without list markers or quote prefixes.
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageStats {
    /// Bytes of HTML (or plain text) received from the network or disk.
    pub source_bytes: usize,
    /// Bytes of readable text after extraction.
    pub text_bytes: usize,
    pub text_chars: usize,
    pub load_ms: u64,
    pub status: u16,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub blocks: Vec<Block>,
    /// Resolved link targets. `SpanStyle::link` indexes into this vector.
    pub links: Vec<String>,
    pub stats: PageStats,
}

impl Page {
    pub fn new(url: impl Into<String>, title: impl Into<String>, blocks: Vec<Block>, links: Vec<String>) -> Self {
        let mut text_bytes = 0;
        let mut text_chars = 0;
        for block in &blocks {
            for span in &block.spans {
                text_bytes += span.text.len();
                text_chars += span.text.chars().count();
            }
        }
        let mut title = title.into().trim().to_string();
        if title.is_empty() {
            title = "Untitled page".to_string();
        }
        Self {
            url: url.into(),
            title,
            stats: PageStats {
                source_bytes: 0,
                text_bytes,
                text_chars,
                load_ms: 0,
                status: 200,
            },
            blocks,
            links,
        }
    }

    /// Build a friendly in-app error / notice page.
    pub fn notice(url: &str, heading: &str, message: &str) -> Self {
        let blocks = vec![
            Block::new(BlockKind::Heading(1), vec![Span::plain(heading)]),
            Block::new(BlockKind::Paragraph, vec![Span::plain(message)]),
            Block::new(BlockKind::Rule, vec![]),
            Block::new(
                BlockKind::Paragraph,
                vec![Span {
                    text: "Press the Open button in the toolbar to try this address in your default browser, or edit the address above.".to_string(),
                    style: SpanStyle::default(),
                }],
            ),
        ];
        let mut page = Page::new(url, heading, blocks, vec![]);
        page.stats.status = 0;
        page.stats.text_bytes = heading.len() + message.len();
        page
    }

    /// Build a page from a plain-text response (JSON, source code, .txt files).
    pub fn plain_text(url: &str, title: &str, text: &str) -> Self {
        let trimmed = text.trim_matches(['\r', '\n']);
        let blocks = if trimmed.trim().is_empty() {
            vec![Block::new(BlockKind::Paragraph, vec![Span::plain("(empty document)")])]
        } else {
            vec![Block::new(
                BlockKind::Code,
                vec![Span {
                    text: trimmed.to_string(),
                    style: SpanStyle {
                        code: true,
                        ..Default::default()
                    },
                }],
            )]
        };
        Page::new(url, title, blocks, vec![])
    }

    /// Plain-text rendering used by `--dump` and tests.
    pub fn plain_text_dump(&self) -> String {
        let mut out = String::new();
        for block in &self.blocks {
            match block.kind {
                BlockKind::Heading(_) => {
                    out.push_str(&block.text());
                    out.push_str("\n\n");
                }
                BlockKind::Paragraph => {
                    out.push_str(&block.text());
                    out.push_str("\n\n");
                }
                BlockKind::ListItem { ordered, number, .. } => {
                    if ordered {
                        out.push_str(&format!("{number}. "));
                    } else {
                        out.push_str("• ");
                    }
                    out.push_str(&block.text());
                    out.push('\n');
                }
                BlockKind::Quote => {
                    out.push_str("> ");
                    out.push_str(&block.text());
                    out.push_str("\n\n");
                }
                BlockKind::Code => {
                    out.push_str(&block.text());
                    out.push_str("\n\n");
                }
                BlockKind::Rule => {}
            }
        }
        out.trim_end().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_stats_count_visible_text() {
        let page = Page::new(
            "https://example.com/",
            "  Example  ",
            vec![
                Block::plain("Hello world"),
                Block::new(BlockKind::Heading(2), vec![Span::plain("Title")]),
            ],
            vec![],
        );
        assert_eq!(page.title, "Example");
        assert_eq!(page.stats.text_chars, "Hello worldTitle".chars().count());
        assert_eq!(page.stats.text_bytes, "Hello worldTitle".len());
        assert_eq!(page.plain_text_dump(), "Hello world\n\nTitle");
    }

    #[test]
    fn untitled_pages_get_a_fallback_title() {
        let page = Page::new("https://example.com/", "   ", vec![], vec![]);
        assert_eq!(page.title, "Untitled page");
    }
}
