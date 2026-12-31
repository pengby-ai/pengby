//! The docked card for a plan that waits for the person: its title, the plan
//! itself to scroll through, and the answers. It has the approval card's
//! place and look, and leaves the conversation a few rows above it.

use crate::width::DisplayWidth as _;
use haarness_opentui::{Line, Span, attr};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::elicitation::TextEntry;
use crate::markdown::render_markdown;
use crate::plan_review::{Choice, Draft};
use crate::state::App;
use crate::view::approval::CompactCard;
use crate::view::elicitation::{ChipRow, RAIL, chip, finish};
use crate::view::frame::{HitTarget, TaggedLines};
use crate::view::span::{single_line, wrap_spans};

/// The most rows what to change is written in; more of it scrolls.
const FEEDBACK_ROWS: usize = 4;
/// Rows of the plan on a terminal with room for more: the conversation keeps
/// a third.
const MIN_BODY_ROWS: usize = 8;

/// The card, fitted to `max_rows`; empty when no plan is on it.
pub fn plan_lines(app: &App, width: usize, max_rows: usize) -> TaggedLines {
    let mut panel = TaggedLines::default();
    let Some((plan, draft)) = app.plan_card() else {
        return panel;
    };
    let theme = &app.theme;
    let inner = width.saturating_sub(RAIL.width() + 2).max(20);
    let focused = app.plan_owns_keys();
    let answers = answer_rows(app, draft, width, focused);

    // The title, one row of the plan and the answers come first, then the
    // legend, the rest of the plan, and air around the answers.
    let mut room = max_rows.saturating_sub(1 + answers.len());
    let legend_rows = usize::from(room >= 2);
    room -= legend_rows;
    let share = (max_rows * 2 / 3).max(MIN_BODY_ROWS).min(room);

    let title = crate::escapes::spelled_out(&plan.title);
    let label = format!("{} · ", app.language.text("Plan"));
    let position = (app.pending_plans.len() > 1).then(|| {
        let count = app.pending_plans.len().to_string();
        format!(
            "  ·  {}",
            app.language.format("1 of {count}", &[("count", &count)])
        )
    });
    let taken = 2 + label.width() + position.as_ref().map_or(0, |text| text.width());
    let mut heading = vec![
        Span::new("◆ ", theme.accent)
            .on(theme.overlay)
            .with_attributes(attr::BOLD),
        Span::new(label, theme.muted).on(theme.overlay),
        Span::new(single_line(&title, inner.saturating_sub(taken)), theme.text)
            .on(theme.overlay)
            .with_attributes(attr::BOLD),
    ];
    heading.extend(position.map(|text| Span::new(text, theme.muted).on(theme.overlay)));
    panel.push_tagged(finish(app, heading, width), HitTarget::PlanFocus);

    let (offset, shown, total) = draft.lines(
        inner,
        theme,
        || body(app, &plan.summary, &plan.body, inner),
        |lines| {
            let shown = lines.len().min(share);
            let last = lines.len() - shown;
            let offset = draft.scroll.min(last);
            app.plan_rows.set((shown, last));
            for line in &lines[offset..offset + shown] {
                panel.push_tagged(finish(app, raised(app, line), width), HitTarget::PlanFocus);
            }
            (offset, shown, lines.len())
        },
    );
    if room > shown {
        panel.push(finish(app, Vec::new(), width));
    }
    for (line, targets) in answers {
        panel.push_ranged(line, targets);
    }
    if legend_rows == 1 {
        let mut legend = legend(app, draft, inner, focused, shown < total);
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

/// The summary, and the plan in the same Markdown the conversation is in.
fn body(app: &App, summary: &str, plan: &str, inner: usize) -> Vec<Line> {
    let theme = &app.theme;
    let mut lines = Vec::new();
    for part in summary.lines() {
        lines.extend(wrap_spans(
            &[Span::new(crate::escapes::spelled_out(part), theme.muted)],
            inner,
            "  ",
            "  ",
            theme.muted,
        ));
    }
    lines.push(Line::empty());
    lines.extend(render_markdown(plan, inner, theme, "  "));
    lines
}

/// A line of the plan on the card's surface; code keeps its own.
fn raised(app: &App, line: &Line) -> Vec<Span> {
    line.spans
        .iter()
        .cloned()
        .map(|mut span| {
            span.bg.get_or_insert(app.theme.overlay);
            span
        })
        .collect()
}

/// The answers in as many rows as they need, or what to change being written,
/// or who decides where this client may not.
fn answer_rows(app: &App, draft: &Draft, width: usize, focused: bool) -> Vec<ChipRow> {
    let theme = &app.theme;
    if !app.may_decide_plans() {
        let words = app.language.text("Only this chat's owner can decide");
        let words = single_line(words, width.saturating_sub(RAIL.width() + 4));
        let row = Span::new(format!("  {words}"), theme.muted).on(theme.overlay);
        return vec![(finish(app, vec![row], width), Vec::new())];
    }
    if draft.writing {
        let room = width.saturating_sub(RAIL.width() + 6).max(12);
        return written_rows(app, &draft.feedback, room, focused)
            .into_iter()
            .enumerate()
            .map(|(index, mut row)| {
                let lead = if index == 0 { "› " } else { "  " };
                row.insert(
                    0,
                    Span::new(lead, theme.accent)
                        .on(theme.overlay)
                        .with_attributes(attr::BOLD),
                );
                (finish(app, row, width), Vec::new())
            })
            .collect();
    }
    let mut rows: Vec<ChipRow> = Vec::new();
    let mut spans = Vec::new();
    let mut targets = Vec::new();
    let mut column = RAIL.width();
    for choice in Choice::ALL {
        let label = app.language.text(choice.label());
        let label = single_line(label, width.saturating_sub(RAIL.width() + 5));
        let selected = focused && draft.choice() == choice;
        let (chip, wide) = chip(app, &label, &choice.letter().to_string(), selected, focused);
        if column > RAIL.width() {
            if column + 2 + wide > width {
                rows.push((
                    finish(app, std::mem::take(&mut spans), width),
                    std::mem::take(&mut targets),
                ));
                column = RAIL.width();
            } else {
                spans.push(Span::new("  ", theme.muted).on(theme.overlay));
                column += 2;
            }
        }
        spans.extend(chip);
        targets.push((column, column + wide, HitTarget::PlanChoice(choice)));
        column += wide;
    }
    rows.push((finish(app, spans, width), targets));
    rows
}

/// What is written, wrapped at its spaces, with the rows around the cursor in
/// view; the words that ask for it while it is empty.
fn written_rows(app: &App, entry: &TextEntry, room: usize, focused: bool) -> Vec<Vec<Span>> {
    let theme = &app.theme;
    let strip = theme.selected;
    let cursor_cell = |text: &str| Span::new(text.to_owned(), theme.bg).on(theme.accent);
    let filled = |mut spans: Vec<Span>| {
        let used: usize = spans.iter().map(Span::width).sum();
        spans.push(Span::new(" ".repeat((room + 1).saturating_sub(used)), theme.text).on(strip));
        spans
    };
    if entry.text().is_empty() {
        let hint = single_line(app.language.text("What would you change?"), room);
        let mut letters = hint.graphemes(true);
        let first = letters.next().unwrap_or(" ");
        let rest = letters.as_str().to_owned();
        let first = if focused {
            cursor_cell(first)
        } else {
            Span::new(first.to_owned(), theme.muted).on(strip)
        };
        return vec![filled(vec![first, Span::new(rest, theme.muted).on(strip)])];
    }
    let rows = wrap(entry.text(), room);
    let here = rows
        .iter()
        .rposition(|(from, _)| *from <= entry.cursor())
        .unwrap_or(0);
    let first = (here + 1).saturating_sub(FEEDBACK_ROWS);
    rows.iter()
        .enumerate()
        .skip(first)
        .take(FEEDBACK_ROWS)
        .map(|(index, (from, to))| {
            let text = &entry.text()[*from..*to];
            if !focused || index != here {
                return filled(vec![Span::new(text.to_owned(), theme.text).on(strip)]);
            }
            let (before, after) = text.split_at(entry.cursor().min(*to) - from);
            let mut letters = after.graphemes(true);
            let under = letters.next().unwrap_or(" ");
            filled(vec![
                Span::new(before.to_owned(), theme.text).on(strip),
                cursor_cell(under),
                Span::new(letters.as_str().to_owned(), theme.text).on(strip),
            ])
        })
        .collect()
}

/// The rows of `text` at most `room` cells wide, as byte ranges: broken after
/// a space where a row has one, and at every line end.
fn wrap(text: &str, room: usize) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    let mut from = 0;
    let mut used = 0;
    let mut space = None;
    for (at, grapheme) in text.grapheme_indices(true) {
        if grapheme == "\n" {
            rows.push((from, at));
            (from, used, space) = (at + 1, 0, None);
            continue;
        }
        let cells = grapheme.width();
        if used + cells > room {
            let cut = space.unwrap_or(at);
            rows.push((from, cut));
            used = text[cut..at].width();
            (from, space) = (cut, None);
        }
        used += cells;
        if grapheme == " " {
            space = Some(at + 1);
        }
    }
    rows.push((from, text.len()));
    rows
}

/// The keys the answers do not carry themselves. Hints that do not fit drop
/// from the end.
fn legend(app: &App, draft: &Draft, width: usize, focused: bool, scrolls: bool) -> Vec<Span> {
    let theme = &app.theme;
    let pairs: &[(&str, &str)] = match (focused, draft.writing, scrolls) {
        (false, ..) => &[("ctrl+g", "answer"), ("click", "choose")],
        (true, true, _) => &[("enter", "send"), ("esc", "back")],
        (true, false, true) => &[("↑↓", "read"), ("esc", "type a message")],
        (true, false, false) => &[("enter", "choose"), ("esc", "type a message")],
    };
    let mut count = pairs.len();
    loop {
        let mut spans = Vec::new();
        for (index, (key, action)) in pairs.iter().take(count).enumerate() {
            if index > 0 {
                spans.push(Span::new(" · ", theme.muted).on(theme.overlay));
            }
            spans.push(Span::new((*key).to_owned(), theme.text).on(theme.overlay));
            spans.push(
                Span::new(format!(" {}", app.language.text(action)), theme.muted).on(theme.overlay),
            );
        }
        if count <= 1 || spans.iter().map(Span::width).sum::<usize>() <= width {
            return spans;
        }
        count -= 1;
    }
}

/// The card on a terminal too small to draw it: the plan's title, and the
/// answers as far as they fit, the picked one first.
pub fn compact_lines(app: &App, width: usize) -> Option<CompactCard> {
    let (plan, draft) = app.plan_card()?;
    let theme = &app.theme;
    let focused = app.plan_owns_keys();
    let title = crate::escapes::spelled_out(&plan.title);
    let request = Line::new(vec![
        Span::new("◆ ", theme.accent).with_attributes(attr::BOLD),
        Span::new(single_line(&title, width.saturating_sub(2)), theme.text),
    ]);
    if !app.may_decide_plans() {
        let words = app.language.text("Only this chat's owner can decide");
        return Some(CompactCard {
            request,
            answers: Line::plain(single_line(words, width), theme.muted),
            targets: Vec::new(),
        });
    }
    if draft.writing {
        let mut rows = written_rows(app, &draft.feedback, width.saturating_sub(1), focused);
        let here = rows
            .iter()
            .position(|row| row.iter().any(|span| span.bg == Some(theme.accent)))
            .unwrap_or(0);
        return Some(CompactCard {
            request,
            answers: Line::new(rows.swap_remove(here)),
            targets: Vec::new(),
        });
    }
    let mut choices = Choice::ALL;
    choices.rotate_left(draft.at.min(Choice::ALL.len() - 1));
    let mut spans = Vec::new();
    let mut targets = Vec::new();
    let mut column = 0;
    for choice in choices {
        let label = single_line(app.language.text(choice.label()), width.saturating_sub(5));
        let selected = focused && draft.choice() == choice;
        let (chip, wide) = chip(app, &label, &choice.letter().to_string(), selected, focused);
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
            HitTarget::PlanChoice(choice),
        ));
        column += wide;
    }
    Some(CompactCard {
        request,
        answers: Line::new(spans),
        targets,
    })
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn what_is_written_wraps_at_its_spaces_and_keeps_every_byte() {
        let text = "use two attempts, not five\nand ährenkörner-ährenkörner";
        let rows = wrap(text, 12);
        let shown: Vec<_> = rows.iter().map(|(from, to)| &text[*from..*to]).collect();
        assert_eq!(
            shown,
            [
                "use two ",
                "attempts, ",
                "not five",
                "and ",
                "ährenkörner-",
                "ährenkörner"
            ]
        );
        assert_eq!(wrap("", 12), [(0, 0)]);
        assert_eq!(wrap("a\n", 12), [(0, 1), (2, 2)]);
    }
}
