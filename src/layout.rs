//! Reader typography and line-breaking layout.
//!
//! This module knows nothing about Win32 or GDI. It asks a [`Measurer`] for
//! glyph widths/heights and produces absolute pixel positions for every run of
//! styled text. That keeps the wrapping logic fully unit-testable.

use crate::model::{Block, BlockKind, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StyleKey {
    pub px: i32,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub underline: bool,
    pub link: bool,
}

impl StyleKey {
    pub fn new(px: i32, bold: bool, italic: bool, mono: bool) -> Self {
        Self {
            px: px.max(1),
            bold,
            italic,
            mono,
            underline: false,
            link: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontMetrics {
    pub width: i32,
    pub ascent: i32,
    pub descent: i32,
}

pub trait Measurer {
    fn measure(&mut self, text: &str, style: StyleKey) -> FontMetrics;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutKind {
    Heading(u8),
    Paragraph,
    ListItem { ordered: bool, depth: u8 },
    Quote,
    Code,
    Rule,
}

#[derive(Debug, Clone)]
pub struct PlacedRun {
    pub x: i32,
    pub width: i32,
    pub line_top: i32,
    pub line_height: i32,
    pub baseline_y: i32,
    pub ascent: i32,
    pub text: String,
    pub style: StyleKey,
    pub link: Option<usize>,
}

impl PlacedRun {
    pub fn text_top(&self) -> i32 {
        self.baseline_y - self.ascent
    }

    pub fn hit(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.line_top && y < self.line_top + self.line_height
    }
}

#[derive(Debug, Clone)]
pub struct LayoutBlock {
    pub kind: LayoutKind,
    pub top: i32,
    pub bottom: i32,
    pub content_x: i32,
    pub content_w: i32,
    pub runs: Vec<PlacedRun>,
    pub marker: Option<PlacedRun>,
    pub rule_y: Option<i32>,
    pub quote_bar_x: Option<i32>,
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub viewport_width: i32,
    pub content_height: i32,
    pub content_x: i32,
    pub content_w: i32,
    pub blocks: Vec<LayoutBlock>,
}

fn sc(logical: f64, scale: f64) -> i32 {
    (logical * scale).round() as i32
}

pub fn logical_px(logical: f64, scale: f64) -> i32 {
    (logical * scale).round().max(1.0) as i32
}

pub fn heading_logical_size(level: u8) -> f64 {
    match level {
        1 => 34.0,
        2 => 27.0,
        3 => 22.0,
        4 => 19.0,
        5 => 17.0,
        _ => 16.0,
    }
}

fn leading_for(style: StyleKey) -> i32 {
    ((style.px as f64 * 0.22).round() as i32).max(2)
}

fn body_style(scale: f64) -> StyleKey {
    StyleKey::new(logical_px(16.0, scale), false, false, false)
}

fn resolve_span(span: &Span, kind: BlockKind, force_mono: bool, scale: f64) -> StyleKey {
    let heading = match kind {
        BlockKind::Heading(level) => Some(level),
        _ => None,
    };
    let logical = match heading {
        Some(level) => heading_logical_size(level),
        None if span.style.code || force_mono => 14.0,
        None => 16.0,
    };
    let px = logical_px(logical, scale);
    StyleKey {
        px,
        bold: span.style.bold || heading.is_some(),
        italic: span.style.italic,
        mono: span.style.code || force_mono,
        underline: span.style.underline,
        link: span.style.link.is_some(),
    }
}

fn empty_line_height(measurer: &mut dyn Measurer, style: StyleKey) -> i32 {
    let m = measurer.measure(" ", style);
    m.ascent + m.descent + leading_for(style)
}

struct LineBuf {
    runs: Vec<PlacedRun>,
    x: i32,
    start_x: i32,
    ascent: i32,
    descent: i32,
    leading: i32,
    has_content: bool,
}

impl LineBuf {
    fn new(start_x: i32) -> Self {
        Self {
            runs: Vec::new(),
            x: start_x,
            start_x,
            ascent: 0,
            descent: 0,
            leading: 0,
            has_content: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        text: String,
        width: i32,
        ascent: i32,
        descent: i32,
        leading: i32,
        style: StyleKey,
        link: Option<usize>,
    ) {
        self.runs.push(PlacedRun {
            x: self.x,
            width,
            line_top: 0,
            line_height: 0,
            baseline_y: 0,
            ascent,
            text,
            style,
            link,
        });
        self.x += width;
        self.ascent = self.ascent.max(ascent);
        self.descent = self.descent.max(descent);
        self.leading = self.leading.max(leading);
        self.has_content = true;
    }

    fn finish(&mut self, out: &mut Vec<PlacedRun>, line_top: &mut i32, default_height: i32, force: bool) {
        if !self.has_content {
            if force {
                *line_top += default_height;
            }
            self.x = self.start_x;
            return;
        }
        let line_height = self.ascent + self.descent + self.leading;
        for mut run in self.runs.drain(..) {
            run.line_top = *line_top;
            run.line_height = line_height;
            run.baseline_y = *line_top + self.ascent;
            out.push(run);
        }
        *line_top += line_height;
        self.x = self.start_x;
        self.ascent = 0;
        self.descent = 0;
        self.leading = 0;
        self.has_content = false;
    }
}

#[allow(clippy::too_many_arguments)]
fn break_word(
    word: &str,
    metrics: &FontMetrics,
    style: StyleKey,
    link: Option<usize>,
    leading: i32,
    avail: i32,
    measurer: &mut dyn Measurer,
    line: &mut LineBuf,
    out: &mut Vec<PlacedRun>,
    line_top: &mut i32,
    default_height: i32,
) {
    let mut chunk = String::new();
    let mut chunk_width = 0;
    for ch in word.chars() {
        let mut buf = [0u8; 4];
        let ch_str = ch.encode_utf8(&mut buf);
        let ch_width = measurer.measure(ch_str, style).width;
        if !chunk.is_empty() && chunk_width + ch_width > avail {
            line.push(std::mem::take(&mut chunk), chunk_width, metrics.ascent, metrics.descent, leading, style, link);
            line.finish(out, line_top, default_height, false);
            chunk_width = 0;
        }
        chunk.push(ch);
        chunk_width += ch_width;
    }
    if !chunk.is_empty() {
        line.push(chunk, chunk_width, metrics.ascent, metrics.descent, leading, style, link);
    }
}

#[allow(clippy::too_many_arguments)]
fn place_word(
    word: &str,
    style: StyleKey,
    link: Option<usize>,
    leading: i32,
    x_start: i32,
    avail: i32,
    measurer: &mut dyn Measurer,
    line: &mut LineBuf,
    out: &mut Vec<PlacedRun>,
    line_top: &mut i32,
    default_height: i32,
    pending_space: &mut bool,
    preserve: bool,
) {
    if word.is_empty() {
        return;
    }
    let prefixed = if !preserve && *pending_space && line.has_content {
        format!(" {word}")
    } else {
        word.to_string()
    };
    let metrics = measurer.measure(&prefixed, style);
    let used = line.x - x_start;
    if line.has_content && used + metrics.width > avail {
        line.finish(out, line_top, default_height, false);
        *pending_space = false;
        let plain = measurer.measure(word, style);
        if avail > 0 && plain.width > avail {
            break_word(word, &plain, style, link, leading, avail, measurer, line, out, line_top, default_height);
        } else {
            line.push(word.to_string(), plain.width, plain.ascent, plain.descent, leading, style, link);
        }
    } else if !line.has_content && avail > 0 && metrics.width > avail {
        break_word(word, &metrics, style, link, leading, avail, measurer, line, out, line_top, default_height);
        *pending_space = false;
    } else {
        line.push(prefixed, metrics.width, metrics.ascent, metrics.descent, leading, style, link);
        *pending_space = false;
    }
}

#[allow(clippy::too_many_arguments)]
fn place_spaces(
    count: usize,
    style: StyleKey,
    leading: i32,
    x_start: i32,
    avail: i32,
    measurer: &mut dyn Measurer,
    line: &mut LineBuf,
    out: &mut Vec<PlacedRun>,
    line_top: &mut i32,
    default_height: i32,
) {
    if count == 0 {
        return;
    }
    let one_space = measurer.measure(" ", style).width.max(1);
    let mut n = count;
    if line.has_content {
        if line.x - x_start + one_space * n as i32 > avail {
            line.finish(out, line_top, default_height, false);
            return;
        }
    } else if avail > 0 {
        let fit = (avail / one_space).max(0) as usize;
        n = n.min(fit);
        if n == 0 {
            return;
        }
    }
    let text = " ".repeat(n);
    let m = measurer.measure(&text, style);
    line.push(text, m.width, m.ascent, m.descent, leading, style, None);
}

/// Lay out inline spans between `top` and the returned height.
/// `x_start` and `avail` define the horizontal text column in layout pixels.
#[allow(clippy::too_many_arguments)]
fn wrap_spans(
    spans: &[Span],
    kind: BlockKind,
    force_mono: bool,
    preserve: bool,
    x_start: i32,
    avail: i32,
    top: i32,
    scale: f64,
    measurer: &mut dyn Measurer,
) -> (Vec<PlacedRun>, i32) {
    let default_style = if force_mono {
        StyleKey::new(logical_px(14.0, scale), false, false, true)
    } else {
        body_style(scale)
    };
    let default_height = empty_line_height(measurer, default_style);
    let mut line = LineBuf::new(x_start);
    let mut out = Vec::new();
    let mut line_top = top;
    let mut pending_space = false;

    for span in spans {
        let style = resolve_span(span, kind, force_mono, scale);
        let link = span.style.link;
        let leading = leading_for(style);

        if preserve {
            let mut word = String::new();
            let mut spaces = 0usize;
            for ch in span.text.chars() {
                match ch {
                    '\n' => {
                        if !word.is_empty() {
                            place_word(&word, style, link, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height, &mut pending_space, true);
                            word.clear();
                        }
                        if spaces > 0 {
                            place_spaces(spaces, style, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height);
                            spaces = 0;
                        }
                        line.finish(&mut out, &mut line_top, default_height, true);
                        pending_space = false;
                    }
                    ' ' | '\t' => {
                        if !word.is_empty() {
                            place_word(&word, style, link, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height, &mut pending_space, true);
                            word.clear();
                        }
                        spaces += if ch == '\t' { 4 } else { 1 };
                    }
                    _ => {
                        if spaces > 0 {
                            place_spaces(spaces, style, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height);
                            spaces = 0;
                        }
                        word.push(ch);
                    }
                }
            }
            if spaces > 0 {
                place_spaces(spaces, style, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height);
            }
            if !word.is_empty() {
                place_word(&word, style, link, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height, &mut pending_space, true);
            }
        } else {
            let mut word = String::new();
            for ch in span.text.chars() {
                if ch == '\n' {
                    if !word.is_empty() {
                        place_word(&word, style, link, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height, &mut pending_space, false);
                        word.clear();
                    }
                    line.finish(&mut out, &mut line_top, default_height, true);
                    pending_space = false;
                } else if ch.is_whitespace() {
                    if !word.is_empty() {
                        place_word(&word, style, link, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height, &mut pending_space, false);
                        word.clear();
                    }
                    pending_space = true;
                } else {
                    word.push(ch);
                }
            }
            if !word.is_empty() {
                place_word(&word, style, link, leading, x_start, avail, measurer, &mut line, &mut out, &mut line_top, default_height, &mut pending_space, false);
            }
        }
    }
    line.finish(&mut out, &mut line_top, default_height, false);
    (out, line_top - top)
}

fn margins(kind: BlockKind, scale: f64) -> (i32, i32) {
    match kind {
        BlockKind::Heading(1) => (sc(30.0, scale), sc(14.0, scale)),
        BlockKind::Heading(2) => (sc(28.0, scale), sc(10.0, scale)),
        BlockKind::Heading(3) => (sc(24.0, scale), sc(8.0, scale)),
        BlockKind::Heading(_) => (sc(18.0, scale), sc(6.0, scale)),
        BlockKind::Paragraph => (0, sc(15.0, scale)),
        BlockKind::ListItem { .. } => (0, sc(7.0, scale)),
        BlockKind::Quote => (sc(2.0, scale), sc(14.0, scale)),
        BlockKind::Code => (sc(6.0, scale), sc(18.0, scale)),
        BlockKind::Rule => (sc(24.0, scale), sc(24.0, scale)),
    }
}

fn layout_kind(kind: BlockKind) -> LayoutKind {
    match kind {
        BlockKind::Heading(level) => LayoutKind::Heading(level),
        BlockKind::Paragraph => LayoutKind::Paragraph,
        BlockKind::ListItem { ordered, depth, .. } => LayoutKind::ListItem { ordered, depth },
        BlockKind::Quote => LayoutKind::Quote,
        BlockKind::Code => LayoutKind::Code,
        BlockKind::Rule => LayoutKind::Rule,
    }
}

impl Layout {
    pub fn new(blocks: &[Block], viewport_width: i32, scale: f64, measurer: &mut dyn Measurer) -> Self {
        let side_pad = sc(28.0, scale);
        let max_width = sc(760.0, scale);
        let available = (viewport_width - 2 * side_pad).max(sc(200.0, scale));
        let content_w = available.min(max_width);
        let content_x = ((viewport_width - content_w) / 2).max(0);
        let mut cursor = sc(18.0, scale);
        let mut out_blocks = Vec::new();

        for block in blocks {
            if block.kind == BlockKind::Rule {
                let (top_margin, bottom_margin) = margins(block.kind, scale);
                let thickness = sc(1.0, scale).max(1);
                let y = cursor + top_margin;
                out_blocks.push(LayoutBlock {
                    kind: LayoutKind::Rule,
                    top: y,
                    bottom: y + thickness,
                    content_x,
                    content_w,
                    runs: Vec::new(),
                    marker: None,
                    rule_y: Some(y),
                    quote_bar_x: None,
                });
                cursor = y + thickness + bottom_margin;
                continue;
            }
            if block.spans.is_empty() {
                continue;
            }

            let (top_margin, bottom_margin) = margins(block.kind, scale);
            let top = cursor + top_margin;

            if block.kind == BlockKind::Code {
                let pad_x = sc(16.0, scale);
                let pad_y = sc(13.0, scale);
                let inner_w = (content_w - 2 * pad_x).max(sc(60.0, scale));
                let (runs, text_height) = wrap_spans(
                    &block.spans,
                    block.kind,
                    true,
                    true,
                    content_x + pad_x,
                    inner_w,
                    top + pad_y,
                    scale,
                    measurer,
                );
                if runs.is_empty() && text_height == 0 {
                    continue;
                }
                let box_height = text_height + 2 * pad_y;
                let bottom = top + box_height;
                out_blocks.push(LayoutBlock {
                    kind: LayoutKind::Code,
                    top,
                    bottom,
                    content_x,
                    content_w,
                    runs,
                    marker: None,
                    rule_y: None,
                    quote_bar_x: None,
                });
                cursor = bottom + bottom_margin;
                continue;
            }

            // Text blocks: paragraphs, headings, list items and quotes.
            let (text_x, avail_w, marker_x, marker_text) = match block.kind {
                BlockKind::ListItem { ordered, number, depth } => {
                    let depth = i32::from(depth).min(5);
                    let indent = depth * sc(20.0, scale);
                    let marker_col = sc(24.0, scale);
                    let marker_x = content_x + indent;
                    let text_x = marker_x + marker_col;
                    let avail = (content_x + content_w - text_x).max(sc(80.0, scale));
                    let marker_text = if ordered {
                        format!("{number}.")
                    } else {
                        "•".to_string()
                    };
                    (text_x, avail, marker_x, Some(marker_text))
                }
                BlockKind::Quote => {
                    let indent = sc(24.0, scale);
                    let text_x = content_x + indent;
                    let avail = (content_w - indent).max(sc(80.0, scale));
                    (text_x, avail, 0, None)
                }
                _ => (content_x, content_w, 0, None),
            };

            let (runs, text_height) = wrap_spans(&block.spans, block.kind, false, false, text_x, avail_w, top, scale, measurer);
            if runs.is_empty() && text_height == 0 {
                continue;
            }
            let bottom = top + text_height;

            let mut marker = None;
            if let Some(text) = marker_text {
                let style = body_style(scale);
                let metrics = measurer.measure(&text, style);
                if let Some(first) = runs.first() {
                    marker = Some(PlacedRun {
                        x: marker_x,
                        width: metrics.width,
                        line_top: first.line_top,
                        line_height: first.line_height,
                        baseline_y: first.baseline_y,
                        ascent: metrics.ascent,
                        text,
                        style,
                        link: None,
                    });
                }
            }

            out_blocks.push(LayoutBlock {
                kind: layout_kind(block.kind),
                top,
                bottom,
                content_x,
                content_w,
                runs,
                marker,
                rule_y: None,
                quote_bar_x: if block.kind == BlockKind::Quote {
                    Some(content_x + sc(4.0, scale))
                } else {
                    None
                },
            });
            cursor = bottom + bottom_margin;
        }

        let content_height = cursor + sc(52.0, scale);
        Self {
            viewport_width,
            content_height,
            content_x,
            content_w,
            blocks: out_blocks,
        }
    }

    pub fn max_scroll(&self, viewport_height: i32) -> i32 {
        (self.content_height - viewport_height).max(0)
    }

    /// Find the link under a point given in layout coordinates.
    pub fn link_at(&self, x: i32, y: i32) -> Option<usize> {
        for block in &self.blocks {
            if y < block.top || y >= block.bottom {
                continue;
            }
            for run in &block.runs {
                if run.link.is_some() && run.hit(x, y) {
                    return run.link;
                }
            }
        }
        None
    }

    /// All runs in reading order. Used by tests and selection helpers.
    pub fn runs(&self) -> impl Iterator<Item = &PlacedRun> {
        self.blocks.iter().flat_map(|b| b.runs.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BlockKind, Span, SpanStyle};

    struct FakeMeasurer;

    impl Measurer for FakeMeasurer {
        fn measure(&mut self, text: &str, style: StyleKey) -> FontMetrics {
            let width: i32 = text
                .chars()
                .map(|c| if c == ' ' { style.px / 3 } else { style.px * 3 / 5 })
                .sum();
            FontMetrics {
                width,
                ascent: (style.px * 80 + 50) / 100,
                descent: (style.px * 20 + 50) / 100,
            }
        }
    }

    fn para(text: &str) -> Block {
        Block::new(BlockKind::Paragraph, vec![Span::plain(text)])
    }

    #[test]
    fn paragraphs_wrap_inside_the_column() {
        let blocks = vec![para("one two three four five six seven eight nine ten eleven twelve thirteen fourteen")];
        let layout = Layout::new(&blocks, 500, 1.0, &mut FakeMeasurer);
        let runs: Vec<_> = layout.runs().collect();
        assert!(runs.len() > 1, "expected wrapping, got {} runs", runs.len());
        let text: Vec<&str> = runs.iter().map(|r| r.text.trim()).collect();
        assert_eq!(text.join(" "), "one two three four five six seven eight nine ten eleven twelve thirteen fourteen");
        let widest = runs.iter().map(|r| r.x + r.width).max().unwrap();
        assert!(widest <= layout.content_x + layout.content_w, "line overflowed: {widest}");
        let first_line_top = runs[0].line_top;
        assert!(runs.iter().any(|r| r.line_top > first_line_top));
    }

    #[test]
    fn long_words_are_split_across_lines() {
        let long = "a".repeat(120);
        let layout = Layout::new(&[para(&long)], 300, 1.0, &mut FakeMeasurer);
        let runs: Vec<_> = layout.runs().collect();
        assert!(runs.len() > 2);
        let joined: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(joined, long);
        assert!(runs.iter().all(|r| r.width <= layout.content_w));
    }

    #[test]
    fn inline_styles_stay_in_one_flow() {
        let block = Block::new(
            BlockKind::Paragraph,
            vec![
                Span::plain("Read "),
                Span {
                    text: "the docs".to_string(),
                    style: SpanStyle {
                        bold: true,
                        link: Some(0),
                        ..Default::default()
                    },
                },
                Span::plain(" now."),
            ],
        );
        let layout = Layout::new(&[block], 800, 1.0, &mut FakeMeasurer);
        let runs: Vec<_> = layout.runs().collect();
        let combined: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(combined, "Read the docs now.");
        let link_run = runs.iter().find(|r| r.link == Some(0)).unwrap();
        assert!(link_run.style.bold);
        assert!(layout.link_at(link_run.x + 4, link_run.line_top + 5).is_some());
        assert!(layout.link_at(link_run.x + 4, link_run.line_top + link_run.line_height + 20).is_none());
    }

    #[test]
    fn hard_breaks_and_code_whitespace_are_preserved() {
        let normal = Block::new(
            BlockKind::Paragraph,
            vec![Span::plain("first line\nsecond line")],
        );
        let layout = Layout::new(&[normal], 600, 1.0, &mut FakeMeasurer);
        let runs: Vec<_> = layout.runs().collect();
        let mut line_tops: Vec<i32> = runs.iter().map(|r| r.line_top).collect();
        line_tops.dedup();
        assert_eq!(line_tops.len(), 2);
        assert!(runs.iter().any(|r| r.text.contains("second")));

        let code = Block::new(
            BlockKind::Code,
            vec![Span {
                text: "fn main() {\n    let x = 1;\n}".to_string(),
                style: SpanStyle {
                    code: true,
                    ..Default::default()
                },
            }],
        );
        let layout = Layout::new(&[code], 600, 1.0, &mut FakeMeasurer);
        let block = &layout.blocks[0];
        assert_eq!(block.kind, LayoutKind::Code);
        let indent_run = block.runs.iter().find(|r| r.text == "    ").unwrap();
        let fn_run = block.runs.iter().find(|r| r.text == "fn").unwrap();
        let let_run = block.runs.iter().find(|r| r.text == "let").unwrap();
        assert_eq!(indent_run.text, "    ");
        assert!(let_run.x > fn_run.x + 10, "indentation was not preserved");
        assert!(block.runs.iter().any(|r| r.text == "}"));
        assert_eq!(block.runs.iter().filter(|r| r.line_top == block.runs[0].line_top).count() >= 2, true);
    }

    #[test]
    fn list_items_get_markers_and_indentation() {
        let blocks = vec![
            Block::new(BlockKind::ListItem { ordered: false, number: 0, depth: 0 }, vec![Span::plain("Bullet item")]),
            Block::new(BlockKind::ListItem { ordered: true, number: 2, depth: 1 }, vec![Span::plain("Numbered child")]),
        ];
        let layout = Layout::new(&blocks, 600, 1.0, &mut FakeMeasurer);
        assert_eq!(layout.blocks.len(), 2);
        assert_eq!(layout.blocks[0].marker.as_ref().unwrap().text, "•");
        assert_eq!(layout.blocks[1].marker.as_ref().unwrap().text, "2.");
        let first_text_x = layout.blocks[0].runs[0].x;
        let second_text_x = layout.blocks[1].runs[0].x;
        assert!(second_text_x >= first_text_x + 20);
        assert!(layout.blocks[0].marker.as_ref().unwrap().x < first_text_x);
    }

    #[test]
    fn headings_are_larger_and_quote_gets_a_bar() {
        let blocks = vec![
            Block::new(BlockKind::Heading(1), vec![Span::plain("Title")]),
            Block::new(BlockKind::Quote, vec![Span::plain("A quotation")]),
            Block::new(BlockKind::Rule, vec![]),
            para("After"),
        ];
        let layout = Layout::new(&blocks, 700, 1.0, &mut FakeMeasurer);
        assert_eq!(layout.blocks[0].kind, LayoutKind::Heading(1));
        assert_eq!(layout.blocks[0].runs[0].style.px, 34);
        assert!(layout.blocks[1].quote_bar_x.is_some());
        assert_eq!(layout.blocks[1].runs[0].x, layout.blocks[1].content_x + 24);
        assert!(layout.blocks[2].rule_y.is_some());
        assert!(layout.content_height > layout.blocks.last().unwrap().bottom);
    }

    #[test]
    fn wide_windows_center_a_max_width_column() {
        let layout = Layout::new(&[para("hello")], 1600, 1.0, &mut FakeMeasurer);
        assert_eq!(layout.content_w, 760);
        assert_eq!(layout.content_x, 420);
        let narrow = Layout::new(&[para("hello")], 600, 1.0, &mut FakeMeasurer);
        assert_eq!(narrow.content_x, 28);
        assert_eq!(narrow.content_w, 544);
    }

    #[test]
    fn layout_scales_with_dpi() {
        let hi = Layout::new(&[para("hello")], 1500, 1.5, &mut FakeMeasurer);
        let lo = Layout::new(&[para("hello")], 1000, 1.0, &mut FakeMeasurer);
        assert_eq!(hi.blocks[0].runs[0].style.px, 24);
        assert!(hi.content_x > lo.content_x);
    }
}
