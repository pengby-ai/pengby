//! The docked card for what an MCP server asks the person: who asks, what
//! for, and a form's fields or the page it wants opened.
//!
//! It shares the approval card's place and look, so the conversation stays in
//! view above it. The title and the answers are always on screen; the fields
//! between them scroll with the keyboard once a form outgrows its share of
//! the terminal. A page's address is written out in full, its site first,
//! before anything opens it.

use crate::width::DisplayWidth as _;
use haarness_opentui::{Color, Line, Span, attr};
use haarness_protocol::{ElicitationInput, ElicitationKind};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::elicitation::{Answer, Draft, Entry, Stop, TextEntry, fields, problem_text};
use crate::state::App;
use crate::view::approval::{CompactCard, hard_wrap};
use crate::view::frame::{HitTarget, TaggedLines};
use crate::view::span::single_line;

pub(super) const RAIL: &str = "▎ ";
/// The widest a column of field names gets; longer ones are cut there and
/// written out under the field the keyboard is in.
const MAX_LABEL: usize = 26;
/// The widest a text field is drawn.
const MAX_VALUE: usize = 60;
/// Rows between the title and the answers, on a terminal with room for more:
/// the conversation keeps the rest.
const MIN_BODY_ROWS: usize = 8;

/// A row of the card's middle, and the stop it belongs to.
struct Row {
    spans: Vec<Span>,
    stop: Option<usize>,
}

/// The card, fitted to `max_rows`; empty when no request is on it.
pub fn elicitation_lines(app: &App, width: usize, max_rows: usize) -> TaggedLines {
    let mut panel = TaggedLines::default();
    let Some((asked, draft)) = app.elicitation_card() else {
        return panel;
    };
    let theme = &app.theme;
    let inner = width.saturating_sub(RAIL.width() + 2).max(20);
    let focused = app.elicitation_owns_keys();

    let mut body = message_rows(app, &asked.message, inner);
    match &asked.request {
        ElicitationKind::Form { .. } => body.extend(form_rows(app, draft, inner, focused)),
        ElicitationKind::Url { url, origin, .. } => {
            body.extend(page_rows(app, draft, url, origin, inner));
        }
    }
    let answers = answer_rows(app, draft, width, focused);
    let legend = legend(app, draft, inner, focused);

    // The title, one row of the middle and the answers come first, then the
    // legend, the rest of the middle, and air around the answers.
    let mut room = max_rows.saturating_sub(1 + answers.len());
    let legend_rows = usize::from(room >= 2);
    room -= legend_rows;
    let share = (max_rows / 2).max(MIN_BODY_ROWS).min(room);
    let shown = body.len().min(share);
    let spacer = room > shown;
    let offset = window(&body, draft, shown);
    app.elicitation_rows.set((offset, shown, body.len()));

    let position = (app.pending_elicitations.len() > 1).then(|| {
        let count = app.pending_elicitations.len().to_string();
        format!(
            "  {}",
            app.language.format("1 of {count}", &[("count", &count)])
        )
    });
    let mut title = vec![
        Span::new("? ", theme.accent)
            .on(theme.overlay)
            .with_attributes(attr::BOLD),
        Span::new(
            single_line(
                &app.elicitation_title(asked),
                inner.saturating_sub(position.as_ref().map_or(0, |text| text.width())),
            ),
            theme.text,
        )
        .on(theme.overlay)
        .with_attributes(attr::BOLD),
    ];
    title.extend(position.map(|text| Span::new(text, theme.muted).on(theme.overlay)));
    panel.push_tagged(finish(app, title, width), HitTarget::ElicitationFocus);

    let total = body.len();
    for row in body.into_iter().skip(offset).take(shown) {
        let target = row.stop.map_or(HitTarget::ElicitationFocus, |stop| {
            HitTarget::ElicitationStop(draft.stops[stop])
        });
        panel.push_tagged(finish(app, row.spans, width), target);
    }
    if spacer {
        panel.push(finish(app, Vec::new(), width));
    }
    for (line, targets) in answers {
        panel.push_ranged(line, targets);
    }
    if legend_rows == 1 {
        let mut legend = legend;
        if shown < total {
            let place = app.language.format(
                "rows {from}–{to} of {total}",
                &[
                    ("from", &(offset + 1).to_string()),
                    ("to", &(offset + shown).to_string()),
                    ("total", &total.to_string()),
                ],
            );
            let used: usize = legend.iter().map(Span::width).sum();
            if used + 3 + place.width() <= inner {
                legend.push(Span::new(format!(" · {place}"), theme.muted).on(theme.overlay));
            }
        }
        panel.push(finish(app, legend, width));
    }
    panel
}

/// The first row of `body` to draw, of `shown`: where the person scrolled to,
/// or as little down as keeps the stop with the keyboard in view.
fn window(body: &[Row], draft: &Draft, shown: usize) -> usize {
    let last = body.len() - shown;
    if let Some(scrolled) = draft.scroll {
        return scrolled.min(last);
    }
    let here = |row: &Row| row.stop == Some(draft.at);
    let Some(start) = body.iter().position(here) else {
        // On the answers, the end of the form is beside them.
        return if draft.at == 0 { 0 } else { last };
    };
    let end = body.iter().rposition(here).map_or(start, |end| end + 1);
    end.saturating_sub(shown).min(start).min(last)
}

pub(super) fn finish(app: &App, mut spans: Vec<Span>, width: usize) -> Line {
    let theme = &app.theme;
    let mut row = vec![
        Span::new(RAIL, theme.accent)
            .on(theme.overlay)
            .unselectable(),
    ];
    row.append(&mut spans);
    let used: usize = row.iter().map(Span::width).sum();
    row.push(Span::new(" ".repeat(width.saturating_sub(used)), theme.text).on(theme.overlay));
    Line::new(row)
}

fn wrapped(text: &str, width: usize) -> Vec<String> {
    text.lines()
        .flat_map(|line| textwrap::wrap(line, width.max(10)))
        .map(std::borrow::Cow::into_owned)
        .collect()
}

fn plain_row(app: &App, text: String, color: Color, stop: Option<usize>) -> Row {
    Row {
        spans: vec![Span::new(text, color).on(app.theme.overlay)],
        stop,
    }
}

/// The server's own words, and a blank row under them.
fn message_rows(app: &App, message: &str, inner: usize) -> Vec<Row> {
    let mut rows: Vec<Row> = wrapped(message, inner.saturating_sub(2))
        .into_iter()
        .map(|row| plain_row(app, format!("  {row}"), app.theme.text, None))
        .collect();
    if !rows.is_empty() {
        rows.push(plain_row(app, String::new(), app.theme.text, None));
    }
    rows
}

/// Where the page leads, its whole address, and how opening it went.
fn page_rows(app: &App, draft: &Draft, url: &str, origin: &str, inner: usize) -> Vec<Row> {
    let theme = &app.theme;
    let words = app.language.text("Opens {origin} in your browser");
    let (before, after) = words.split_once("{origin}").unwrap_or((words, ""));
    let mut rows = Vec::new();
    let site = format!("{before}{origin}{after}");
    if site.width() + 2 <= inner {
        rows.push(Row {
            spans: vec![
                Span::new(format!("  {before}"), theme.text).on(theme.overlay),
                Span::new(origin.to_owned(), theme.accent)
                    .on(theme.overlay)
                    .with_attributes(attr::BOLD),
                Span::new(after.to_owned(), theme.text).on(theme.overlay),
            ],
            stop: None,
        });
    } else {
        // A long site is cut nowhere: its end is what says whose it is.
        rows.extend(
            hard_wrap(&site, inner.saturating_sub(2))
                .into_iter()
                .map(|row| plain_row(app, format!("  {row}"), theme.accent, None)),
        );
    }
    rows.extend(
        hard_wrap(url, inner.saturating_sub(2))
            .into_iter()
            .map(|row| plain_row(app, format!("  {row}"), theme.muted, None)),
    );
    let said = match draft.opened {
        None => return rows,
        Some(true) => "Finish in your browser, then continue",
        Some(false) => "The browser did not open. Copy the link instead.",
    };
    rows.extend(
        wrapped(app.language.text(said), inner.saturating_sub(2))
            .into_iter()
            .map(|row| plain_row(app, format!("  {row}"), theme.accent, None)),
    );
    rows
}

/// The form: each field's name beside its value, and under the field with the
/// keyboard what the server says about it.
fn form_rows(app: &App, draft: &Draft, inner: usize, focused: bool) -> Vec<Row> {
    let theme = &app.theme;
    let Some((asked, _)) = app.elicitation_card() else {
        return Vec::new();
    };
    let form = fields(&asked.request);
    let names = form
        .iter()
        .map(|field| field.label().width() + 2)
        .max()
        .unwrap_or(0)
        .min(MAX_LABEL)
        .min(inner / 2);
    let indent = " ".repeat(2 + names + 1);
    let room = inner.saturating_sub(indent.len()).max(8);
    let mut rows = Vec::new();
    for (index, field) in form.iter().enumerate() {
        let first = draft
            .stops
            .iter()
            .position(|stop| stop.field() == Some(index))
            .unwrap_or(0);
        let here = focused && draft.stop().field() == Some(index);
        let marker = if here { "› " } else { "  " };
        let required = if field.required { " *" } else { "" };
        let name = single_line(field.label(), names.saturating_sub(required.len()));
        let pad = names.saturating_sub(name.width() + required.len()) + 1;
        let mut label = vec![
            Span::new(marker, theme.accent).on(theme.overlay),
            Span::new(name.clone(), theme.text)
                .on(theme.overlay)
                .with_attributes(if here { attr::BOLD } else { attr::NONE }),
            Span::new(required, theme.accent).on(theme.overlay),
            Span::new(" ".repeat(pad), theme.text).on(theme.overlay),
        ];
        match (&field.input, &draft.entries[index]) {
            (ElicitationInput::Choices { options, .. }, Entry::Choices(picked)) => {
                for (pick, option) in options.iter().enumerate() {
                    let at = first + pick;
                    let mut spans = if pick == 0 {
                        std::mem::take(&mut label)
                    } else {
                        vec![Span::new(indent.clone(), theme.text).on(theme.overlay)]
                    };
                    spans.push(check(
                        app,
                        picked.contains(&pick),
                        &option.label,
                        room,
                        focused && draft.at == at,
                    ));
                    rows.push(Row {
                        spans,
                        stop: Some(at),
                    });
                }
            }
            (_, entry) => {
                label.extend(value_spans(app, field, entry, room, here, draft.revealed));
                rows.push(Row {
                    spans: label,
                    stop: Some(first),
                });
            }
        }
        // The rows under a field belong to its last stop with the keyboard.
        let under = Some(if here {
            draft.at
        } else {
            draft
                .stops
                .iter()
                .rposition(|stop| stop.field() == Some(index))
                .unwrap_or(first)
        });
        let mut note = |text: &str, color| {
            rows.extend(
                wrapped(text, room)
                    .into_iter()
                    .map(|row| plain_row(app, format!("{indent}{row}"), color, under)),
            );
        };
        if let Some(problem) = draft.problems.get(&index) {
            note(&problem_text(problem, app.language), theme.danger);
        }
        if here {
            if name != field.label() {
                note(field.label(), theme.muted);
            }
            if let Some(description) = &field.description {
                note(description, theme.muted);
            }
            if matches!(&field.input, ElicitationInput::Choices { options, .. } if options.is_empty())
            {
                note(app.language.text("Separate with commas"), theme.muted);
            }
        }
    }
    rows
}

fn check(app: &App, on: bool, label: &str, room: usize, here: bool) -> Span {
    let theme = &app.theme;
    let text = format!(
        "{} {}",
        if on { "[✓]" } else { "[ ]" },
        single_line(label, room.saturating_sub(4))
    );
    let span = Span::new(text, theme.text);
    if here {
        span.on(theme.selected).with_attributes(attr::BOLD)
    } else {
        span.on(theme.overlay)
    }
}

/// A field's value: a box, the option picked, or a strip to write in.
fn value_spans(
    app: &App,
    field: &haarness_protocol::ElicitationField,
    entry: &Entry,
    room: usize,
    here: bool,
    revealed: bool,
) -> Vec<Span> {
    let theme = &app.theme;
    match entry {
        Entry::Text(text) => text_spans(app, text, room, here, field.secret && !(here && revealed)),
        Entry::Toggle(on) => vec![check(app, *on, "", room, here)],
        Entry::Choice(picked) => {
            let ElicitationInput::Choice { options, .. } = &field.input else {
                return Vec::new();
            };
            let (label, color) = picked
                .and_then(|picked| options.get(picked))
                .map_or((app.language.text("Choose one"), theme.muted), |option| {
                    (option.label.as_str(), theme.text)
                });
            let place = format!("  {}/{}", picked.map_or(0, |at| at + 1), options.len());
            let label = single_line(label, room.saturating_sub(4 + place.len()));
            if !here {
                return vec![Span::new(label, color).on(theme.overlay)];
            }
            vec![
                Span::new(format!("‹ {label} ›"), theme.text)
                    .on(theme.selected)
                    .with_attributes(attr::BOLD),
                Span::new(place, theme.muted).on(theme.overlay),
            ]
        }
        Entry::Choices(_) => Vec::new(),
    }
}

/// Text on a strip as wide as it may get, with the part around the cursor in
/// view. A hidden value shows a dot for each character.
fn text_spans(app: &App, entry: &TextEntry, room: usize, here: bool, hidden: bool) -> Vec<Span> {
    let theme = &app.theme;
    let strip = theme.selected;
    let room = room.min(MAX_VALUE);
    let cells: Vec<(usize, String)> = entry
        .text()
        .grapheme_indices(true)
        .map(|(at, grapheme)| {
            let shown = match grapheme {
                _ if hidden => "•",
                "\n" => "⏎",
                "\t" => " ",
                other => other,
            };
            (at, shown.to_owned())
        })
        .collect();
    let cursor = cells
        .iter()
        .position(|(at, _)| *at >= entry.cursor())
        .unwrap_or(cells.len());
    // The cell after the text holds the cursor at its end.
    let room = room.saturating_sub(1).max(1);
    let cut = |from: usize| {
        let mut used = 0;
        cells[from..]
            .iter()
            .take_while(|(_, cell)| {
                used += cell.width();
                used <= room
            })
            .count()
            + from
    };
    let mut from = 0;
    if here {
        while cut(from) < cursor {
            from += 1;
        }
    }
    let to = cut(from);
    let text = |range: std::ops::Range<usize>| -> String {
        cells[range].iter().map(|(_, cell)| cell.as_str()).collect()
    };
    if !here {
        let cut_off = to < cells.len();
        let shown = text(from..to);
        let pad = (room + 1).saturating_sub(shown.width() + usize::from(cut_off));
        return vec![
            Span::new(shown, theme.text).on(strip),
            Span::new(if cut_off { "…" } else { "" }, theme.muted).on(strip),
            Span::new(" ".repeat(pad), theme.text).on(strip),
        ];
    }
    let under = cells
        .get(cursor)
        .filter(|_| cursor < to)
        .map_or(" ", |(_, cell)| cell.as_str())
        .to_owned();
    let before = text(from..cursor);
    let after = text((cursor + 1).min(to)..to);
    let used = before.width() + under.width() + after.width();
    vec![
        Span::new(before, theme.text).on(strip),
        Span::new(under, theme.bg).on(theme.accent),
        Span::new(after, theme.text).on(strip),
        Span::new(" ".repeat((room + 1).saturating_sub(used)), theme.text).on(strip),
    ]
}

/// The answers, each with the key that gives it from anywhere in the card.
fn answers(app: &App, draft: &Draft) -> Vec<(Answer, String, &'static str)> {
    draft
        .stops
        .iter()
        .filter_map(|stop| match stop {
            Stop::Answer(answer) => Some(*answer),
            _ => None,
        })
        .map(|answer| {
            let page = draft.stops.first() == Some(&Stop::Answer(Answer::Open));
            let (label, key) = match answer {
                Answer::Open => ("Open link", ""),
                Answer::Accept if page => ("Continue", "ctrl+s"),
                Answer::Accept => ("Submit", "ctrl+s"),
                Answer::Decline => ("Decline", "ctrl+d"),
                Answer::Cancel => ("Cancel", "esc"),
            };
            (answer, app.language.text(label).to_owned(), key)
        })
        .collect()
}

pub(super) type ChipRow = (Line, Vec<(usize, usize, HitTarget)>);

pub(super) fn chip(
    app: &App,
    label: &str,
    key: &str,
    selected: bool,
    focused: bool,
) -> (Vec<Span>, usize) {
    let theme = &app.theme;
    let (color, background, attributes) = match (selected, focused) {
        (true, _) => (theme.bg, theme.accent, attr::BOLD),
        (false, true) => (theme.text, theme.selected, attr::NONE),
        (false, false) => (theme.muted, theme.selected, attr::NONE),
    };
    let mut spans = vec![
        Span::new(format!(" {label} "), color)
            .on(background)
            .with_attributes(attributes),
    ];
    if !key.is_empty() {
        let color = if selected { theme.bg } else { theme.muted };
        spans.push(Span::new(format!(" {key} "), color).on(background));
    }
    let width = spans.iter().map(Span::width).sum();
    (spans, width)
}

/// The answers in as many rows as they need: none is lost off the edge.
fn answer_rows(app: &App, draft: &Draft, width: usize, focused: bool) -> Vec<ChipRow> {
    let mut rows: Vec<ChipRow> = Vec::new();
    let mut spans = Vec::new();
    let mut targets = Vec::new();
    let mut column = RAIL.width();
    for (answer, label, key) in answers(app, draft) {
        let selected = focused && draft.stop() == Stop::Answer(answer);
        let label = single_line(&label, width.saturating_sub(RAIL.width() + key.len() + 4));
        let (chip, wide) = chip(app, &label, key, selected, focused);
        if column > RAIL.width() {
            if column + 2 + wide > width {
                rows.push((
                    finish(app, std::mem::take(&mut spans), width),
                    std::mem::take(&mut targets),
                ));
                column = RAIL.width();
            } else {
                spans.push(Span::new("  ", app.theme.muted).on(app.theme.overlay));
                column += 2;
            }
        }
        spans.extend(chip);
        targets.push((
            column,
            column + wide,
            HitTarget::ElicitationStop(Stop::Answer(answer)),
        ));
        column += wide;
    }
    rows.push((finish(app, spans, width), targets));
    rows
}

/// The keys the answers do not carry themselves: those of the place the
/// keyboard is in. Hints that do not fit drop from the end.
fn legend(app: &App, draft: &Draft, width: usize, focused: bool) -> Vec<Span> {
    let theme = &app.theme;
    let surface = theme.overlay;
    if draft.leaving {
        let words = app
            .language
            .text("Press Esc again to cancel. What you filled in will be lost.");
        return vec![Span::new(single_line(words, width), theme.danger).on(surface)];
    }
    let secret = draft.stop().field().is_some_and(|index| {
        app.elicitation_card()
            .and_then(|(asked, _)| fields(&asked.request).get(index))
            .is_some_and(|field| field.secret)
    });
    let writing = matches!(draft.stop(), Stop::Field(index) if matches!(draft.entries[index], Entry::Text(_)));
    let pairs: &[(&str, &str)] = match draft.stop() {
        _ if !focused => &[("ctrl+g", "answer"), ("click", "choose")],
        Stop::Answer(_) => &[("←→", "select"), ("enter", "choose")],
        _ if secret => &[("tab", "next field"), ("ctrl+r", "show or hide")],
        _ if writing => &[("tab", "next field")],
        _ => &[("space", "change"), ("tab", "next field")],
    };
    let mut count = pairs.len();
    loop {
        let mut spans = Vec::new();
        for (index, (key, action)) in pairs.iter().take(count).enumerate() {
            if index > 0 {
                spans.push(Span::new(" · ", theme.muted).on(surface));
            }
            spans.push(Span::new((*key).to_owned(), theme.text).on(surface));
            spans.push(
                Span::new(format!(" {}", app.language.text(action)), theme.muted).on(surface),
            );
        }
        if count <= 1 || spans.iter().map(Span::width).sum::<usize>() <= width {
            return spans;
        }
        count -= 1;
    }
}

/// The card on a terminal too small to draw it: who asks (or, in a field,
/// its name and what is wrong with it), and the one place the keyboard is in.
pub fn compact_lines(app: &App, width: usize) -> Option<CompactCard> {
    let (asked, draft) = app.elicitation_card()?;
    let theme = &app.theme;
    let focused = app.elicitation_owns_keys();
    let form = fields(&asked.request);
    let field = draft
        .stop()
        .field()
        .and_then(|index| Some((index, form.get(index)?)))
        .filter(|_| focused);
    let (words, color) = match (&asked.request, field) {
        _ if draft.leaving => (
            app.language
                .text("Press Esc again to cancel. What you filled in will be lost.")
                .to_owned(),
            theme.danger,
        ),
        (_, Some((index, field))) => match draft.problems.get(&index) {
            Some(problem) => (
                format!("{}: {}", field.label(), problem_text(problem, app.language)),
                theme.danger,
            ),
            None => (
                format!(
                    "{} · {}{}",
                    asked.server_name,
                    field.label(),
                    if field.required { " *" } else { "" }
                ),
                theme.text,
            ),
        },
        (ElicitationKind::Url { origin, .. }, None) => {
            (format!("{} · {origin}", asked.server_name), theme.text)
        }
        (ElicitationKind::Form { .. }, None) => (app.elicitation_title(asked), theme.text),
    };
    let request = Line::new(vec![
        Span::new("? ", theme.accent).with_attributes(attr::BOLD),
        Span::new(single_line(&words, width.saturating_sub(2)), color),
    ]);
    let mut targets = Vec::new();
    let spans = if let Some((index, field)) = field {
        targets.push((0, width, HitTarget::ElicitationStop(draft.stop())));
        match (draft.stop(), &draft.entries[index], &field.input) {
            (
                Stop::Pick(_, pick),
                Entry::Choices(picked),
                ElicitationInput::Choices { options, .. },
            ) => vec![check(
                app,
                picked.contains(&pick),
                &options[pick].label,
                width,
                true,
            )],
            (_, entry, _) => value_spans(app, field, entry, width, true, draft.revealed),
        }
    } else {
        // The answer with the keyboard first; the rest as far as they fit.
        let mut all = answers(app, draft);
        if let Stop::Answer(here) = draft.stop() {
            let first = all.iter().position(|(answer, ..)| *answer == here);
            all.rotate_left(first.unwrap_or(0));
        }
        let mut spans = Vec::new();
        let mut column = 0;
        for (answer, label, key) in all {
            let selected = focused && draft.stop() == Stop::Answer(answer);
            let label = single_line(&label, width.saturating_sub(key.len() + 4));
            let (chip, wide) = chip(app, &label, key, selected, focused);
            if column > 0 {
                if column + 1 + wide > width {
                    continue;
                }
                spans.push(Span::new(" ", theme.muted));
                column += 1;
            }
            spans.extend(chip);
            targets.push((
                column,
                (column + wide).min(width),
                HitTarget::ElicitationStop(Stop::Answer(answer)),
            ));
            column += wide;
        }
        spans
    };
    Some(CompactCard {
        request,
        answers: Line::new(spans),
        targets,
    })
}
