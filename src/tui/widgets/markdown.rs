#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// One styled run of text on a rendered line.
#[derive(Clone)]
pub struct Span {
    pub text: String,
    pub style: InlineStyle,
    /// Byte offset in the source where `text` is found as is; `None` for what the
    /// renderer adds (markers, padding, borders) or rewrites (entities).
    pub src: Option<usize>,
}

impl Span {
    pub(crate) fn plain(text: impl Into<String>, fg: crate::tui::theme::Color) -> Self {
        Self::of(
            text,
            InlineStyle {
                fg,
                bold: false,
                italic: false,
                underline: false,
                strikethrough: false,
            },
        )
    }

    fn of(text: impl Into<String>, style: InlineStyle) -> Self {
        Self {
            text: text.into(),
            style,
            src: None,
        }
    }

    /// Whether text found at `src` directly follows this span's text in the source.
    fn continued_by(&self, src: Option<usize>) -> bool {
        match (self.src, src) {
            (Some(start), Some(next)) => start + self.text.len() == next,
            (None, None) => true,
            _ => false,
        }
    }
}

/// One rendered row. `bg` set paints a code block line with that background instead of
/// the pane background; a theme with no code background leaves it `None`.
#[derive(Clone)]
pub struct MdLine {
    pub spans: Vec<Span>,
    pub bg: Option<crate::tui::theme::Color>,
}

impl MdLine {
    fn is_blank(&self) -> bool {
        self.spans.is_empty() && self.bg.is_none()
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct InlineStyle {
    pub fg: crate::tui::theme::Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

fn push_run(line: &mut Vec<Span>, text: &str, style: InlineStyle, src: Option<usize>) {
    match line.last_mut() {
        Some(last) if last.style == style && last.continued_by(src) => last.text.push_str(text),
        _ => line.push(Span {
            src,
            ..Span::of(text, style)
        }),
    }
}

/// The lines of `text`, each with its byte offset in `text`.
fn lines_with_offsets(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut offset = 0;
    text.split_inclusive('\n').map(move |raw| {
        let start = offset;
        offset += raw.len();
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        (start, line.strip_suffix('\r').unwrap_or(line))
    })
}

struct ItemCtx {
    marker: Span,
    marker_width: usize,
    flushed: bool,
    /// Quote depth when the item started: the quotes opened since are drawn right of it.
    quotes: usize,
}

/// Longest word a table column refuses to split when columns shrink to fit.
const MAX_WORD_FLOOR: usize = 12;

struct TableCtx {
    alignments: Vec<pulldown_cmark::Alignment>,
    rows: Vec<Vec<Vec<Span>>>,
    row: Vec<Vec<Span>>,
}

struct Renderer<'a> {
    theme: &'a crate::tui::theme::HelixTheme,
    width: usize,
    plain: InlineStyle,
    style: InlineStyle,
    stack: Vec<InlineStyle>,
    lines: Vec<MdLine>,
    content: Vec<Span>,
    quote_depth: usize,
    quote_fg: crate::tui::theme::Color,
    items: Vec<ItemCtx>,
    lists: Vec<Option<u64>>,
    in_code: bool,
    code_bg: Option<crate::tui::theme::Color>,
    table: Option<TableCtx>,
}

/// Paint style for one markdown span: its fg over `bg`, with the span's attributes.
pub(crate) fn span_style(span: &Span, bg: crate::tui::theme::Color) -> TuiStyle {
    let mut style = span.style.fg.on(bg);
    use r3bl_tui::tui_style_attrib;
    if span.style.bold {
        style.attribs.bold = Some(tui_style_attrib::Bold);
    }
    if span.style.italic {
        style.attribs.italic = Some(tui_style_attrib::Italic);
    }
    if span.style.underline {
        style.attribs.underline = Some(tui_style_attrib::Underline);
    }
    if span.style.strikethrough {
        style.attribs.strikethrough = Some(tui_style_attrib::Strikethrough);
    }
    style
}

/// A run of cells of one span that are all marked (selected or highlighted) or all not.
pub(crate) struct Piece<'a> {
    pub(crate) text: &'a str,
    pub(crate) span: &'a Span,
    pub(crate) marked: bool,
}

/// Cuts the spans of a row where `marked` source ranges begin and end. Cells the source
/// has no place for are marked when the text on both sides of them is.
pub(crate) fn row_pieces<'a>(spans: &'a [Span], marked: &[(usize, usize)]) -> Vec<Piece<'a>> {
    use unicode_segmentation::UnicodeSegmentation;
    if marked.is_empty() {
        return spans
            .iter()
            .map(|span| Piece {
                text: &span.text,
                span,
                marked: false,
            })
            .collect();
    }
    let mut runs: Vec<(&str, &Span, Option<bool>)> = Vec::with_capacity(spans.len());
    for span in spans {
        let Some(src) = span.src else {
            runs.push((&span.text, span, span.src.map(|_| false)));
            continue;
        };
        let mut start = 0;
        let mut state = None;
        for (at, _) in span.text.grapheme_indices(true) {
            let hit = marked
                .iter()
                .any(|&(lo, hi)| (lo..hi).contains(&(src + at)));
            if state.is_some_and(|state| state != hit) {
                runs.push((&span.text[start..at], span, state));
                start = at;
            }
            state = Some(hit);
        }
        if start < span.text.len() {
            runs.push((&span.text[start..], span, state));
        }
    }
    let states: Vec<Option<bool>> = runs.iter().map(|run| run.2).collect();
    runs.into_iter()
        .enumerate()
        .map(|(i, (text, span, state))| Piece {
            text,
            span,
            marked: state.unwrap_or_else(|| {
                let before = states[..i].iter().rev().find_map(|state| *state);
                let after = states[i + 1..].iter().find_map(|state| *state);
                before == Some(true) && after == Some(true)
            }),
        })
        .collect()
}

/// How a row's marked source ranges are painted: the colour laid over the text they
/// cover, and whether the text keeps the foreground it was rendered with.
pub(crate) struct Marks<'a> {
    pub(crate) ranges: &'a [(usize, usize)],
    pub(crate) bg: crate::tui::theme::Color,
    pub(crate) keep_fg: bool,
}

impl<'a> Marks<'a> {
    /// No marked range: the row is painted as the markdown rendered it.
    pub(crate) fn none(bg: crate::tui::theme::Color) -> Marks<'a> {
        Marks {
            ranges: &[],
            bg,
            keep_fg: true,
        }
    }
}

/// The colours of one painted row.
pub(crate) struct RowColors {
    /// The text of the spans the row paints.
    pub(crate) fg: crate::tui::theme::Color,
    /// The stripe behind the whole row.
    pub(crate) bg: crate::tui::theme::Color,
}

/// Paints one row of markdown spans at `origin`, `row` down: the stripe behind them in
/// `colors.bg`, then each span at its column, cut where the row runs out of `width`. The
/// cells a marked range covers take `marks.bg`, and their text a readable foreground
/// unless the caller keeps the rendered one.
pub(crate) fn paint_row(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    row: usize,
    spans: &[Span],
    colors: &RowColors,
    marks: &Marks<'_>,
    width: usize,
) {
    let (fg, bg) = (colors.fg, colors.bg);
    let stripe = fg.on(bg);
    *ops += RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(0) + vp_row(row as u16));
    *ops += RenderOpCommon::ApplyColors(Some(stripe));
    *ops += RenderOpIR::PaintTextWithAttributes(" ".repeat(width).into(), Some(stripe));
    let mut x = 0usize;
    for piece in row_pieces(spans, marks.ranges) {
        if x >= width {
            break;
        }
        let truncated;
        let text: &str = if x + crate::tui::widgets::text_layout::display_width(piece.text) > width
        {
            truncated =
                crate::tui::widgets::text_layout::truncate(piece.text, width.saturating_sub(x));
            truncated.as_str()
        } else {
            piece.text
        };
        let mut style = span_style(piece.span, bg);
        if piece.marked {
            style.color_bg = marks.bg.tui();
            if !marks.keep_fg {
                style.color_fg = crate::tui::widgets::contrast::ensure_readable_fg(
                    piece.span.style.fg,
                    marks.bg,
                )
                .tui();
            }
        }
        *ops +=
            RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(x as u16) + vp_row(row as u16));
        *ops += RenderOpCommon::ApplyColors(Some(style));
        *ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
        x += crate::tui::widgets::text_layout::display_width(text);
    }
}

/// Markdown laid out at a width with a theme, kept until any of the three moves. Both the
/// report window and a commit header hold one next to their text, so a frame that scrolls
/// a long document does not lay it out again.
#[derive(Clone)]
pub(crate) struct Rendered {
    width: usize,
    theme: String,
    source: String,
    pub(crate) lines: Vec<MdLine>,
    /// How many times the markdown was laid out, for the tests that pin the caching.
    #[cfg(test)]
    pub(crate) renders: usize,
}

impl Rendered {
    /// The lines of `text`, laid out again only when the width, the theme or `source`
    /// moved since the last call. `source` names what the text came from — a report
    /// passes `""` and replaces its cache with its text, a commit header passes the
    /// commit id — so a cache carried across a change of text is never reused.
    pub(crate) fn of<'a>(
        cache: &'a mut Option<Rendered>,
        source: &str,
        text: &str,
        theme: &crate::tui::theme::HelixTheme,
        width: usize,
    ) -> &'a [MdLine] {
        let stale = cache.as_ref().is_none_or(|cached| {
            cached.width != width || cached.theme != theme.name() || cached.source != source
        });
        if stale {
            #[cfg(test)]
            let renders = cache.as_ref().map_or(0, |cached| cached.renders) + 1;
            *cache = Some(Rendered {
                width,
                theme: theme.name().to_string(),
                source: source.to_string(),
                lines: render(text, theme, width),
                #[cfg(test)]
                renders,
            });
        }
        &cache.as_ref().expect("just laid out").lines
    }
}

/// Source offset of the cell at `col` of a row. A cell the source has no place for
/// (marker, padding, border) or a column past the text stands for the nearest cell
/// before it, or else after it.
pub(crate) fn offset_at(spans: &[Span], col: usize) -> Option<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut found = None;
    let mut x = 0;
    for span in spans {
        for (at, grapheme) in span.text.grapheme_indices(true) {
            if let Some(src) = span.src {
                if x > col {
                    return found.or(Some(src + at));
                }
                found = Some(src + at);
            }
            x += crate::tui::widgets::text_layout::display_width(grapheme);
        }
    }
    found
}

/// Paints `rows` screen rows of `lines` from `scroll` down at `origin`, in a box `width`
/// wide: every row's stripe in `colors.bg`, a line that carries a code background painted
/// with it. Row `rows.start + i` shows `lines[scroll + i]`.
pub(crate) fn paint_rows(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    lines: &[MdLine],
    scroll: usize,
    rows: std::ops::Range<usize>,
    width: usize,
    colors: &RowColors,
) {
    for (row_offset, row) in rows.enumerate() {
        let line = lines.get(scroll + row_offset);
        paint_row(
            ops,
            origin,
            row,
            line.map_or(&[][..], |line| &line.spans),
            &RowColors {
                fg: colors.fg,
                bg: line.and_then(|line| line.bg).unwrap_or(colors.bg),
            },
            &Marks::none(colors.bg),
            width,
        );
    }
}

/// Renders markdown to styled lines fitted to `width`, colored from the theme's
/// `markup.*` scopes. Attributes (bold, italic, …) come from the markdown element;
/// colors come from the theme.
pub(crate) fn render(
    source: &str,
    theme: &crate::tui::theme::HelixTheme,
    width: usize,
) -> Vec<MdLine> {
    render_with(source, theme, width, false)
}

/// Text that parses as a block is shown as typed, so a title starting with `-` or `#` keeps it.
pub(crate) fn render_inline(
    source: &str,
    theme: &crate::tui::theme::HelixTheme,
    width: usize,
    bold: bool,
) -> Vec<MdLine> {
    use pulldown_cmark::Event;
    use pulldown_cmark::Tag;
    use pulldown_cmark::TagEnd;
    let mut paragraphs = 0;
    let inline_only = pulldown_cmark::Parser::new_ext(source, inline_options()).all(|event| {
        match event {
            Event::Start(Tag::Paragraph) => paragraphs += 1,
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. })
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link,
            )
            | Event::Text(_)
            | Event::Code(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::InlineHtml(_) => {}
            _ => return false,
        }
        paragraphs <= 1
    });
    if inline_only {
        let lines = render_with(source, theme, width, bold);
        if !lines.is_empty() {
            return lines;
        }
    }
    let style = Renderer::new(theme, width).plain;
    crate::tui::widgets::text_layout::wrap(source, width)
        .into_iter()
        .map(|(start, text)| MdLine {
            spans: vec![Span {
                src: Some(start),
                ..Span::of(text, InlineStyle { bold, ..style })
            }],
            bg: None,
        })
        .collect()
}

fn inline_options() -> pulldown_cmark::Options {
    pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_TASKLISTS
        | pulldown_cmark::Options::ENABLE_TABLES
}

fn render_with(
    source: &str,
    theme: &crate::tui::theme::HelixTheme,
    width: usize,
    bold: bool,
) -> Vec<MdLine> {
    let mut r = Renderer::new(theme, width);
    r.plain.bold = bold;
    r.style = r.plain;
    for (event, range) in
        pulldown_cmark::Parser::new_ext(source, inline_options()).into_offset_iter()
    {
        let verbatim =
            |text: &str| (source.get(range.clone()) == Some(text)).then_some(range.start);
        match event {
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Paragraph) => {}
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Paragraph) => {
                r.flush_content();
                r.push_blank();
            }
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Heading { level, .. }) => {
                r.start_heading(level)
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Heading(_)) => {
                r.end_style();
                r.flush_content();
                r.push_blank();
            }
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::BlockQuote(_)) => {
                r.flush_pending_text();
                r.start_style(InlineStyle {
                    fg: r.fg("markup.quote"),
                    ..r.plain
                });
                r.quote_fg = r.fg("markup.quote");
                r.quote_depth += 1;
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::BlockQuote(_)) => {
                r.quote_depth -= 1;
                r.end_style();
                r.push_blank();
            }
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(_)) => {
                r.flush_pending_text();
                r.in_code = true;
                r.code_bg = r.theme.ui.ruler;
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                // An empty fence that opens an item has no line to take its marker,
                // so the marker is flushed here, before the blank.
                r.flush_content();
                r.in_code = false;
                r.code_bg = None;
                r.push_blank();
            }
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::List(start)) => {
                r.flush_content();
                r.lists.push(start);
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::List(_)) => {
                r.lists.pop();
                if r.lists.is_empty() {
                    r.push_blank();
                }
            }
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Item) => r.start_item(),
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Item) => {
                r.flush_content();
                r.items.pop();
            }
            pulldown_cmark::Event::TaskListMarker(checked) => r.task_marker(checked),
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Table(alignments)) => {
                r.flush_content();
                r.table = Some(TableCtx {
                    alignments,
                    rows: Vec::new(),
                    row: Vec::new(),
                });
            }
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::TableHead) => {
                r.start_style(InlineStyle {
                    bold: true,
                    ..r.style
                })
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::TableHead) => {
                r.end_style();
                r.end_table_row();
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::TableRow) => r.end_table_row(),
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::TableCell) => r.end_table_cell(),
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Table) => {
                r.flush_table();
                r.push_blank();
            }
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Emphasis) => {
                let mut style = r.style;
                if let Some(fg) = r.exact_fg("markup.italic") {
                    style.fg = fg;
                }
                style.italic = true;
                r.start_style(style);
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Emphasis) => r.end_style(),
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Strong) => {
                let mut style = r.style;
                if let Some(fg) = r.exact_fg("markup.bold") {
                    style.fg = fg;
                }
                style.bold = true;
                r.start_style(style);
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Strong) => r.end_style(),
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Strikethrough) => {
                let mut style = r.style;
                if let Some(fg) = r.exact_fg("markup.strikethrough") {
                    style.fg = fg;
                }
                style.strikethrough = true;
                r.start_style(style);
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Strikethrough) => r.end_style(),
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { .. }) => {
                let mut style = r.style;
                if let Some(fg) = r.exact_fg("markup.link.text") {
                    style.fg = fg;
                }
                style.underline = true;
                r.start_style(style);
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Link) => r.end_style(),
            pulldown_cmark::Event::Text(text) if r.in_code => {
                r.push_code_lines(&text, verbatim(&text))
            }
            pulldown_cmark::Event::Text(text) => r.push_content(&text, r.style, verbatim(&text)),
            pulldown_cmark::Event::Code(text) => r.push_content(
                &text,
                InlineStyle {
                    fg: r.fg("markup.raw"),
                    ..r.style
                },
                source
                    .get(range.clone())
                    .and_then(|code| code.find(&*text))
                    .map(|at| range.start + at),
            ),
            pulldown_cmark::Event::SoftBreak => r.push_content(" ", r.style, None),
            pulldown_cmark::Event::HardBreak => r.flush_content(),
            pulldown_cmark::Event::Rule => {
                let style = InlineStyle {
                    fg: r.fg("comment"),
                    ..r.plain
                };
                r.lines.push(MdLine {
                    spans: vec![Span::of("─".repeat(r.width), style)],
                    bg: None,
                });
                r.push_blank();
            }
            pulldown_cmark::Event::InlineHtml(text) if r.table.is_some() => {
                if is_line_break_tag(&text) {
                    r.push_content(" ", r.style, None);
                } else {
                    r.push_content(&text, r.style, verbatim(&text));
                }
            }
            pulldown_cmark::Event::InlineHtml(text) => {
                r.push_content(&text, r.style, verbatim(&text));
            }
            pulldown_cmark::Event::Html(text) => {
                let style = InlineStyle {
                    fg: r.fg("comment"),
                    ..r.plain
                };
                let src = verbatim(&text);
                r.flush_pending_text();
                // Unlike a paragraph's, its spaces stay as typed.
                for (at, line) in lines_with_offsets(&text) {
                    r.push_html_line(line, style, src.map(|start| start + at));
                }
            }
            _ => {}
        }
    }
    while r.lines.last().is_some_and(MdLine::is_blank) {
        r.lines.pop();
    }
    r.lines
}

impl Renderer<'_> {
    fn new(theme: &crate::tui::theme::HelixTheme, width: usize) -> Renderer<'_> {
        let text_fg = theme.ui.text;
        let plain = InlineStyle {
            fg: text_fg,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
        };
        Renderer {
            theme,
            width,
            plain,
            style: plain,
            stack: Vec::new(),
            lines: Vec::new(),
            content: Vec::new(),
            quote_depth: 0,
            quote_fg: text_fg,
            items: Vec::new(),
            lists: Vec::new(),
            in_code: false,
            code_bg: None,
            table: None,
        }
    }

    fn fg(&self, scope: &str) -> crate::tui::theme::Color {
        self.theme.color_for_scope(scope)
    }

    fn exact_fg(&self, scope: &str) -> Option<crate::tui::theme::Color> {
        self.theme.exact_fg(scope)
    }

    fn start_style(&mut self, style: InlineStyle) {
        self.stack.push(self.style);
        self.style = style;
    }

    fn end_style(&mut self) {
        self.style = self.stack.pop().unwrap_or(self.plain);
    }

    /// Ends the text of a tight list item before a block opens inside it. Unlike
    /// `flush_content` it leaves an item's bare marker alone, so `- > quoted`
    /// keeps the marker on the quote's line.
    fn flush_pending_text(&mut self) {
        if !self.content.is_empty() {
            self.flush_content();
        }
    }

    fn start_heading(&mut self, level: pulldown_cmark::HeadingLevel) {
        self.flush_pending_text();
        let scope = match level {
            pulldown_cmark::HeadingLevel::H1 => "markup.heading.1",
            pulldown_cmark::HeadingLevel::H2 => "markup.heading.2",
            pulldown_cmark::HeadingLevel::H3 => "markup.heading.3",
            pulldown_cmark::HeadingLevel::H4 => "markup.heading.4",
            pulldown_cmark::HeadingLevel::H5 => "markup.heading.5",
            pulldown_cmark::HeadingLevel::H6 => "markup.heading.6",
        };
        self.start_style(InlineStyle {
            fg: self.fg(scope),
            bold: true,
            ..self.plain
        });
    }

    fn start_item(&mut self) {
        let marker_text = match self.lists.last_mut() {
            Some(Some(next)) => {
                let marker = format!("{next}. ");
                *next += 1;
                marker
            }
            _ => "• ".to_string(),
        };
        let style = InlineStyle {
            fg: self.fg("markup.list"),
            ..self.plain
        };
        let marker_width = crate::tui::widgets::text_layout::display_width(&marker_text);
        self.items.push(ItemCtx {
            marker: Span::of(marker_text, style),
            marker_width,
            flushed: false,
            quotes: self.quote_depth,
        });
    }

    fn task_marker(&mut self, checked: bool) {
        let (glyph, scope) = if checked {
            ("☑ ", "markup.list.checked")
        } else {
            ("☐ ", "markup.list.unchecked")
        };
        let style = InlineStyle {
            fg: self
                .exact_fg(scope)
                .unwrap_or_else(|| self.fg("markup.list")),
            ..self.plain
        };
        let Some(item) = self.items.last_mut() else {
            return;
        };
        item.marker = Span::of(glyph, style);
        item.marker_width = crate::tui::widgets::text_layout::display_width(glyph);
    }

    fn push_content(&mut self, text: &str, style: InlineStyle, src: Option<usize>) {
        push_run(&mut self.content, text, style, src);
    }

    /// One line of block HTML, wrapped, behind the prefixes of the items and quotes around it.
    fn push_html_line(&mut self, line: &str, style: InlineStyle, src: Option<usize>) {
        let (first, cont) = self.prefixes();
        let room = self.width.saturating_sub(spans_width(&cont)).max(1);
        let mut prefix = first;
        for (piece_at, piece) in crate::tui::widgets::text_layout::wrap(line, room) {
            let mut spans = std::mem::replace(&mut prefix, cont.clone());
            if !piece.is_empty() {
                spans.push(Span {
                    src: src.map(|start| start + piece_at),
                    ..Span::of(piece, style)
                });
            }
            self.lines.push(MdLine { spans, bg: None });
        }
        if let Some(item) = self.items.last_mut() {
            item.flushed = true;
        }
    }

    /// The lines of a code block, wrapped, behind the prefixes of the items and quotes
    /// around it. The background stripe covers the whole row, prefix included.
    fn push_code_lines(&mut self, text: &str, src: Option<usize>) {
        let bg = self.code_bg;
        let style = InlineStyle {
            fg: self.fg("markup.raw"),
            ..self.plain
        };
        let (first, cont) = self.prefixes();
        let room = self.width.saturating_sub(spans_width(&cont)).max(1);
        let mut prefix = first;
        for (at, line) in lines_with_offsets(text) {
            for (piece_at, piece) in crate::tui::widgets::text_layout::wrap(line, room) {
                let mut spans = std::mem::replace(&mut prefix, cont.clone());
                spans.push(Span {
                    src: src.map(|start| start + at + piece_at),
                    ..Span::of(piece, style)
                });
                self.lines.push(MdLine { spans, bg });
            }
        }
        if let Some(item) = self.items.last_mut() {
            item.flushed = true;
        }
    }

    fn prefixes(&self) -> (Vec<Span>, Vec<Span>) {
        let quote_style = InlineStyle {
            fg: self.quote_fg,
            ..self.plain
        };
        let mut first = Vec::new();
        let mut cont = Vec::new();
        let mut drawn = 0;
        let mut quotes_up_to = |depth: usize, first: &mut Vec<Span>, cont: &mut Vec<Span>| {
            for _ in drawn..depth {
                first.push(Span::of("> ", quote_style));
                cont.push(Span::of("> ", quote_style));
            }
            drawn = drawn.max(depth);
        };
        for item in &self.items {
            quotes_up_to(item.quotes, &mut first, &mut cont);
            if item.flushed {
                first.push(Span::of(" ".repeat(item.marker_width), self.plain));
            } else {
                first.push(item.marker.clone());
            }
            cont.push(Span::of(" ".repeat(item.marker_width), self.plain));
        }
        quotes_up_to(self.quote_depth, &mut first, &mut cont);
        (first, cont)
    }

    fn flush_content(&mut self) {
        let item_pending = self.items.last().is_some_and(|item| !item.flushed);
        if self.content.is_empty() && !item_pending {
            return;
        }
        let (first, cont) = self.prefixes();
        for spans in wrap_spans(&self.content, self.width, first, cont) {
            self.lines.push(MdLine { spans, bg: None });
        }
        if let Some(item) = self.items.last_mut() {
            item.flushed = true;
        }
        self.content.clear();
    }

    fn end_table_cell(&mut self) {
        let cell = std::mem::take(&mut self.content);
        if let Some(table) = self.table.as_mut() {
            table.row.push(cell);
        }
    }

    fn end_table_row(&mut self) {
        if let Some(table) = self.table.as_mut() {
            let row = std::mem::take(&mut table.row);
            table.rows.push(row);
        }
    }

    fn flush_table(&mut self) {
        let Some(table) = self.table.take() else {
            return;
        };
        let (first, cont) = self.prefixes();
        let width = self.width.saturating_sub(spans_width(&cont)).max(1);
        let lines = self
            .table_grid(&table, width)
            .unwrap_or_else(|| self.table_stacked(&table, width));
        for (i, spans) in lines.into_iter().enumerate() {
            let mut line = if i == 0 { first.clone() } else { cont.clone() };
            line.extend(spans);
            self.lines.push(MdLine {
                spans: line,
                bg: None,
            });
        }
        if let Some(item) = self.items.last_mut() {
            item.flushed = true;
        }
    }

    /// Lays the table out as aligned columns, or `None` when they cannot fit `width`.
    fn table_grid(&self, table: &TableCtx, width: usize) -> Option<Vec<Vec<Span>>> {
        let columns = table.alignments.len();
        let avail = width.checked_sub(3 * columns.saturating_sub(1))?;
        let mut widths = vec![1usize; columns];
        let mut floors = vec![1usize; columns];
        for row in &table.rows {
            for ((cell, width), floor) in row.iter().zip(&mut widths).zip(&mut floors) {
                let word_widths: Vec<usize> = split_words(cell)
                    .iter()
                    .map(|word| spans_width(word))
                    .collect();
                let natural =
                    word_widths.iter().sum::<usize>() + word_widths.len().saturating_sub(1);
                let longest = word_widths.iter().copied().max().unwrap_or(0);
                *width = (*width).max(natural);
                *floor = (*floor).max(longest.min(MAX_WORD_FLOOR));
            }
        }
        if floors.iter().sum::<usize>() > avail {
            return None;
        }
        while widths.iter().sum::<usize>() > avail {
            let widest = widths
                .iter_mut()
                .zip(&floors)
                .filter(|(width, floor)| **width > **floor)
                .map(|(width, _)| width)
                .max_by_key(|width| **width)?;
            *widest -= 1;
        }

        let rule_style = InlineStyle {
            fg: self.fg("comment"),
            ..self.plain
        };
        let rule = widths
            .iter()
            .map(|width| "─".repeat(*width))
            .collect::<Vec<_>>()
            .join("─┼─");
        let rows: Vec<Vec<_>> = table
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .zip(&widths)
                    .map(|(cell, width)| wrap_spans(cell, *width, Vec::new(), Vec::new()))
                    .collect()
            })
            .collect();
        let body_wraps = rows.iter().skip(1).flatten().any(|cell| cell.len() > 1);
        let mut out = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            if r > 1 && body_wraps {
                out.push(vec![Span::of(rule.clone(), rule_style)]);
            }
            let height = row.iter().map(Vec::len).max().unwrap_or(1);
            for k in 0..height {
                let mut line = Vec::new();
                let cells = row.iter().zip(&widths).zip(&table.alignments);
                for (c, ((cell, width), alignment)) in cells.enumerate() {
                    if c > 0 {
                        line.push(Span::of(" │ ", rule_style));
                    }
                    let spans = cell.get(k).map_or(&[][..], Vec::as_slice);
                    let pad = width.saturating_sub(spans_width(spans));
                    let (left, right) = match alignment {
                        pulldown_cmark::Alignment::Right => (pad, 0),
                        pulldown_cmark::Alignment::Center => (pad / 2, pad - pad / 2),
                        pulldown_cmark::Alignment::Left | pulldown_cmark::Alignment::None => {
                            (0, pad)
                        }
                    };
                    if left > 0 {
                        line.push(Span::of(" ".repeat(left), self.plain));
                    }
                    line.extend(spans.iter().cloned());
                    if right > 0 && c + 1 < columns {
                        line.push(Span::of(" ".repeat(right), self.plain));
                    }
                }
                out.push(line);
            }
            if r == 0 {
                out.push(vec![Span::of(rule.clone(), rule_style)]);
            }
        }
        Some(out)
    }

    /// Lays the table out as one `Header: value` record per body row.
    fn table_stacked(&self, table: &TableCtx, width: usize) -> Vec<Vec<Span>> {
        let rule_style = InlineStyle {
            fg: self.fg("comment"),
            ..self.plain
        };
        let label_style = InlineStyle {
            bold: true,
            ..self.style
        };
        let Some((head, body)) = table.rows.split_first() else {
            return Vec::new();
        };
        if body.is_empty() {
            let mut content = Vec::new();
            for (c, cell) in head.iter().enumerate() {
                if c > 0 {
                    content.push(Span::of(" │ ", rule_style));
                }
                content.extend(cell.iter().cloned());
            }
            return wrap_spans(&content, width, Vec::new(), Vec::new());
        }
        let mut out = Vec::new();
        for (r, row) in body.iter().enumerate() {
            if r > 0 {
                out.push(vec![Span::of("─".repeat(width), rule_style)]);
            }
            for (label, cell) in head.iter().zip(row) {
                // A header repeated on every record is no longer one place in the source.
                let mut content: Vec<Span> = label
                    .iter()
                    .map(|span| Span {
                        src: None,
                        ..span.clone()
                    })
                    .collect();
                if !label.is_empty() {
                    push_run(&mut content, ": ", label_style, None);
                }
                content.extend(cell.iter().cloned());
                if content.is_empty() {
                    continue;
                }
                out.extend(wrap_spans(&content, width, Vec::new(), Vec::new()));
            }
        }
        out
    }

    fn push_blank(&mut self) {
        if self.lines.is_empty() || self.lines.last().is_some_and(MdLine::is_blank) {
            return;
        }
        self.lines.push(MdLine {
            spans: Vec::new(),
            bg: None,
        });
    }
}

fn spans_width(spans: &[Span]) -> usize {
    spans
        .iter()
        .map(|s| crate::tui::widgets::text_layout::display_width(&s.text))
        .sum()
}

fn is_line_break_tag(html: &str) -> bool {
    html.trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim()
        .eq_ignore_ascii_case("br")
}

/// Word-wraps styled runs to `width` columns, prepending `first_prefix` to the first
/// line and `cont_prefix` (whose width is the hanging indent) to the rest. Words longer
/// than a line are split on grapheme boundaries. Whitespace collapses to single spaces.
fn wrap_spans(
    content: &[Span],
    width: usize,
    first_prefix: Vec<Span>,
    cont_prefix: Vec<Span>,
) -> Vec<Vec<Span>> {
    use unicode_segmentation::UnicodeSegmentation;
    let cont_width: usize = cont_prefix
        .iter()
        .map(|s| crate::tui::widgets::text_layout::display_width(&s.text))
        .sum();
    let eff = width.saturating_sub(cont_width).max(1);
    let words = split_words(content);
    let mut lines: Vec<Vec<Span>> = Vec::new();
    let mut line: Vec<Span> = Vec::new();
    let mut used = 0;
    for word in &words {
        let word_width: usize = word
            .iter()
            .map(|s| crate::tui::widgets::text_layout::display_width(&s.text))
            .sum();
        let sep = usize::from(!line.is_empty());
        if used + sep + word_width <= eff {
            if sep == 1
                && let Some(last) = line.last()
            {
                // The space stands for the source byte between two words one byte apart.
                let style = last.style;
                let end = last.src.map(|start| start + last.text.len());
                let adjoining = end.is_some_and(|end| word[0].src == Some(end + 1));
                let src = end.filter(|_| adjoining && last.style == word[0].style);
                push_run(&mut line, " ", style, src);
            }
            for run in word {
                push_run(&mut line, &run.text, run.style, run.src);
            }
            used += sep + word_width;
        } else if word_width > eff {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            for run in word {
                for (at, grapheme) in run.text.grapheme_indices(true) {
                    let w = crate::tui::widgets::text_layout::display_width(grapheme);
                    if used + w > eff && used > 0 {
                        lines.push(std::mem::take(&mut line));
                        used = 0;
                    }
                    let src = run.src.map(|start| start + at);
                    push_run(&mut line, grapheme, run.style, src);
                    used += w;
                }
            }
        } else {
            lines.push(std::mem::take(&mut line));
            for run in word {
                push_run(&mut line, &run.text, run.style, run.src);
            }
            used = word_width;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    let mut out: Vec<Vec<Span>> = Vec::new();
    for (i, spans) in lines.into_iter().enumerate() {
        let mut line = if i == 0 {
            first_prefix.clone()
        } else {
            cont_prefix.clone()
        };
        line.extend(spans);
        out.push(line);
    }
    if out.is_empty() {
        out.push(first_prefix);
    }
    out
}

/// Splits styled runs into words on whitespace, merging runs of the same style.
fn split_words(content: &[Span]) -> Vec<Vec<Span>> {
    let mut words: Vec<Vec<Span>> = Vec::new();
    let mut word: Vec<Span> = Vec::new();
    for span in content {
        use unicode_segmentation::UnicodeSegmentation;
        for (at, grapheme) in span.text.grapheme_indices(true) {
            if grapheme.chars().all(char::is_whitespace) {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            } else {
                let src = span.src.map(|start| start + at);
                push_run(&mut word, grapheme, span.style, src);
            }
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod marks_tests {
    use super::*;
    use crate::tui::theme::Color;

    fn span(text: &str, src: Option<usize>, fg: Color) -> Span {
        Span {
            src,
            ..Span::plain(text, fg)
        }
    }

    #[test]
    fn row_pieces_cut_spans_at_the_marks_and_fill_the_gaps_between_them() {
        let spans = [
            span("one", Some(0), Color::from_u8(0, 0, 0)),
            span(" ", None, Color::from_u8(0, 0, 0)),
            span("two", Some(8), Color::from_u8(0, 0, 0)),
        ];
        let pieces = |marked: &[(usize, usize)]| -> Vec<(String, bool)> {
            row_pieces(&spans, marked)
                .iter()
                .map(|piece| (piece.text.to_string(), piece.marked))
                .collect()
        };
        let piece = |text: &str, marked: bool| (text.to_string(), marked);
        assert_eq!(
            pieces(&[]),
            [piece("one", false), piece(" ", false), piece("two", false)]
        );
        assert_eq!(
            pieces(&[(1, 11)]),
            [
                piece("o", false),
                piece("ne", true),
                piece(" ", true),
                piece("two", true)
            ]
        );
        assert_eq!(
            pieces(&[(0, 3)]),
            [piece("one", true), piece(" ", false), piece("two", false)]
        );
    }

    #[test]
    fn paint_row_paints_nothing_past_the_end_of_the_row() {
        let black = Color::from_u8(0, 0, 0);
        let spans = [span("abcd", None, black), span("efgh", None, black)];
        let mut ops = RenderOpIRVec::new();
        paint_row(
            &mut ops,
            vp_col(0) + vp_row(0),
            0,
            &spans,
            &RowColors {
                fg: black,
                bg: black,
            },
            &Marks::none(black),
            3,
        );
        let painted: Vec<String> = ops
            .list
            .iter()
            .filter_map(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, _) => Some(text.to_string()),
                _ => None,
            })
            .collect();
        // The stripe, then the first span cut to the row; the second span is not painted.
        assert_eq!(painted, ["   ", "abc"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::Color;

    fn span(text: &str, src: Option<usize>) -> Span {
        Span {
            src,
            ..Span::plain(text, Color::from_u8(0, 0, 0))
        }
    }

    /// A click lands on a cell, and the source needs to know which byte that cell came
    /// from: a marker or a padding cell stands for the nearest cell of the text.
    #[test]
    fn offset_at_maps_a_column_to_the_nearest_source_cell() {
        let spans = [
            span("• ", None),
            span("héllo", Some(2)),
            span(" ", None),
            span("wörld", Some(10)),
        ];
        assert_eq!(offset_at(&spans, 0), Some(2));
        assert_eq!(offset_at(&spans, 2), Some(2));
        assert_eq!(offset_at(&spans, 4), Some(5));
        assert_eq!(offset_at(&spans, 7), Some(7));
        assert_eq!(offset_at(&spans, 8), Some(10));
        assert_eq!(offset_at(&spans, 100), Some(15));
        assert_eq!(offset_at(&[span("───", None)], 1), None);
    }

    fn theme() -> crate::tui::theme::HelixTheme {
        use crate::tui::theme::HelixTheme;
        HelixTheme::bundled_default()
    }

    fn render_md(src: &str, width: usize) -> Vec<MdLine> {
        render(src, &theme(), width)
    }

    fn text(line: &MdLine) -> String {
        line.spans.iter().map(|s| s.text.as_str()).collect()
    }

    fn texts(src: &str, width: usize) -> Vec<String> {
        render_md(src, width).iter().map(text).collect()
    }

    #[test]
    fn an_inline_title_styles_code_and_bold_and_keeps_source_offsets() {
        let lines = render_inline("Fix `parse_all` in **core**", &theme(), 80, true);
        assert_eq!(lines.len(), 1);
        assert_eq!(text(&lines[0]), "Fix parse_all in core");
        let code = lines[0]
            .spans
            .iter()
            .find(|s| s.text == "parse_all")
            .unwrap();
        assert_eq!(code.src, Some(5));
        assert!(code.style.bold, "the title is bold throughout");
        let core = lines[0].spans.iter().find(|s| s.text == "core").unwrap();
        assert_eq!(core.src, Some(21));
        assert_ne!(code.style.fg, lines[0].spans[0].style.fg);
    }

    #[test]
    fn an_inline_title_that_parses_as_a_block_is_shown_as_typed() {
        for title in [
            "- foo",
            "# foo",
            "> foo",
            "1. foo",
            "---",
            "one\n\ntwo",
            "[bug]: crash",
            "[](x)",
        ] {
            let lines = render_inline(title, &theme(), 80, false);
            let shown: Vec<String> = lines.iter().map(text).collect();
            assert_eq!(shown.join("\n"), title);
            assert_eq!(lines[0].spans[0].src, Some(0), "{title}");
        }
    }

    const TABLE: &str = "\
| Option | Cost | Notes |
|:--|--:|:-:|
| `wrap` cells | 12 | Rows grow **taller**; nothing is lost |
| truncate | 3 | Loses text, stays one row |
";

    #[test]
    fn inline_html_stays_where_it_was_typed() {
        assert_eq!(
            texts("returns Vec<String> here", 40),
            ["returns Vec<String> here"]
        );
    }

    #[test]
    fn block_html_keeps_the_prefix_of_its_item_and_quote() {
        let item = texts("- note:\n  <div>x</div>", 40);
        assert_eq!(item[0], "• note:");
        assert_eq!(item[1], "  <div>x</div>", "{item:?}");
        let quote = texts("> <div>x</div>", 40);
        assert_eq!(quote, ["> <div>x</div>"]);
        let bare = texts("- <div>x</div>", 40);
        assert_eq!(bare, ["• <div>x</div>"]);
        assert_eq!(texts("<div>x</div>", 40), ["<div>x</div>"]);
    }

    #[test]
    fn block_html_keeps_its_spaces_and_wraps_behind_the_prefix() {
        assert_eq!(
            texts("<pre>\n  a   b\n    c\n</pre>", 40),
            ["<pre>", "  a   b", "    c", "</pre>"]
        );
        let long = texts("> <div>aaaa bbbb cccc</div>", 12);
        assert!(
            long.len() > 1 && long.iter().all(|l| l.starts_with("> ")),
            "{long:?}"
        );
        let blank = texts("- note:\n  <!--\n\n  -->", 40);
        assert_eq!(blank[..3], ["• note:", "  <!--", "  "], "{blank:?}");
    }

    #[test]
    fn code_blocks_keep_the_prefix_of_their_item_and_quote() {
        let item = texts("- item\n\n  ```\n  code\n  ```", 40);
        assert_eq!(item[..3], ["• item", "", "  code"], "{item:?}");
        assert_eq!(texts("> ```\n> code\n> ```", 40), ["> code"]);
        assert_eq!(texts("- ```\n  code\n  ```", 40), ["• code"]);
        assert_eq!(
            texts("- a\n- ```\n  ```\n- b", 40),
            ["• a", "• ", "", "• b"]
        );
        assert_eq!(texts("```\ncode\n```", 40), ["code"]);
        let long = texts("> ```\n> aaaabbbbccccdddd\n> ```", 10);
        assert!(
            long.len() > 1 && long.iter().all(|l| l.starts_with("> ")),
            "{long:?}"
        );
    }

    #[test]
    fn a_quote_in_an_item_is_drawn_right_of_the_item_marker() {
        assert_eq!(texts("- > text", 40), vec!["• > text"]);
        assert_eq!(texts("- a\n  > b\n  > c", 40), vec!["• a", "  > b c"]);
        assert_eq!(texts("> - a\n>   > b", 40), vec!["> • a", ">   > b"]);
    }

    #[test]
    fn a_quote_or_heading_in_a_tight_item_starts_its_own_line() {
        let quote = texts("- note:\n  > quoted", 40);
        assert_eq!(quote[0], "• note:");
        assert!(quote[1].contains("quoted"), "{quote:?}");
        let heading = texts("- note:\n  # Title", 40);
        assert_eq!(heading[0], "• note:");
        assert!(heading[1].contains("Title"), "{heading:?}");
    }

    #[test]
    fn table_columns_line_up_under_a_ruled_bold_header() {
        let lines = render_md("| a | b |\n|---|---|\n| one | two |\n| three | 4 |", 40);
        let texts: Vec<String> = lines.iter().map(text).collect();
        assert_eq!(
            texts,
            ["a     │ b", "──────┼────", "one   │ two", "three │ 4"]
        );
        assert!(lines[0].spans[0].style.bold);
        assert!(!lines[2].spans[0].style.bold);
        assert_eq!(
            lines[1].spans[0].style.fg,
            theme().color_for_scope("comment")
        );
    }

    #[test]
    fn table_cells_follow_the_column_alignment() {
        assert_eq!(
            texts(TABLE, 80),
            [
                "Option     │ Cost │               Notes",
                "───────────┼──────┼──────────────────────────────────",
                "wrap cells │   12 │ Rows grow taller; nothing is lost",
                "truncate   │    3 │     Loses text, stays one row",
            ]
        );
    }

    #[test]
    fn table_cells_wrap_in_their_column_with_rules_between_rows() {
        assert_eq!(
            texts(TABLE, 44),
            [
                "Option     │ Cost │          Notes",
                "───────────┼──────┼─────────────────────────",
                "wrap cells │   12 │    Rows grow taller;",
                "           │      │     nothing is lost",
                "───────────┼──────┼─────────────────────────",
                "truncate   │    3 │  Loses text, stays one",
                "           │      │           row",
            ]
        );
    }

    #[test]
    fn table_too_wide_for_the_pane_stacks_one_record_per_row() {
        assert_eq!(
            texts(TABLE, 24),
            [
                "Option: wrap cells",
                "Cost: 12",
                "Notes: Rows grow taller;",
                "nothing is lost",
                "────────────────────────",
                "Option: truncate",
                "Cost: 3",
                "Notes: Loses text, stays",
                "one row",
            ]
        );
    }

    #[test]
    fn stacked_table_with_only_a_header_shows_its_cells_on_one_line() {
        let src = "| alpha | beta | gamma |\n|---|---|---|";
        assert_eq!(texts(src, 12), ["alpha │ beta", "│ gamma"]);
    }

    #[test]
    fn table_in_a_list_item_is_indented_under_the_marker() {
        let src = "- item:\n\n  | a | b |\n  |---|--:|\n  | 1 | 22 |\n";
        assert_eq!(
            texts(src, 30),
            ["• item:", "", "  a │  b", "  ──┼───", "  1 │ 22"]
        );
    }

    #[test]
    fn line_break_tag_in_a_table_cell_becomes_a_space() {
        let src = "| a | b |\n|---|---|\n| one<br>two | x |";
        assert_eq!(texts(src, 30)[2], "one two │ x");
    }

    #[test]
    fn table_lines_never_exceed_the_width() {
        for width in 1..=100 {
            for line in texts(TABLE, width) {
                assert!(
                    crate::tui::widgets::text_layout::display_width(&line) <= width,
                    "{width}: {line:?}"
                );
            }
        }
    }

    #[test]
    fn nested_list_in_a_tight_item_keeps_one_marker_per_line() {
        let src = "4. Limits.\n   - Today\n   - Summary\n5. One call\n";
        let lines: Vec<String> = render_md(src, 60).iter().map(text).collect();
        assert_eq!(
            lines,
            ["4. Limits.", "   • Today", "   • Summary", "5. One call"]
        );
    }

    #[test]
    fn second_paragraph_of_a_loose_item_is_indented_not_renumbered() {
        let lines: Vec<String> = render_md("1. first\n\n   second\n", 60)
            .iter()
            .map(text)
            .collect();
        assert_eq!(lines, ["1. first", "", "   second"]);
    }

    #[test]
    fn heading_takes_the_theme_color_and_bolds() {
        let lines = render_md("# Title", 40);
        let span = &lines[0].spans[0];
        assert_eq!(span.text, "Title");
        assert!(span.style.bold);
        assert_eq!(span.style.fg, theme().color_for_scope("markup.heading.1"));
    }

    #[test]
    fn paragraphs_after_a_heading_revert_to_plain_text_color() {
        let lines = render_md("# Title\n\nbody text", 40);
        let plain_fg = theme().ui.text;
        let heading = &lines[0].spans[0];
        assert_eq!(
            heading.style.fg,
            theme().color_for_scope("markup.heading.1")
        );
        let body = &lines[2];
        assert_eq!(text(body), "body text");
        for span in &body.spans {
            assert_eq!(
                span.style.fg, plain_fg,
                "span {:?} kept the heading color",
                span.text
            );
            assert!(!span.style.bold);
        }
    }

    #[test]
    fn nested_emphasis_composes_attributes() {
        let lines = render_md("**bold _both_** tail", 40);
        let italic = lines[0]
            .spans
            .iter()
            .find(|s| s.style.italic)
            .expect("italic span");
        assert!(italic.style.bold);
        assert_eq!(italic.text, "both");
    }

    #[test]
    fn inline_code_takes_the_raw_color() {
        let lines = render_md("run `ls -la` now", 40);
        let code = lines[0]
            .spans
            .iter()
            .find(|s| s.text == "ls -la")
            .expect("code span");
        assert_eq!(code.style.fg, theme().color_for_scope("markup.raw"));
    }

    #[test]
    fn code_block_lines_wrap_and_keep_their_color() {
        let ruler = theme().ui.ruler;
        let lines = render_md("```\nlet x = 1234567890;\n```", 10);
        assert_eq!(
            lines.iter().map(text).collect::<Vec<_>>(),
            ["let x =", "1234567890", ";"]
        );
        assert!(lines.iter().all(|l| l.bg == ruler));
        // Each wrapped piece carries the byte offset of its own slice of the source.
        assert_eq!(lines[1].spans[0].src, Some(12));
    }

    #[test]
    fn a_code_block_stays_apart_from_the_next_paragraph_on_a_theme_without_a_ruler() {
        let src = "```\nlet x = 1;\nlet y = 2;\n```\n\nafter";
        let mut bare = theme();
        bare.ui.ruler = None;
        let with = render(src, &theme(), 40);
        let without = render(src, &bare, 40);
        let shown = |lines: &[MdLine]| lines.iter().map(text).collect::<Vec<_>>();
        assert_eq!(shown(&without), ["let x = 1;", "let y = 2;", "", "after"]);
        assert_eq!(shown(&without), shown(&with));
        assert!(without.iter().all(|l| l.bg.is_none()));
    }

    #[test]
    fn code_block_lines_never_exceed_the_width() {
        let src = "```\n进行文档注释）；在 `answer_calls_tools()` 中，在设置 `live.thinking.truncate(self.thinking_start)` 的\n```";
        for width in [10, 40, 80, 96] {
            for line in render_md(src, width) {
                assert!(
                    crate::tui::widgets::text_layout::display_width(&text(&line)) <= width,
                    "{width}: {:?}",
                    text(&line)
                );
            }
        }
    }

    #[test]
    fn an_unclosed_fence_closes_at_the_end_of_input() {
        // CommonMark closes an unclosed fence at end of input; pin that, so an upgrade can't bleed the code background across replies.
        let ruler = theme().ui.ruler.expect("the theme has a ruler");
        let lines = render_md("```sh\ncargo test\n```\n\nplain\n```\nnever closed", 40);
        assert_eq!(ruler, lines[0].bg.unwrap());
        assert_eq!(None, lines[2].bg);
        assert_eq!("never closed", text(&lines[4]));
        assert_eq!(ruler, lines[4].bg.unwrap());
    }

    #[test]
    fn ordered_list_numbers_and_hangs_continuations() {
        let lines = render_md("1. alpha beta", 10);
        assert_eq!(text(&lines[0]), "1. alpha");
        assert_eq!(text(&lines[1]), "   beta");
    }

    #[test]
    fn unordered_list_uses_bullets() {
        let lines = render_md("- one\n- two", 20);
        assert_eq!(text(&lines[0]), "• one");
        assert_eq!(text(&lines[1]), "• two");
    }

    #[test]
    fn task_lists_show_checked_and_unchecked_glyphs() {
        let lines = render_md("- [x] done\n- [ ] todo", 20);
        assert_eq!(text(&lines[0]), "☑ done");
        assert_eq!(text(&lines[1]), "☐ todo");
        assert_eq!(
            lines[0].spans[0].style.fg,
            theme().color_for_scope("markup.list.checked")
        );
        assert_eq!(
            lines[1].spans[0].style.fg,
            theme().color_for_scope("markup.list.unchecked")
        );
    }

    #[test]
    fn block_quotes_get_a_prefix_and_color() {
        let lines = render_md("> quoted", 20);
        assert_eq!(text(&lines[0]), "> quoted");
        assert_eq!(
            lines[0].spans[0].style.fg,
            theme().color_for_scope("markup.quote")
        );
    }

    #[test]
    fn links_underline_the_text_without_the_url() {
        let lines = render_md("[txt](https://example.com)", 40);
        let span = &lines[0].spans[0];
        assert_eq!(span.text, "txt");
        assert!(span.style.underline);
        assert!(!text(&lines[0]).contains("example.com"));
    }

    #[test]
    fn rule_draws_a_full_width_line() {
        let lines = render_md("---", 12);
        assert_eq!(text(&lines[0]), "─".repeat(12));
    }

    #[test]
    fn paragraphs_are_blank_separated() {
        let lines = render_md("one\n\ntwo", 10);
        let texts: Vec<String> = lines.iter().map(text).collect();
        assert_eq!(texts, ["one", "", "two"]);
    }

    fn anchors(line: &MdLine) -> Vec<(&str, Option<usize>)> {
        line.spans
            .iter()
            .map(|span| (span.text.as_str(), span.src))
            .collect()
    }

    #[test]
    fn anchored_spans_are_found_in_the_source_at_their_offset() {
        let src = "# Title with `code`\n\nSome **bold** and *it* text, a [link](http://x.y/z) and\nsoft break. AT&amp;T a\\*b.\n\n- item `one`\n- item two\n  continued\n\n> quote line\n> more\n\n```rust\nfn main() {\n    let x = 1;\n}\n```\n\n1. first\n   ```sh\n   cargo fmt\n   ```\n\n| A | B |\n|---|---|\n| `x` | y **z** |\n";
        for width in 1..=60 {
            let mut anchored = String::new();
            for line in render_md(src, width) {
                for span in &line.spans {
                    let Some(at) = span.src else {
                        continue;
                    };
                    let found = &src[at..at + span.text.len()];
                    assert_eq!(found.replace('\n', " "), span.text, "width {width}");
                    anchored.push_str(&span.text);
                }
            }
            // Code lines are cut to the width, so a narrow pane drops the end of them.
            let words = ["Title", "code", "bold", "link", "continued", "quote"];
            for word in words.iter().chain((width >= 12).then_some(&"cargo")) {
                assert!(
                    anchored.contains(word),
                    "width {width}: {word} lost its offset"
                );
            }
        }
    }

    #[test]
    fn words_one_byte_apart_stay_one_span_until_they_wrap() {
        assert_eq!(
            anchors(&render_md("alpha beta", 40)[0]),
            [("alpha beta", Some(0))]
        );
        let lines = render_md("alpha beta", 5);
        assert_eq!(anchors(&lines[0]), [("alpha", Some(0))]);
        assert_eq!(anchors(&lines[1]), [("beta", Some(6))]);
    }

    #[test]
    fn markers_separators_and_entities_have_no_source_offset() {
        assert_eq!(
            anchors(&render_md("- one **two**", 40)[0]),
            [
                ("• ", None),
                ("one", Some(2)),
                (" ", None),
                ("two", Some(8))
            ]
        );
        assert_eq!(
            anchors(&render_md("AT&amp;T", 40)[0]),
            [("AT", Some(0)), ("&", None), ("T", Some(7))]
        );
    }

    #[test]
    fn code_block_lines_keep_the_offset_of_each_line() {
        let lines = render_md("```\none\n\n  two\n```", 40);
        assert_eq!(anchors(&lines[0]), [("one", Some(4))]);
        assert_eq!(anchors(&lines[1]), [("", Some(8))]);
        assert_eq!(anchors(&lines[2]), [("  two", Some(9))]);
    }

    #[test]
    fn wrap_spans_keeps_style_across_a_break() {
        let bold = Span::plain("two", Color::from_u8(255, 0, 0));
        let mut bold_style = bold.clone();
        bold_style.style.bold = true;
        let plain = Span::plain(" words", Color::from_u8(0, 255, 0));
        let lines = wrap_spans(&[bold_style, plain], 5, Vec::new(), Vec::new());
        assert_eq!(lines.len(), 2);
        assert!(lines[0][0].style.bold);
        assert!(!lines[1][0].style.bold);
        assert_eq!(lines[1][0].text, "words");
    }

    #[test]
    fn wrap_spans_splits_words_longer_than_a_line() {
        let span = Span::plain("abcdef", Color::from_u8(0, 0, 0));
        let lines = wrap_spans(&[span], 4, Vec::new(), Vec::new());
        let texts: Vec<String> = lines
            .iter()
            .map(|line| line.iter().map(|s| s.text.as_str()).collect())
            .collect();
        assert_eq!(texts, ["abcd", "ef"]);
    }

    #[test]
    fn wrap_spans_applies_prefixes_as_a_hanging_indent() {
        let marker = Span::plain("• ", Color::from_u8(0, 0, 0));
        let cont = Span::plain("  ", Color::from_u8(0, 0, 0));
        let span = Span::plain("alpha beta", Color::from_u8(0, 0, 0));
        let lines = wrap_spans(&[span], 8, vec![marker], vec![cont]);
        let texts: Vec<String> = lines
            .iter()
            .map(|line| line.iter().map(|s| s.text.as_str()).collect())
            .collect();
        assert_eq!(texts, ["• alpha", "  beta"]);
    }
}
