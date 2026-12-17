//! Reader-mode HTML extractor.
//!
//! Turns arbitrary HTML into a clean sequence of semantic blocks. It deliberately
//! ignores scripts, stylesheets fetched over the network, forms, navigation,
//! inline frames and other things that only make sense to a full browser engine.

use std::mem;

use ego_tree::NodeRef;
use scraper::node::{Element, Node};
use scraper::{Html, Selector};

use crate::model::{Block, BlockKind, Page, Span, SpanStyle};
use crate::urls;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Display {
    None,
    Block,
    Inline,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ElemStyle {
    hidden: bool,
    block: bool,
    bold: bool,
    italic: bool,
    underline: bool,
}

#[derive(Debug, Clone, Default)]
struct SimpleSelector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
}

impl SimpleSelector {
    fn matches(&self, el: &Element) -> bool {
        if let Some(tag) = &self.tag {
            if el.name() != tag {
                return false;
            }
        }
        if let Some(id) = &self.id {
            if el.id() != Some(id.as_str()) {
                return false;
            }
        }
        for class in &self.classes {
            if !el.classes().any(|c| c == class) {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, Default)]
struct CssRule {
    selector: SimpleSelector,
    display: Option<Display>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
}

impl CssRule {
    fn apply(&self, style: &mut ElemStyle) {
        if let Some(display) = self.display {
            match display {
                Display::None => {
                    style.hidden = true;
                    style.block = false;
                }
                Display::Block => {
                    style.hidden = false;
                    style.block = true;
                }
                Display::Inline => {
                    style.hidden = false;
                    style.block = false;
                }
            }
        }
        if let Some(bold) = self.bold {
            style.bold = bold;
        }
        if let Some(italic) = self.italic {
            style.italic = italic;
        }
        if let Some(underline) = self.underline {
            style.underline = underline;
        }
    }

    fn has_properties(&self) -> bool {
        self.display.is_some() || self.bold.is_some() || self.italic.is_some() || self.underline.is_some()
    }
}

const SKIP_TAGS: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "canvas", "iframe", "object", "embed", "video", "audio",
    "source", "track", "map", "area", "form", "button", "select", "option", "optgroup", "textarea", "input", "nav",
    "footer", "aside", "dialog", "head", "title", "meta", "link", "base",
];

const BLOCK_TAGS: &[&str] = &[
    "html", "body", "address", "article", "blockquote", "center", "dd", "details", "dir", "div", "dl", "dt",
    "fieldset", "figcaption", "figure", "header", "hgroup", "legend", "main", "menu", "p", "section", "summary",
    "table", "tbody", "thead", "tfoot", "caption",
];

const INLINE_FORMAT_TAGS: &[&str] = &["b", "strong", "i", "em", "u", "ins", "code", "kbd", "samp", "tt", "cite", "var", "dfn", "mark"];

const MULTIWORD_BLOCKED_CLASSES: &[&str] = &[
    "sr-only", "visually-hidden", "screen-reader-text", "skip-link", "d-none", "is-hidden", "social-share",
    "share-buttons", "cookie-banner", "cookie-consent", "consent-banner", "newsletter-signup",
];

const BLOCKED_TOKENS: &[&str] = &[
    "cookie", "cookies", "consent", "advert", "advertisement", "ads", "ad", "sidebar", "navbar", "breadcrumb",
    "breadcrumbs", "newsletter", "popup", "modal", "overlay", "hidden", "hide", "nocontent",
];

const MAX_CSS_BYTES: usize = 512 * 1024;
const MAX_CSS_RULES: usize = 2500;

fn heading_level(tag: &str) -> Option<u8> {
    match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

fn has_blocked_name(el: &Element) -> bool {
    let names = el.id().into_iter().chain(el.classes());
    for name in names {
        let lower = name.to_ascii_lowercase();
        if lower.is_empty() {
            continue;
        }
        if MULTIWORD_BLOCKED_CLASSES.contains(&lower.as_str()) {
            return true;
        }
        for token in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
            if !token.is_empty() && BLOCKED_TOKENS.contains(&token) {
                return true;
            }
        }
    }
    false
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_simple_selector(raw: &str) -> Option<SimpleSelector> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 128 {
        return None;
    }
    if raw.chars().any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '#' | '*'))) {
        return None;
    }
    if raw == "*" {
        return None;
    }
    let mut selector = SimpleSelector::default();
    let bytes = raw.as_bytes();
    let mut i = 0;

    // Optional tag name.
    let tag_start = i;
    while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'#' {
        i += 1;
    }
    if i > tag_start {
        selector.tag = Some(raw[tag_start..i].to_ascii_lowercase());
    }
    while i < bytes.len() {
        let marker = bytes[i];
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'#' {
            i += 1;
        }
        if start == i {
            return None;
        }
        let value = raw[start..i].to_string();
        if marker == b'#' {
            if selector.id.is_some() {
                return None;
            }
            selector.id = Some(value);
        } else {
            selector.classes.push(value);
        }
    }
    if selector.tag.is_none() && selector.id.is_none() && selector.classes.is_empty() {
        return None;
    }
    Some(selector)
}

fn apply_declarations(decls: &str, rule: &mut CssRule) {
    for decl in decls.split(';') {
        let Some((prop, value)) = decl.split_once(':') else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        let value = value.trim().trim_end_matches("!important").trim().to_ascii_lowercase();
        match prop.as_str() {
            "display" => {
                rule.display = match value.as_str() {
                    "none" => Some(Display::None),
                    "block" | "flex" | "grid" | "table" | "list-item" | "table-row" | "table-cell" | "flow-root" => {
                        Some(Display::Block)
                    }
                    "inline" | "inline-block" | "inline-flex" | "inline-grid" | "contents" => Some(Display::Inline),
                    _ => None,
                };
            }
            "visibility" => {
                if value == "hidden" || value == "collapse" {
                    rule.display = Some(Display::None);
                } else if value == "visible" && rule.display == Some(Display::None) {
                    rule.display = Some(Display::Inline);
                }
            }
            "font-weight" => match value.as_str() {
                "bold" | "bolder" => rule.bold = Some(true),
                "normal" | "lighter" => rule.bold = Some(false),
                other => {
                    if let Ok(weight) = other.parse::<u32>() {
                        rule.bold = Some(weight >= 600);
                    }
                }
            },
            "font-style" => match value.as_str() {
                "italic" | "oblique" => rule.italic = Some(true),
                "normal" => rule.italic = Some(false),
                _ => {}
            },
            "text-decoration" | "text-decoration-line" => {
                if value.split_whitespace().any(|v| v == "underline") {
                    rule.underline = Some(true);
                } else if value == "none" {
                    rule.underline = Some(false);
                }
            }
            _ => {}
        }
    }
}

fn parse_css(css: &str) -> Vec<CssRule> {
    let clean = strip_css_comments(css);
    let mut rules = Vec::new();
    let mut cursor = 0;
    while let Some(open_rel) = clean[cursor..].find('{') {
        let open = cursor + open_rel;
        let Some(close_rel) = clean[open + 1..].find('}') else {
            break;
        };
        let close = open + 1 + close_rel;
        let selector_text = &clean[cursor..open];
        let decls = &clean[open + 1..close];
        cursor = close + 1;
        if selector_text.trim_start().starts_with('@') || rules.len() >= MAX_CSS_RULES {
            continue;
        }
        for part in selector_text.split(',') {
            let Some(selector) = parse_simple_selector(part) else {
                continue;
            };
            let mut rule = CssRule {
                selector,
                ..Default::default()
            };
            apply_declarations(decls, &mut rule);
            if rule.has_properties() {
                rules.push(rule);
                if rules.len() >= MAX_CSS_RULES {
                    break;
                }
            }
        }
    }
    rules
}

fn computed_style(el: &Element, rules: &[CssRule]) -> ElemStyle {
    let mut style = ElemStyle::default();
    for rule in rules {
        if rule.selector.matches(el) {
            rule.apply(&mut style);
        }
    }
    if let Some(inline) = el.attr("style") {
        let mut inline_rule = CssRule::default();
        apply_declarations(inline, &mut inline_rule);
        inline_rule.apply(&mut style);
    }
    style
}

fn is_hidden(el: &Element, rules: &[CssRule]) -> bool {
    el.attr("hidden").is_some() || has_blocked_name(el) || computed_style(el, rules).hidden
}

fn visible_weight(node: NodeRef<'_, Node>, rules: &[CssRule]) -> usize {
    match node.value() {
        Node::Text(text) => text.text.chars().filter(|c| !c.is_whitespace()).count(),
        Node::Element(el) => {
            let tag = el.name();
            if SKIP_TAGS.contains(&tag) || is_hidden(el, rules) {
                return 0;
            }
            node.children().map(|child| visible_weight(child, rules)).sum()
        }
        _ => 0,
    }
}

/// Visible characters that sit inside prose containers (`p`, `pre`,
/// `blockquote`). This distinguishes an article body from navigation or
/// language lists that are built out of links and headings.
fn prose_weight(node: NodeRef<'_, Node>, rules: &[CssRule]) -> usize {
    match node.value() {
        Node::Text(_) => 0,
        Node::Element(el) => {
            let tag = el.name();
            if SKIP_TAGS.contains(&tag) || is_hidden(el, rules) {
                return 0;
            }
            if matches!(tag, "p" | "pre" | "blockquote") {
                // Ignore tiny labels like "145 languages" or "Share"; they are
                // chrome, not prose, and shouldn't make a noisy wrapper look
                // like the article body.
                let weight = visible_weight(node, rules);
                return if weight >= 30 { weight } else { 0 };
            }
            node.children().map(|child| prose_weight(child, rules)).sum()
        }
        _ => 0,
    }
}

/// Count visible characters and how many of them are inside links. Also
/// returns the number of list items owned by this list.
fn link_stats(node: NodeRef<'_, Node>, rules: &[CssRule]) -> (usize, usize, usize) {
    fn visit(node: NodeRef<'_, Node>, rules: &[CssRule], in_link: bool, total: &mut usize, linked: &mut usize) {
        match node.value() {
            Node::Text(text) => {
                let chars = text.text.chars().filter(|c| !c.is_whitespace()).count();
                *total += chars;
                if in_link {
                    *linked += chars;
                }
            }
            Node::Element(el) => {
                let tag = el.name();
                if SKIP_TAGS.contains(&tag) || is_hidden(el, rules) {
                    return;
                }
                let in_link = in_link || tag == "a";
                for child in node.children() {
                    visit(child, rules, in_link, total, linked);
                }
            }
            _ => {}
        }
    }
    let mut total = 0;
    let mut linked = 0;
    visit(node, rules, false, &mut total, &mut linked);
    let items = node
        .children()
        .filter(|child| {
            child
                .value()
                .as_element()
                .is_some_and(|el| el.name() == "li" && !is_hidden(el, rules))
        })
        .count();
    (total, linked, items)
}

/// A long list whose text is almost entirely link labels is a navigation,
/// language or table-of-contents list, not article prose.
fn is_link_menu(node: NodeRef<'_, Node>, rules: &[CssRule]) -> bool {
    let (total, linked, items) = link_stats(node, rules);
    items >= 8 && total >= 60 && linked * 10 >= total * 9
}

fn raw_text(node: NodeRef<'_, Node>) -> String {
    let mut out = String::new();
    fn visit(node: NodeRef<'_, Node>, out: &mut String) {
        match node.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(el) if el.name() == "br" => out.push('\n'),
            _ => {
                for child in node.children() {
                    visit(child, out);
                }
            }
        }
    }
    visit(node, &mut out);
    out
}

#[derive(Default)]
struct BlockBuilder {
    spans: Vec<Span>,
}

impl BlockBuilder {
    fn append(&mut self, text: &str, style: SpanStyle) {
        if text.is_empty() {
            return;
        }
        if let Some(last) = self.spans.last_mut() {
            if last.style == style {
                last.text.push_str(text);
                return;
            }
        }
        self.spans.push(Span {
            text: text.to_string(),
            style,
        });
    }

    fn ends_with_whitespace(&self) -> bool {
        self.spans
            .last()
            .map(|s| s.text.is_empty() || s.text.chars().last().is_some_and(char::is_whitespace))
            .unwrap_or(true)
    }

    fn push_text(&mut self, raw: &str, style: SpanStyle) {
        let mut collapsed = String::with_capacity(raw.len());
        let mut in_space = false;
        for ch in raw.chars() {
            if ch.is_whitespace() {
                if !in_space {
                    collapsed.push(' ');
                    in_space = true;
                }
            } else {
                collapsed.push(ch);
                in_space = false;
            }
        }
        if collapsed.is_empty() {
            return;
        }
        let text = if self.ends_with_whitespace() {
            collapsed.trim_start_matches(' ')
        } else {
            collapsed.as_str()
        };
        self.append(text, style);
    }

    fn push_break(&mut self) {
        if self.spans.is_empty() {
            self.spans.push(Span {
                text: "\n".to_string(),
                style: SpanStyle::default(),
            });
        } else {
            let style = self.spans.last().map(|s| s.style).unwrap_or_default();
            self.append("\n", style);
        }
    }

    fn take_trimmed(&mut self) -> Option<Vec<Span>> {
        if self.spans.is_empty() {
            return None;
        }
        let mut spans = mem::take(&mut self.spans);
        if let Some(first) = spans.first_mut() {
            let trimmed = first.text.trim_start_matches(char::is_whitespace).len();
            let cut = first.text.len() - trimmed;
            first.text.drain(..cut);
        }
        if let Some(last) = spans.last_mut() {
            let len = last.text.trim_end_matches(char::is_whitespace).len();
            last.text.truncate(len);
        }
        spans.retain(|s| !s.text.is_empty());
        let has_text = spans.iter().any(|s| s.text.chars().any(|c| !c.is_whitespace()));
        if has_text {
            Some(spans)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ListState {
    ordered: bool,
    counter: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ListInfo {
    ordered: bool,
    number: u32,
    depth: u8,
}

struct Extractor {
    base: String,
    rules: Vec<CssRule>,
    root_is_body: bool,
    links: Vec<String>,
    blocks: Vec<Block>,
    builder: BlockBuilder,
    bold: u32,
    italic: u32,
    underline: u32,
    code: u32,
    link: Option<usize>,
    heading: u8,
    quote: u32,
    lists: Vec<ListState>,
    pending_list: Option<ListInfo>,
    row_cells: Vec<usize>,
}

impl Extractor {
    fn new(base: String, rules: Vec<CssRule>, root_is_body: bool) -> Self {
        Self {
            base,
            rules,
            root_is_body,
            links: Vec::new(),
            blocks: Vec::new(),
            builder: BlockBuilder::default(),
            bold: 0,
            italic: 0,
            underline: 0,
            code: 0,
            link: None,
            heading: 0,
            quote: 0,
            lists: Vec::new(),
            pending_list: None,
            row_cells: Vec::new(),
        }
    }

    fn current_style(&self) -> SpanStyle {
        SpanStyle {
            bold: self.bold > 0,
            italic: self.italic > 0,
            underline: self.underline > 0,
            code: self.code > 0,
            link: self.link,
        }
    }

    fn flush_paragraph(&mut self) {
        let Some(spans) = self.builder.take_trimmed() else {
            return;
        };
        let kind = if self.heading > 0 {
            BlockKind::Heading(self.heading)
        } else if self.quote > 0 {
            BlockKind::Quote
        } else if let Some(info) = self.pending_list.take() {
            BlockKind::ListItem {
                ordered: info.ordered,
                number: info.number,
                depth: info.depth,
            }
        } else {
            BlockKind::Paragraph
        };
        self.blocks.push(Block::new(kind, spans));
    }

    fn walk_children(&mut self, node: NodeRef<'_, Node>, style: &ElemStyle) {
        if style.bold {
            self.bold += 1;
        }
        if style.italic {
            self.italic += 1;
        }
        if style.underline {
            self.underline += 1;
        }
        for child in node.children() {
            self.walk(child);
        }
        if style.bold {
            self.bold = self.bold.saturating_sub(1);
        }
        if style.italic {
            self.italic = self.italic.saturating_sub(1);
        }
        if style.underline {
            self.underline = self.underline.saturating_sub(1);
        }
    }

    fn handle_pre(&mut self, node: NodeRef<'_, Node>) {
        let raw = raw_text(node).replace("\r\n", "\n").replace('\r', "\n");
        let mut lines: Vec<&str> = raw.split('\n').collect();
        while lines.first().is_some_and(|l| l.trim().is_empty()) {
            lines.remove(0);
        }
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        if lines.is_empty() {
            return;
        }
        let text = lines
            .iter()
            .map(|l| l.trim_end())
            .collect::<Vec<_>>()
            .join("\n");
        if text.is_empty() {
            return;
        }
        self.flush_paragraph();
        self.blocks.push(Block::new(
            BlockKind::Code,
            vec![Span {
                text,
                style: SpanStyle {
                    code: true,
                    ..Default::default()
                },
            }],
        ));
    }

    fn handle_list(&mut self, node: NodeRef<'_, Node>, ordered: bool, el: &Element) {
        if is_link_menu(node, &self.rules) {
            return;
        }
        self.flush_paragraph();
        let start = if ordered {
            el.attr("start").and_then(|v| v.trim().parse::<u32>().ok()).filter(|n| *n > 0).unwrap_or(1)
        } else {
            0
        };
        self.lists.push(ListState {
            ordered,
            counter: start,
        });
        for child in node.children() {
            self.walk(child);
        }
        self.flush_paragraph();
        self.lists.pop();
    }

    fn handle_li(&mut self, node: NodeRef<'_, Node>, style: &ElemStyle) {
        self.flush_paragraph();
        let depth = (self.lists.len().saturating_sub(1)).min(15) as u8;
        let info = self
            .lists
            .last_mut()
            .map(|list| {
                let number = if list.ordered {
                    let n = list.counter;
                    list.counter = list.counter.saturating_add(1);
                    n
                } else {
                    0
                };
                ListInfo {
                    ordered: list.ordered,
                    number,
                    depth,
                }
            })
            .unwrap_or(ListInfo {
                ordered: false,
                number: 0,
                depth: 0,
            });
        self.pending_list = Some(info);
        self.walk_children(node, style);
        self.flush_paragraph();
        if self.pending_list == Some(info) {
            self.pending_list = None;
        }
    }

    fn handle_heading(&mut self, node: NodeRef<'_, Node>, level: u8, style: &ElemStyle) {
        self.flush_paragraph();
        let previous = self.heading;
        self.heading = level;
        self.walk_children(node, style);
        self.flush_paragraph();
        self.heading = previous;
    }

    fn handle_anchor(&mut self, node: NodeRef<'_, Node>, el: &Element, style: &ElemStyle) {
        let previous = self.link;
        if let Some(href) = el.attr("href") {
            if let Some(resolved) = urls::resolve_link(&self.base, href) {
                let index = self.links.len();
                self.links.push(resolved);
                self.link = Some(index);
            }
        }
        self.walk_children(node, style);
        self.link = previous;
    }

    fn handle_img(&mut self, el: &Element) {
        let alt = el.attr("alt").map(str::trim).unwrap_or("");
        if alt.is_empty() {
            return;
        }
        let style = SpanStyle {
            bold: false,
            italic: true,
            underline: false,
            code: false,
            link: self.link,
        };
        self.builder.push_text(&format!(" [{alt}] "), style);
    }

    fn walk(&mut self, node: NodeRef<'_, Node>) {
        match node.value() {
            Node::Text(text) => {
                let style = self.current_style();
                let raw: &str = &text.text;
                self.builder.push_text(raw, style);
            }
            Node::Element(el) => {
                let tag = el.name();
                if SKIP_TAGS.contains(&tag) {
                    return;
                }
                if tag == "header" && self.root_is_body {
                    return;
                }
                if is_hidden(el, &self.rules) {
                    return;
                }
                let style = computed_style(el, &self.rules);

                match tag {
                    "br" => {
                        self.builder.push_break();
                        return;
                    }
                    "hr" => {
                        self.flush_paragraph();
                        self.blocks.push(Block::new(BlockKind::Rule, vec![]));
                        return;
                    }
                    "img" => {
                        self.handle_img(el);
                        return;
                    }
                    "wbr" => return,
                    "pre" => {
                        self.handle_pre(node);
                        return;
                    }
                    "ul" => {
                        self.handle_list(node, false, el);
                        return;
                    }
                    "ol" => {
                        self.handle_list(node, true, el);
                        return;
                    }
                    "li" => {
                        self.handle_li(node, &style);
                        return;
                    }
                    "blockquote" => {
                        self.flush_paragraph();
                        self.quote += 1;
                        self.walk_children(node, &style);
                        self.flush_paragraph();
                        self.quote = self.quote.saturating_sub(1);
                        return;
                    }
                    "tr" => {
                        self.flush_paragraph();
                        self.row_cells.push(0);
                        self.walk_children(node, &style);
                        self.flush_paragraph();
                        self.row_cells.pop();
                        return;
                    }
                    "td" | "th" => {
                        let separator = match self.row_cells.last_mut() {
                            Some(cells) => {
                                let sep = *cells > 0;
                                *cells += 1;
                                sep
                            }
                            None => false,
                        };
                        if separator {
                            self.builder.push_text("  ·  ", SpanStyle::default());
                        }
                        if tag == "th" {
                            self.bold += 1;
                        }
                        self.walk_children(node, &style);
                        if tag == "th" {
                            self.bold = self.bold.saturating_sub(1);
                        }
                        return;
                    }
                    "a" => {
                        self.handle_anchor(node, el, &style);
                        return;
                    }
                    _ => {}
                }

                if let Some(level) = heading_level(tag) {
                    self.handle_heading(node, level, &style);
                    return;
                }

                if INLINE_FORMAT_TAGS.contains(&tag) {
                    match tag {
                        "b" | "strong" => self.bold += 1,
                        "i" | "em" | "cite" | "var" | "dfn" => self.italic += 1,
                        "u" | "ins" => self.underline += 1,
                        "code" | "kbd" | "samp" | "tt" => self.code += 1,
                        _ => {}
                    }
                    self.walk_children(node, &style);
                    match tag {
                        "b" | "strong" => self.bold = self.bold.saturating_sub(1),
                        "i" | "em" | "cite" | "var" | "dfn" => self.italic = self.italic.saturating_sub(1),
                        "u" | "ins" => self.underline = self.underline.saturating_sub(1),
                        "code" | "kbd" | "samp" | "tt" => self.code = self.code.saturating_sub(1),
                        _ => {}
                    }
                    return;
                }

                if BLOCK_TAGS.contains(&tag) || style.block {
                    self.flush_paragraph();
                    self.walk_children(node, &style);
                    self.flush_paragraph();
                } else {
                    self.walk_children(node, &style);
                }
            }
            _ => {}
        }
    }
}

fn collect_css(document: &Html) -> Vec<CssRule> {
    let mut css_text = String::new();
    for node in document.tree.root().descendants() {
        if let Some(el) = node.value().as_element() {
            if el.name() == "style" {
                for descendant in node.descendants() {
                    if let Some(text) = descendant.value().as_text() {
                        css_text.push_str(&text.text);
                        css_text.push('\n');
                        if css_text.len() >= MAX_CSS_BYTES {
                            break;
                        }
                    }
                }
            }
        }
        if css_text.len() >= MAX_CSS_BYTES {
            break;
        }
    }
    parse_css(&css_text)
}

fn select_first<'a>(document: &'a Html, selector: &str) -> Option<NodeRef<'a, Node>> {
    let selector = Selector::parse(selector).ok()?;
    document.select(&selector).next().map(|el| *el)
}

/// Containers that commonly wrap just the article body. The generic
/// `<article>` / `<main>` candidates come first, then well-known content
/// wrappers used by popular publishing platforms and MediaWiki.
const CONTENT_SELECTORS: &[&str] = &[
    "article",
    "main",
    "[role=\"main\"]",
    "[itemprop=\"articleBody\"]",
    "#mw-content-text",
    ".mw-parser-output",
    ".post-content",
    ".entry-content",
    ".article-content",
    ".article-body",
    ".article__body",
    ".story-body",
    ".post-body",
    ".markdown-body",
    ".prose",
];

#[derive(Clone, Copy)]
struct RootCandidate<'a> {
    node: NodeRef<'a, Node>,
    prose: usize,
    total: usize,
}

fn choose_root<'a>(document: &'a Html, rules: &[CssRule]) -> (NodeRef<'a, Node>, bool) {
    let body = select_first(document, "body").unwrap_or_else(|| *document.root_element());
    let body_weight = visible_weight(body, rules);

    let mut candidates: Vec<RootCandidate<'a>> = Vec::new();
    for pattern in CONTENT_SELECTORS {
        let Ok(selector) = Selector::parse(pattern) else {
            continue;
        };
        for el in document.select(&selector) {
            let node = *el;
            let total = visible_weight(node, rules);
            if total < 80 {
                continue;
            }
            let prose = prose_weight(node, rules);
            candidates.push(RootCandidate { node, prose, total });
        }
    }

    // Prefer the candidate with the most prose; if several nested wrappers
    // contain the same article text, the tightest one (least extra chrome)
    // wins. If no candidate has real prose, fall back to the largest one.
    let prose_best = candidates
        .iter()
        .filter(|c| c.prose >= 120)
        .max_by(|a, b| a.prose.cmp(&b.prose).then_with(|| b.total.cmp(&a.total)))
        .copied();
    let chosen = prose_best.or_else(|| {
        candidates
            .iter()
            .filter(|c| c.total >= 160)
            .max_by_key(|c| c.total)
            .copied()
    });

    if let Some(candidate) = chosen {
        if body_weight == 0 || candidate.total * 100 >= body_weight * 25 {
            return (candidate.node, false);
        }
    }
    (body, true)
}

/// Extract a reader-mode page from HTML. `base_url` is the URL used to resolve links.
pub fn extract_html(html: &str, base_url: &str) -> Page {
    let document = Html::parse_document(html);
    let rules = collect_css(&document);
    let title = select_first(&document, "title")
        .map(|node| collapse_whitespace(&raw_text(node)))
        .unwrap_or_default();

    let mut base = base_url.to_string();
    if let Some(base_el) = select_first(&document, "base") {
        if let Some(href) = base_el.value().as_element().and_then(|el| el.attr("href")) {
            if let Some(resolved) = urls::resolve_link(base_url, href) {
                base = resolved;
            }
        }
    }

    let (root, root_is_body) = choose_root(&document, &rules);
    let mut extractor = Extractor::new(base, rules, root_is_body);
    for child in root.children() {
        extractor.walk(child);
    }
    extractor.flush_paragraph();

    let Extractor { blocks, links, .. } = extractor;
    let mut title = title;
    if title.is_empty() {
        title = blocks
            .iter()
            .find_map(|b| match b.kind {
                BlockKind::Heading(1) => {
                    let text = b.text();
                    (!text.trim().is_empty()).then_some(text)
                }
                _ => None,
            })
            .or_else(|| {
                let host = urls::display_host(base_url);
                (!host.is_empty()).then_some(host)
            })
            .unwrap_or_else(|| "Untitled page".to_string());
    }

    let mut page = Page::new(base_url, title, blocks, links);
    page.stats.source_bytes = html.len();
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(page: &Page) -> Vec<BlockKind> {
        page.blocks.iter().map(|b| b.kind).collect()
    }

    #[test]
    fn extracts_headings_paragraphs_and_inline_links() {
        let html = r#"
            <html><head><title>  Test   Page </title>
            <style>.hidden { display: none; } .lead { font-weight: bold; }</style>
            <script>alert('nope')</script></head>
            <body>
              <nav><a href="/nav">Navigation</a></nav>
              <article>
                <h1>Hello <em>world</em></h1>
                <p class="lead">First <a href="/docs">linked</a> paragraph with <code>code()</code>.</p>
                <p class="hidden">Secret</p>
                <div style="display:none">Also secret</div>
                <p>Bye.</p>
              </article>
              <footer>Copyright</footer>
            </body></html>
        "#;
        let page = extract_html(html, "https://example.com/start");
        assert_eq!(page.title, "Test Page");
        assert_eq!(page.blocks.len(), 3);
        assert_eq!(kinds(&page), vec![BlockKind::Heading(1), BlockKind::Paragraph, BlockKind::Paragraph]);
        assert_eq!(page.blocks[0].text(), "Hello world");
        assert!(page.blocks[0].spans[1].style.italic);
        assert_eq!(page.blocks[1].text(), "First linked paragraph with code().");
        let link_span = &page.blocks[1].spans[1];
        assert_eq!(link_span.text, "linked");
        let link_idx = link_span.style.link.unwrap();
        assert_eq!(page.links[link_idx], "https://example.com/docs");
        assert!(page.blocks[1].spans[3].style.code);
        assert!(page.blocks[1].spans[0].style.bold);
        assert_eq!(page.blocks[2].text(), "Bye.");
        assert!(page.plain_text_dump().contains("Hello world"));
        assert!(!page.plain_text_dump().contains("Secret"));
        assert!(!page.plain_text_dump().contains("Copyright"));
        assert!(!page.plain_text_dump().contains("Navigation"));
    }

    #[test]
    fn nested_lists_keep_depth_and_numbering() {
        let html = "<body><ul><li>One<ol start='3'><li>Three</li><li>Four</li></ol></li><li>Two</li></ul></body>";
        let page = extract_html(html, "https://example.com/");
        let items: Vec<_> = page
            .blocks
            .iter()
            .filter_map(|b| match b.kind {
                BlockKind::ListItem { ordered, number, depth } => Some((ordered, number, depth, b.text())),
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            vec![
                (false, 0, 0, "One".to_string()),
                (true, 3, 1, "Three".to_string()),
                (true, 4, 1, "Four".to_string()),
                (false, 0, 0, "Two".to_string()),
            ]
        );
    }

    #[test]
    fn pre_blocks_keep_whitespace() {
        let html = "<body><p>Intro</p><pre><code>fn main() {\n    println!(\"hi\");\n}\n</code></pre><p>Outro</p></body>";
        let page = extract_html(html, "https://example.com/");
        assert_eq!(kinds(&page), vec![BlockKind::Paragraph, BlockKind::Code, BlockKind::Paragraph]);
        assert_eq!(page.blocks[1].text(), "fn main() {\n    println!(\"hi\");\n}");
    }

    #[test]
    fn quotes_tables_and_rules_are_handled() {
        let html = "<body><blockquote><p>Quoted words.</p></blockquote><hr><table><tr><th>Name</th><th>Value</th></tr><tr><td>A</td><td>1</td></tr></table></body>";
        let page = extract_html(html, "https://example.com/");
        assert!(page.blocks.iter().any(|b| b.kind == BlockKind::Quote && b.text() == "Quoted words."));
        assert!(page.blocks.iter().any(|b| b.kind == BlockKind::Rule));
        assert!(page.blocks.iter().any(|b| b.text() == "Name · Value"));
        assert!(page.blocks.iter().any(|b| b.text() == "A · 1"));
    }

    #[test]
    fn hidden_class_and_inline_style_are_applied() {
        let html = r#"<body><style>.gone { display:none } #bye { display: none }</style><div class="gone">A</div><div id="bye">B</div><div style="visibility:hidden">C</div><p style="display:block">D</p></body>"#;
        let page = extract_html(html, "https://example.com/");
        assert_eq!(page.plain_text_dump(), "D");
    }

    #[test]
    fn br_creates_a_line_break_and_whitespace_collapses() {
        let html = "<body><p>Hello\n   world<br>second   line</p></body>";
        let page = extract_html(html, "https://example.com/");
        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].text(), "Hello world\nsecond line");
    }

    #[test]
    fn images_become_alt_text_placeholders() {
        let html = r#"<body><p>Before <img src="x.png" alt="A diagram"> after <img src="y.png" alt=""></p></body>"#;
        let page = extract_html(html, "https://example.com/");
        assert_eq!(page.blocks[0].text(), "Before [A diagram] after");
    }

    #[test]
    fn fallback_title_uses_h1_then_host() {
        let page = extract_html("<body><main><h1>Heading title</h1><p>Body</p></main></body>", "https://example.com/");
        assert_eq!(page.title, "Heading title");
        let page = extract_html("<body><p>Only body</p></body>", "https://www.example.com/");
        assert_eq!(page.title, "example.com");
    }

    #[test]
    fn malformed_html_does_not_panic() {
        let page = extract_html("<body><p>one <b>two <i>three</p></b> <ul><li>x</ul>", "https://example.com/");
        assert!(!page.blocks.is_empty());
    }

    #[test]
    fn home_page_extracts_cleanly() {
        let page = extract_html(crate::home::HOME_HTML, urls::HOME_URL);
        assert_eq!(page.title, "Feather Lite");
        assert!(page.links.len() >= 6);
        assert!(page.links.iter().any(|l| l == "feather://bookmarks"));
        assert!(page.links.iter().any(|l| l == "feather://history"));
        assert!(page.blocks.iter().any(|b| b.kind == BlockKind::Heading(1)));
        assert!(page.plain_text_dump().contains("Ctrl+L"));
    }

    fn language_menu(count: usize) -> String {
        let mut menu = String::new();
        for i in 0..count {
            menu.push_str(&format!("<li><a href='/lang/{i}'>Language number {i}</a></li>"));
        }
        menu
    }

    #[test]
    fn article_body_is_preferred_over_language_menus() {
        let body = concat!(
            "<p>Web browsers are software applications used to access information on the World Wide Web, ",
            "presenting pages of text and images to people around the world.</p>",
            "<p>This second paragraph adds enough prose for the extractor to identify the real article body.</p>"
        );
        let html = format!(
            "<html><head><title>Web browser - Wikipedia</title></head><body><main><header><h1>Web browser</h1>\
             <div><p>145 languages</p><ul>{}</ul></div></header>\
             <div id='mw-content-text' class='mw-body-content'><div class='mw-parser-output'>{body}</div></div>\
             </main></body></html>",
            language_menu(12)
        );
        let page = extract_html(&html, "https://en.wikipedia.org/wiki/Web_browser");
        let text = page.plain_text_dump();
        assert!(text.starts_with("Web browsers are software"), "got: {text}");
        assert!(!text.contains("145 languages"));
        assert!(!text.contains("Language number"));
        assert!(!page.links.iter().any(|l| l.contains("/lang/")));
    }

    #[test]
    fn long_link_only_lists_are_treated_as_menus() {
        let html = format!(
            "<body><article><header><h1>Title</h1><ul>{}</ul></header>\
             <p>Real article text with enough words to be recognised as prose by the reader extractor, \
             followed by a normal list that carries actual explanation.</p>\
             <ul><li>First real point with explanation</li><li>Second real point with explanation</li></ul></article></body>",
            language_menu(10)
        );
        let page = extract_html(&html, "https://example.com/");
        let text = page.plain_text_dump();
        assert!(!text.contains("Language number"), "menu leaked: {text}");
        assert!(text.contains("Real article text"));
        assert!(text.contains("First real point with explanation"));
        assert!(text.contains("Title"));
    }
}
