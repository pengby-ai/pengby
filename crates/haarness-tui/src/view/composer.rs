//! The composer: a prompt that floats on the page, a hairline that carries
//! the system's pulse, and one raised instrument band pinned to the last row.
//!
//! There is deliberately no box, rail, or panel around the input. Structure
//! comes from two horizontal edges instead: the rule directly under what you
//! type (which breathes while a turn runs, and goes solid when the turn is
//! blocked on you) and the band beneath it that holds identity and state.

use crate::width::DisplayWidth as _;
use haarness_opentui::{Color, Line, Span, attr};
use unicode_width::UnicodeWidthChar as _;

use crate::state::{App, InterruptTarget, ServerRestart, WaitingMessage};
use crate::theme::Theme;
use crate::view::frame::{HitTarget, TaggedLines};
use crate::view::span::{compact_count, single_line};

const MAX_INPUT_ROWS: usize = 6;
/// Left inset of everything in the composer. The band is the only full-bleed
/// row; the prompt itself keeps a margin so it reads as page content.
const INSET: usize = 2;

/// Messages the waiting strip names in full before collapsing into a count.
const MAX_QUEUED_ROWS: usize = 3;
/// The rail every strip row hangs from: the glyph the user's own prompts
/// carry, at column zero so the strip's text shares the prompt's column.
const RAIL: &str = "▎ ";

/// Follow-ups waiting on the agent, docked directly above the prompt. Two
/// kinds, kept apart by header and rail colour: steering the running work has
/// been handed but has not read yet, and queued messages that wait outside
/// the conversation for the current work to finish. Neither is conversation
/// content yet: steering takes its durable place in the transcript when a
/// `QueueConsumed` snapshot lands, a queued message when it runs.
///
/// The rows are the controls: a header and `+N more` open the full list, a
/// numbered row opens that message's actions, and the editing line cancels an
/// edit in progress. Steering that can no longer be changed (an external
/// engine was handed it, or the server keeps it as sent) only shows.
pub fn queued_strip(app: &App, width: usize) -> TaggedLines {
    let theme = &app.theme;
    let language = app.language;
    let mut strip = TaggedLines::default();
    if let Some(limit) = app.engine_limit() {
        for row in limit_rows(app, limit, width) {
            strip.push(row);
        }
    }

    steering_rows(app, width, &mut strip);

    // Messages waiting for the chat's compaction: they go out once it is
    // over, as queued work waits its turn. A click (or Esc) takes them back
    // to the prompt; leaving the chat or quitting keeps them as its draft.
    let held = app.held_messages();
    if !held.is_empty() {
        let rail = theme.muted;
        strip.push_tagged(
            strip_row(
                rail,
                header(
                    language.text("Queued"),
                    format!(" · {}", held.len()),
                    theme.text,
                    theme,
                ),
                theme.surface,
                width,
                theme,
            ),
            HitTarget::HeldMessages,
        );
        for (index, text) in held.iter().take(MAX_QUEUED_ROWS).enumerate() {
            strip.push_tagged(
                numbered_row(
                    index + 1,
                    &crate::input_queue::queued_label(text),
                    rail,
                    false,
                    width,
                    theme,
                ),
                HitTarget::HeldMessages,
            );
        }
        if let Some(more) = more_row(held.len(), rail, width, theme) {
            strip.push_tagged(more, HitTarget::HeldMessages);
        }
    }

    let queued = &app.input_queue.items;
    let editing = app.queue_edit.as_ref().and_then(|edit| match edit.message {
        WaitingMessage::Queued(id) => Some((id, edit)),
        WaitingMessage::Steer(_) => None,
    });
    if queued.is_empty() && editing.is_none() {
        return strip;
    }
    // Working, the queue simply waits its turn. Idle with messages left, it
    // stopped on purpose and needs a person: that, and editing one of its
    // messages, are the states that take the attention colour.
    let (label, detail, tone, rail) = if editing.is_some() {
        (
            language.text("Editing"),
            format!(" · {}", language.text("Enter saves your changes")),
            theme.accent,
            theme.accent,
        )
    } else if app.active_turn.is_some() {
        (
            language.text("Queued"),
            format!(" · {}", queued.len()),
            theme.text,
            theme.muted,
        )
    } else {
        (
            language.text("Queue on hold"),
            format!(" · {}", language.text("send when you're ready")),
            theme.accent,
            theme.accent,
        )
    };
    strip.push_tagged(
        strip_row(
            rail,
            header(label, detail, tone, theme),
            theme.surface,
            width,
            theme,
        ),
        HitTarget::QueueList,
    );
    for (index, item) in queued.iter().take(MAX_QUEUED_ROWS).enumerate() {
        let edited = editing.is_some_and(|(id, _)| id == item.id);
        strip.push_tagged(
            numbered_row(
                index + 1,
                &crate::input_queue::queued_label(&item.text),
                rail,
                edited,
                width,
                theme,
            ),
            HitTarget::QueueItem(item.id),
        );
    }
    if let Some(more) = more_row(queued.len(), rail, width, theme) {
        strip.push_tagged(more, HitTarget::QueueList);
    }
    if let Some((_, edit)) = editing {
        strip.push_tagged(
            editing_row(app, edit.conflict.as_deref(), width),
            HitTarget::QueueEditCancel,
        );
    }
    strip
}

/// Steering the running work has been handed and has not read yet.
fn steering_rows(app: &App, width: usize, strip: &mut TaggedLines) {
    let theme = &app.theme;
    let language = app.language;
    let steers = app.steers();
    let editing = app.queue_edit.as_ref().and_then(|edit| match edit.message {
        WaitingMessage::Steer(id) => Some((id, edit)),
        WaitingMessage::Queued(_) => None,
    });
    if steers.is_empty() && editing.is_none() {
        return;
    }
    // Said as soon as it is so, not only once a save is refused.
    let refused = editing.and_then(|(id, _)| app.steer_refusal(id));
    let (label, detail, tone) = if editing.is_some() {
        let saves = format!(" · {}", language.text("Enter saves your changes"));
        (
            language.text("Editing"),
            if refused.is_some() {
                String::new()
            } else {
                saves
            },
            theme.accent,
        )
    } else {
        (
            language.text("Steering"),
            format!(
                " · {} — {}",
                steers.len(),
                language.text("joins at the next step")
            ),
            theme.primary,
        )
    };
    let controls = app.steers_change_here();
    let mut push = |line: Line, target: HitTarget| {
        if controls {
            strip.push_tagged(line, target);
        } else {
            strip.push(line);
        }
    };
    push(
        strip_row(
            tone,
            header(label, detail, tone, theme),
            theme.surface,
            width,
            theme,
        ),
        HitTarget::SteerList,
    );
    for (index, steer) in steers.iter().take(MAX_QUEUED_ROWS).enumerate() {
        push(
            numbered_row(
                index + 1,
                &crate::input_queue::queued_label(steer.text),
                tone,
                editing.is_some_and(|(id, _)| id == steer.id),
                width,
                theme,
            ),
            HitTarget::SteerItem(steer.id),
        );
    }
    if let Some(more) = more_row(steers.len(), tone, width, theme) {
        push(more, HitTarget::SteerList);
    }
    if let Some((_, edit)) = editing {
        push(
            editing_row(app, refused.or(edit.conflict.as_deref()), width),
            HitTarget::QueueEditCancel,
        );
    }
}

/// The line under a message being edited: how to back out. A refused save
/// takes its place: with a turn running, the band has no room for notices, so
/// this line is where the reason lands.
fn editing_row(app: &App, refused: Option<&str>, width: usize) -> Line {
    let theme = &app.theme;
    let (text, color) = refused.map_or(
        (
            app.language
                .text("Esc or click cancels and restores your draft"),
            theme.accent,
        ),
        |reason| (app.language.text(reason), theme.danger),
    );
    strip_row(
        theme.accent,
        vec![Span::new(text.to_owned(), color)],
        theme.surface,
        width,
        theme,
    )
}

/// An engine out of allowance, said once and calmly: whose, what it told and
/// when it is over, then what can be done about it now.
fn limit_rows(app: &App, limit: &crate::engines::EngineLimit, width: usize) -> [Line; 2] {
    let theme = &app.theme;
    let engine = limit.engine();
    let resets = limit
        .resets(app.language)
        .map_or_else(String::new, |resets| format!(" · {resets}"));
    // When it is over is what the person plans by, so what the engine said is
    // cut to leave it its room.
    let room = width.saturating_sub(RAIL.width() + engine.width() + resets.width() + 4);
    let said = single_line(&limit.said(), room.max(MIN_NOTICE));
    let hint = app
        .language
        .text("/model picks another model · /handoff moves this chat to another engine");
    [
        strip_row(
            theme.accent,
            header(&engine, format!(" · {said}{resets}"), theme.accent, theme),
            theme.surface,
            width,
            theme,
        ),
        strip_row(
            theme.accent,
            vec![Span::new(
                single_line(hint, width.saturating_sub(RAIL.width() + 1)),
                theme.muted,
            )],
            theme.surface,
            width,
            theme,
        ),
    ]
}

fn header(label: &str, detail: String, tone: Color, theme: &Theme) -> Vec<Span> {
    vec![
        Span::new(label.to_owned(), tone).with_attributes(attr::BOLD),
        Span::new(detail, theme.muted),
    ]
}

/// One message, numbered in delivery order and cut to a single line. The
/// message being edited is raised on the selection background.
fn numbered_row(
    number: usize,
    text: &str,
    rail: Color,
    edited: bool,
    width: usize,
    theme: &Theme,
) -> Line {
    let number = format!("{number}. ");
    let room = width.saturating_sub(RAIL.width() + number.width() + 1);
    let mut body = Span::new(single_line(text, room), theme.text);
    if edited {
        body = body.with_attributes(attr::BOLD);
    }
    strip_row(
        if edited { theme.accent } else { rail },
        vec![Span::new(number, theme.muted), body],
        if edited {
            theme.selected
        } else {
            theme.surface
        },
        width,
        theme,
    )
}

fn more_row(count: usize, rail: Color, width: usize, theme: &Theme) -> Option<Line> {
    (count > MAX_QUEUED_ROWS).then(|| {
        strip_row(
            rail,
            vec![Span::new(
                format!("+{} more", count - MAX_QUEUED_ROWS),
                theme.muted,
            )],
            theme.surface,
            width,
            theme,
        )
    })
}

/// Rail, content, and a raised background carried to the frame edge.
fn strip_row(
    rail: Color,
    content: Vec<Span>,
    background: Color,
    width: usize,
    theme: &Theme,
) -> Line {
    let mut spans = vec![Span::new(RAIL, rail).unselectable()];
    spans.extend(content);
    let mut line = clamp(spans, width);
    let used: usize = line.spans.iter().map(Span::width).sum();
    if used < width {
        line.spans
            .push(Span::new(" ".repeat(width - used), theme.text));
    }
    for span in &mut line.spans {
        span.bg.get_or_insert(background);
    }
    line
}

pub fn composer_lines(app: &App, width: usize) -> Vec<Line> {
    if app.is_child_view() {
        return vec![activity_rule(app, width), status_band(app, width)];
    }
    let mut rows = Vec::new();
    if let Some(row) = attachment_row(app, width) {
        rows.push(row);
    }
    rows.extend(input_rows(app, width));
    rows.push(activity_rule(app, width));
    rows.push(status_band(app, width));
    rows
}

/// Attached media, named rather than counted: the chips are the only thing
/// that tells you what a bare Enter is about to send.
fn attachment_row(app: &App, width: usize) -> Option<Line> {
    if app.attachments.is_empty() {
        return None;
    }
    let theme = &app.theme;
    let mut spans = vec![Span::new(" ".repeat(INSET), theme.muted)];
    for (index, source) in app.attachments.iter().take(3).enumerate() {
        // A queued message opened for editing can carry uploaded data URLs
        // as well as local paths; name both the way the transcript does.
        let (badge, name) = crate::media::attachment_display(source);
        if index > 0 {
            spans.push(Span::new("   ", theme.muted));
        }
        spans.extend(crate::view::span::media_chip(badge, &name, theme));
    }
    let more = app
        .attachments
        .len()
        .saturating_sub(3.min(app.attachments.len()));
    if more > 0 {
        spans.push(Span::new(format!("   +{more} more"), theme.muted));
    }
    Some(clamp(spans, width))
}

/// The hairline under the prompt is the product's heartbeat. Idle it is a
/// quiet rule; during a turn it breathes in the agent color; when the turn is
/// blocked on a human it stops moving and goes solid, which is impossible to
/// mistake for progress.
fn activity_rule(app: &App, width: usize) -> Line {
    let theme = &app.theme;
    let (glyph, color) = rule_state(app, theme);
    let rule = |cells: usize| Span::new(glyph.to_string().repeat(cells), color);
    // What Enter does while an engine works that takes nothing until it is
    // done. The prompt says so while it is empty; this stays while one types.
    if app.active_turn.is_some() && app.only_queues() && !app.is_child_view() {
        let label = format!(" {} ", app.language.text("Queue"));
        if let Some(lead) = width.checked_sub(label.width() + INSET + 8) {
            return Line::new(vec![
                rule(lead + 8),
                Span::new(label, theme.muted),
                rule(INSET),
            ]);
        }
    }
    Line::new(vec![rule(width)])
}

/// The same hairline under another box: breathing in the agent color while
/// `active`, a quiet rule otherwise.
pub(crate) fn pulse_rule(app: &App, width: usize, active: bool) -> Line {
    let theme = &app.theme;
    let (glyph, color) = if active {
        ('━', theme.pulse(theme.primary, breath(app.tick)))
    } else {
        ('─', theme.hairline())
    };
    Line::new(vec![Span::new(glyph.to_string().repeat(width), color)])
}

fn rule_state(app: &App, theme: &Theme) -> (char, Color) {
    if app.connection_lost.is_some() {
        return ('━', theme.pulse(theme.danger, breath(app.tick)));
    }
    if !app.pending_permissions.is_empty()
        || !app.pending_questions.is_empty()
        || !app.pending_elicitations.is_empty()
        || !app.pending_plans.is_empty()
    {
        return ('━', theme.accent);
    }
    if app.active_turn.is_some() || app.compacting_since().is_some() {
        return ('━', theme.pulse(theme.primary, breath(app.tick)));
    }
    ('─', theme.hairline())
}

/// A heartbeat over ~2.4s at the render tick: a quick rise and a long fall,
/// eased so the crest holds for a frame instead of snapping.
///
/// This used to be a symmetric triangle, which is why it was easy to miss. The
/// eye reports *rate of change*, not absolute difference — a slow linear fade
/// is exactly the signal peripheral vision adapts to and stops noticing, so
/// widening the range would not have helped. Concentrating the same swing into
/// a short attack gives it a transient to catch instead.
fn breath(tick: u64) -> f64 {
    const PERIOD: u64 = 12;
    const ATTACK: u64 = 4;
    let phase = tick % PERIOD;
    #[allow(clippy::cast_precision_loss)] // small counters, display only
    let ramp = if phase < ATTACK {
        phase as f64 / ATTACK as f64
    } else {
        1.0 - (phase - ATTACK) as f64 / (PERIOD - ATTACK) as f64
    };
    // Smoothstep: rounds the corners of the ramp so the beat reads as a swell
    // rather than a sawtooth, without softening the attack enough to lose it.
    ramp * ramp * (3.0 - 2.0 * ramp)
}

/// The instrument band: who is answering and on what, then whatever the
/// session is doing right now. One raised strip on the terminal's last row is
/// the whole of Pengby's persistent chrome.
fn status_band(app: &App, width: usize) -> Line {
    let theme = &app.theme;
    let identity = left_variants(app);
    let (state, essential) = right_segments(app, width);
    // Detail yields before identity: trim the state text down to what the
    // session cannot do without, keeping the model on screen. Only once even
    // that will not fit does identity start giving way — and then state wins,
    // because on a 40-column terminal "how do I stop this" outranks "on what
    // model".
    //
    // The approval mode is one word, told apart by its colour and its place at
    // the end of the left side, never by a label. `--yolo` answers this TUI's
    // requests whatever the chat's own mode is. In Auto, Yolo or --yolo,
    // requests are answered without asking, which the band keeps saying ahead
    // of a passing notice's detail. In Review a notice wins and the mode takes
    // what room is left. A chat that approves everything (Yolo, --yolo) is in
    // the danger colour, so it is never unnoticed.
    let chat_mode = app.chat_approval_mode();
    let answering = app.yolo || chat_mode != haarness_protocol::ApprovalMode::Review;
    let mode = if app.yolo {
        // The flag as it was typed, in every language.
        "--yolo"
    } else {
        app.language.text(match chat_mode {
            haarness_protocol::ApprovalMode::Auto => "auto",
            haarness_protocol::ApprovalMode::Yolo => "yolo",
            haarness_protocol::ApprovalMode::Review => "review",
        })
    };
    let mode = format!("  {mode}");
    let mode_style = if approves_everything(app) {
        theme.danger
    } else if answering {
        theme.accent
    } else {
        theme.muted
    };
    // How many of the left sides name the model, and the one a notice may push
    // the band back to: the chip, or how the work stands in a child's chat.
    let last = identity.len() - 1;
    let (named, floor) = if app.is_child_view() && last > CHILD_NAMED {
        (CHILD_NAMED, last - 1)
    } else {
        (last.max(1), last)
    };
    let fits = |left: &[Span], right: &[Span], reserved: usize| {
        measure(left) + measure(right) + reserved + 3 <= width
    };
    let mut fitted = None;
    let mut keeps_mode = false;
    if answering {
        'mode: for left in identity.iter().take(named) {
            for right in state.iter().take(essential + 1) {
                if fits(left, right, mode.width()) {
                    fitted = Some((left.clone(), right.clone()));
                    keeps_mode = true;
                    break 'mode;
                }
            }
        }
    }
    // The cut a notice takes to fit: the essential state cut to the room left
    // beside the model, or beside the chip alone when that leaves too little
    // to read; `None` when even that is too little.
    let cut_beside = |reserved: usize, any_room: bool| {
        [named - 1, floor, last].into_iter().find_map(|left_index| {
            let left = &identity[left_index];
            let room = width.saturating_sub(measure(left) + reserved + 3);
            (room >= MIN_NOTICE || (any_room && left_index == last)).then(|| {
                let essential_state = state.get(essential).cloned().unwrap_or_default();
                (left.clone(), cut(essential_state, room))
            })
        })
    };
    // Auto keeps its room: the notice is cut first.
    if answering
        && fitted.is_none()
        && let Some(cut) = cut_beside(mode.width(), false)
    {
        fitted = Some(cut);
        keeps_mode = true;
    }
    // A running turn has shorter states of its own to fall back on; a
    // notice has only itself.
    let notice_like = state.len() <= essential + 1;
    if fitted.is_none() {
        let lefts = if notice_like { named } else { identity.len() };
        'detail: for left in identity.iter().take(lefts) {
            for right in state.iter().take(essential + 1) {
                if fits(left, right, 0) {
                    fitted = Some((left.clone(), right.clone()));
                    break 'detail;
                }
            }
        }
    }
    // A notice that fits nowhere whole beside the model keeps the model, cut
    // to the room left, while the cut keeps two thirds of it; past that the
    // model gives way to the notice. One rule at every width, so the band's
    // left side does not change shape from one width to the next.
    if fitted.is_none() && notice_like {
        let notice = state.get(essential).cloned().unwrap_or_default();
        let whole = measure(&notice);
        let beside = |left: &Vec<Span>| width.saturating_sub(measure(left) + 3);
        let named_left = &identity[named - 1];
        let left = if beside(named_left) * 3 >= whole * 2 {
            named_left
        } else {
            // A passing notice never displaces how a child agent's work
            // stands, in the longer words where they fit.
            identity[named..=floor.max(named)]
                .iter()
                .find(|left| beside(left) >= whole)
                .unwrap_or(&identity[floor])
        };
        fitted = Some((left.clone(), cut(notice, beside(left))));
    }
    if fitted.is_none() {
        'identity: for right in state.iter().skip(essential + 1) {
            for left in &identity {
                if fits(left, right, 0) {
                    fitted = Some((left.clone(), right.clone()));
                    break 'identity;
                }
            }
        }
    }
    let (left, right) = fitted.or_else(|| cut_beside(0, true)).unwrap_or_default();
    // A chat that approves everything says so at every width: what is
    // happening is cut for it, the model gives way, and so does the end of an
    // agent's name that would fill the row on its own.
    let (left, right) = if approves_everything(app)
        && !keeps_mode
        && measure(&left) + measure(&right) + mode.width() + 3 > width
    {
        let chip = cut(
            identity.last().cloned().unwrap_or_default(),
            width.saturating_sub(mode.width() + 3),
        );
        let room = width.saturating_sub(measure(&chip) + mode.width() + 3);
        keeps_mode = true;
        (chip, cut(right, room))
    } else {
        (left, right)
    };
    let mut left = left;
    let mut left_width = measure(&left);
    let right_width = measure(&right);
    // Where the session works takes the room left once state and a mode that
    // keeps its room have theirs: the folder goes before a notice is cut.
    let reserved = if keeps_mode { mode.width() } else { 0 };
    if let Some(place) = place_segment(app) {
        let place_width = place.width() + 2;
        if left_width + place_width + right_width + reserved + 5 <= width {
            left.push(Span::new(format!("  {place}"), theme.muted).on(theme.surface));
            left_width += place_width;
        }
    }
    if keeps_mode || left_width + right_width + mode.width() + 3 <= width {
        left_width += mode.width();
        left.push(Span::new(mode, mode_style).on(theme.surface));
    }
    let mut spans = left;
    if !right.is_empty() {
        let gap = width.saturating_sub(left_width + right_width + 1);
        spans.push(Span::new(" ".repeat(gap), theme.muted).on(theme.surface));
        spans.extend(right);
        spans.push(Span::new(" ", theme.muted).on(theme.surface));
    }
    band(spans, width, theme)
}

/// Whether requests in the open chat are approved without anyone looking.
pub(crate) fn approves_everything(app: &App) -> bool {
    app.yolo || app.chat_approval_mode() == haarness_protocol::ApprovalMode::Yolo
}

fn measure(spans: &[Span]) -> usize {
    spans.iter().map(Span::width).sum()
}

/// The fewest cells a notice cut to fit the band is still worth reading in.
const MIN_NOTICE: usize = 16;

/// `spans` cut to `room` cells, ending in `…` when anything was left out.
fn cut(spans: Vec<Span>, room: usize) -> Vec<Span> {
    if measure(&spans) <= room {
        return spans;
    }
    let mut kept = clamp(spans, room.saturating_sub(1)).spans;
    if let Some(last) = kept.last_mut() {
        last.text.push('…');
    }
    kept
}

/// Who is answering and on what, richest first. The chip alone is the floor:
/// it is the one thing the band never gives up.
fn left_variants(app: &App) -> Vec<Vec<Span>> {
    let theme = &app.theme;
    let child = app.is_child_view();
    let engine = app.chat_engine_name();
    // Modes take the chip over: it is the one place that always answers
    // "what will this keystroke do?".
    let label = if app.permission_focus && !app.pending_permissions.is_empty() {
        app.language.text("approve").to_owned()
    } else if app.elicitation_owns_keys() {
        app.language.text("answer").to_owned()
    } else if app.plan_owns_keys() {
        app.language.text("review").to_owned()
    } else if child {
        app.language.text("child").to_owned()
    } else if app.shell_mode {
        app.language.text("shell").to_owned()
    } else if let Some(engine) = engine.as_ref().filter(|_| !app.chooses_agents()) {
        // An engine that is one agent of its own answers as itself.
        engine.clone()
    } else {
        app.agent().to_owned()
    };
    let chip = Span::new(format!(" {label} "), theme.bg)
        .on(chip_tone(app))
        .with_attributes(attr::BOLD);
    if child {
        return child_variants(app, &chip);
    }
    // With nothing connected, the configured default is a model nobody can
    // use yet; naming it would read as if the session were ready. An empty
    // catalog only means it has not loaded, so the model stays named then.
    let model = if let Some(engine) = &engine {
        // The engine once: on the chip, or before its model.
        let mut spans = vec![chip.clone()];
        let model = app.engine_model_name();
        if label != *engine {
            spans.push(Span::new(format!("  {engine}"), theme.muted).on(theme.surface));
        }
        if let Some(model) = model {
            spans.push(Span::new(format!("  {model}"), theme.text).on(theme.surface));
        }
        spans
    } else if app.providers.is_empty() || app.any_provider_connected() {
        let mut spans = vec![chip.clone()];
        spans.extend(native_model(app));
        spans
    } else {
        vec![
            chip.clone(),
            Span::new("  no model", theme.muted).on(theme.surface),
        ]
    };
    if let Some(custom) = app
        .custom_status_line
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return vec![
            vec![
                chip.clone(),
                Span::new("  ", theme.muted).on(theme.surface),
                Span::new(single_line(custom, 160), theme.text).on(theme.surface),
            ],
            model,
            vec![chip],
        ];
    }
    // Credit balances live in /billing: during a reply Cloud holds the
    // request's worst case, so a balance here would dip and recover each turn.
    let mut full = model.clone();
    for (badge, color) in badges(app) {
        full.push(Span::new("  ", theme.muted).on(theme.surface));
        full.push(
            Span::new(badge, color)
                .on(theme.surface)
                .with_attributes(attr::BOLD),
        );
    }
    if full.len() == model.len() {
        return vec![full, vec![chip]];
    }
    vec![full, model, vec![chip]]
}

/// The open chat's model on one of Pengby's providers, after its provider.
fn native_model(app: &App) -> [Span; 2] {
    let theme = &app.theme;
    [
        Span::new(
            format!(
                "  {}/",
                haarness_protocol::provider_display_id(&app.thread.provider)
            ),
            theme.muted,
        )
        .on(theme.surface),
        Span::new(
            app.model_label(&format!("{}/{}", app.thread.provider, app.thread.model)),
            theme.text,
        )
        .on(theme.surface),
    ]
}

/// How many of [`child_variants`] say who works there.
const CHILD_NAMED: usize = 4;

/// The band's left side in a child agent's chat, richest first: who works
/// there, on which model, at what effort and how it stands. A narrow band
/// gives up the time, the effort and the agent, then the model, so how the
/// work stands is the last to go before the chip.
fn child_variants(app: &App, chip: &Span) -> Vec<Vec<Span>> {
    let theme = &app.theme;
    let who = child_identity(app, true);
    let runs_on = child_identity(app, false);
    let effort: Vec<Span> = child_effort(app)
        .map(|(effort, color)| {
            Span::new(format!("  {effort}"), color)
                .on(theme.surface)
                .with_attributes(attr::BOLD)
        })
        .into_iter()
        .collect();
    let band = |parts: [&[Span]; 2], compact: bool| {
        let (text, color) = child_lifecycle(app, compact);
        let mut spans = vec![chip.clone()];
        spans.extend(parts.into_iter().flatten().cloned());
        spans.push(Span::new(format!("  {text}"), color).on(theme.surface));
        spans
    };
    vec![
        band([&who, &effort], false),
        band([&who, &effort], true),
        band([&who, &[]], true),
        band([&runs_on, &[]], true),
        band([&[], &[]], false),
        band([&[], &[]], true),
        vec![chip.clone()],
    ]
}

/// Who works in the open child agent's chat, and on which model. An engine
/// goes by its own name, after that of the person's agent it works as;
/// without `named`, the agent is left out.
fn child_identity(app: &App, named: bool) -> Vec<Span> {
    let theme = &app.theme;
    let agent = crate::escapes::spelled_out(&app.thread.agent);
    let quiet = |text: &str| Span::new(format!("  {text}"), theme.muted).on(theme.surface);
    let Some(engine) = app.chat_engine_name() else {
        let mut spans = Vec::new();
        if named && !agent.is_empty() {
            spans.push(quiet(&agent));
        }
        spans.extend(native_model(app));
        return spans;
    };
    let mut spans = Vec::new();
    if named && app.agent_engine(&app.thread.agent).is_some() && agent != engine {
        spans.push(quiet(&agent));
    }
    spans.push(quiet(&engine));
    // What the engine was given comes before what its chat is set to.
    let model = child_work(app)
        .and_then(|work| work.model.clone())
        .or_else(|| app.engine_model_name());
    if let Some(model) = model {
        spans.push(Span::new(format!("  {model}"), theme.text).on(theme.surface));
    }
    spans
}

/// The effort the open child agent works at, where one was set for it. What
/// this client would send with its own next message says nothing of it.
fn child_effort(app: &App) -> Option<(String, Color)> {
    let theme = &app.theme;
    if app.thread.ultracode {
        return Some(("ultracode".to_owned(), theme.accent));
    }
    // An agent's own effort counts where the agent is what runs: one of
    // Pengby's, or one made for the engine.
    let own = || {
        let agent = app.agents.iter().find(|it| it.id == app.thread.agent)?;
        let counts = app.chat_engine_name().is_none() || agent.external_engine().is_some();
        let effort = agent.effort.as_deref().filter(|_| counts)?;
        Some(crate::escapes::spelled_out(effort.trim()))
    };
    let given = child_work(app).and_then(|work| work.effort.clone());
    let effort = given.or_else(own)?;
    (!effort.is_empty() && effort != haarness_protocol::MODEL_DEFAULT_EFFORT)
        .then_some((effort, theme.muted))
}

/// What the engine that works in the open child agent's chat said of it.
fn child_work(app: &App) -> Option<&crate::state::EngineWork> {
    app.children
        .values()
        .filter(|task| task.child_thread_id == app.thread.id)
        .find_map(|task| task.engine.as_ref())
}

/// Where this session is working, short enough to live beside the model. The
/// full path belongs to the masthead; the band only needs the discriminator.
fn place_segment(app: &App) -> Option<String> {
    if app.is_child_view() {
        return None;
    }
    let info = app.server_info.as_ref()?;
    let place = info
        .workspace
        .as_deref()
        .and_then(|workspace| workspace.rsplit('/').next())
        .unwrap_or_default();
    match (place, info.git_branch.as_deref()) {
        ("", None) => None,
        ("", Some(branch)) => Some(branch.to_owned()),
        (place, None) => Some(place.to_owned()),
        (place, Some(branch)) => Some(format!("{place}  {branch}")),
    }
}

fn chip_tone(app: &App) -> Color {
    let theme = &app.theme;
    if app.connection_lost.is_some() {
        theme.danger
    } else if app.shell_mode
        || !app.pending_permissions.is_empty()
        || !app.pending_questions.is_empty()
        || !app.pending_elicitations.is_empty()
        || !app.pending_plans.is_empty()
    {
        theme.accent
    } else if app.is_child_view() {
        theme.user
    } else {
        theme.primary
    }
}

/// Session preferences worth a permanent marker. Ordinary defaults earn none:
/// a band that always says `default` teaches the eye to skip it.
fn badges(app: &App) -> Vec<(String, Color)> {
    let theme = &app.theme;
    let mut badges = Vec::new();
    if app.thread.ultracode {
        badges.push(("ultracode".to_owned(), theme.accent));
    } else if let Some(effort) = app
        .reasoning_effort
        .as_ref()
        // The model's own default is an ordinary default too.
        .filter(|effort| *effort != haarness_protocol::MODEL_DEFAULT_EFFORT)
    {
        badges.push((effort.clone(), theme.muted));
    } else if app.reasoning_effort.is_none()
        && let Some(effort) = app.engine_effort()
    {
        // Set for this engine alone, so it is no default one knows by heart.
        badges.push((effort.to_owned(), theme.muted));
    }
    if app.thinking == crate::state::ThinkingMode::Hide {
        badges.push((app.language.text("thinking_hidden").to_owned(), theme.muted));
    }
    if app.remote.paused(app.thread.id) {
        badges.push(("remote paused".to_owned(), theme.danger));
    } else if app.remote.shared(app.thread.id) {
        badges.push(("remote".to_owned(), theme.success()));
    }
    badges
}

/// Right-hand state, most to least verbose. The band renders the first
/// variant that fits, so nothing important is ever pushed off the edge by an
/// optional detail.
fn right_segments(app: &App, width: usize) -> (Vec<Vec<Span>>, usize) {
    let theme = &app.theme;
    let plain = |text: String, color: Color| vec![Span::new(text, color).on(theme.surface)];
    // Everything but a running turn is detail all the way down: its last
    // variant is the only essential one.
    let detail = |variants: Vec<Vec<Span>>| {
        let last = variants.len().saturating_sub(1);
        (variants, last)
    };

    if app.following_stopped {
        return detail(vec![
            plain(
                app.language
                    .text("not following the server · trying again in a minute, or restart Pengby")
                    .to_owned(),
                theme.danger,
            ),
            plain(
                app.language.text("not following the server").to_owned(),
                theme.danger,
            ),
        ]);
    }
    if let Some(attempt) = app.connection_lost {
        let reconnecting = app.language.text("reconnecting").to_owned();
        // Counting attempts forever explains nothing: once a few have
        // failed, say what is going on and what this client does about it.
        let state = match app.server_restart {
            Some(ServerRestart::Starting) => app.language.text("server stopped · restarting it"),
            Some(ServerRestart::Failed) => app
                .language
                .text("server stopped · restart failed · retrying"),
            None if attempt >= 3 => app.language.text("server unreachable · still retrying"),
            None => {
                return detail(vec![
                    plain(format!("reconnecting · attempt {attempt}"), theme.danger),
                    plain(reconnecting, theme.danger),
                ]);
            }
        };
        return detail(vec![
            plain(state.to_owned(), theme.danger),
            plain(reconnecting, theme.danger),
        ]);
    }
    if !app.pending_permissions.is_empty() {
        // The request's summary, cut to the room the band has left (the
        // folder goes first), or what it is when there is none.
        let notice = if app.notice.trim().is_empty() {
            app.language.text("approval needed").to_owned()
        } else {
            single_line(&app.notice, width)
        };
        return detail(vec![vec![
            Span::new(notice, theme.accent)
                .on(theme.surface)
                .with_attributes(attr::BOLD),
        ]]);
    }
    if app.active_turn.is_some() {
        return running_segments(app, theme);
    }
    // A `/compact` summary on its way: said as a turn's own compaction is.
    if let Some(started) = app.compacting_since() {
        return detail(vec![vec![
            Span::new(
                crate::compaction::compacting_text(started.elapsed().as_secs()),
                theme.primary,
            )
            .on(theme.surface)
            .with_attributes(attr::BOLD),
        ]]);
    }
    let background = app.root_descendant_active_count();
    // Commands left running in the background: a dev server may run for
    // hours while the chat is done, so they are counted quietly.
    let commands = app.background_command_count();
    let running_commands = (commands > 0).then(|| {
        app.language
            .count(commands as u64, "1 background", "{count} background")
    });
    let team = app.swarm_hint();
    if background > 0 {
        let mut activity = team.unwrap_or_else(|| agent_count(app, background));
        if let Some(commands) = &running_commands {
            activity = format!("{activity}  {commands}");
        }
        let target = InterruptTarget::Session(app.root_thread_id);
        let hint = if app
            .ctrl_c_action
            .as_ref()
            .is_some_and(|(candidate, armed)| {
                *candidate == target && armed.elapsed() <= std::time::Duration::from_secs(5)
            }) {
            app.language.text("ctrl+c to stop")
        } else if app
            .escape_interrupt
            .as_ref()
            .is_some_and(|(candidate, armed)| {
                *candidate == target && armed.elapsed() <= std::time::Duration::from_secs(5)
            })
        {
            app.language.text("esc to stop")
        } else {
            // Unarmed, the band says nothing about stopping: the first
            // ctrl+c or esc press is the moment to explain the second.
            ""
        };
        if hint.is_empty() {
            return detail(vec![plain(activity, theme.primary)]);
        }
        return detail(vec![
            plain(format!("{activity}  {hint}"), theme.primary),
            plain(activity, theme.primary),
        ]);
    }
    if app.effective_viewport_offset() > 0 {
        return detail(vec![
            plain(SCROLLED.to_owned(), theme.muted),
            plain("scrolled".to_owned(), theme.muted),
        ]);
    }
    // Feedback and ambient state share the slot: the notice answers what you
    // just did, the counters answer what the session has cost. Neither one is
    // worth hiding the other, so they only compete for room.
    let mut notice = app.language.text(app.notice.trim()).to_owned();
    // A finished task on an engine can go on as a chat of its own, which only
    // its own view offers by key.
    if app.can_promote() && !app.notice_is_fresh(std::time::Instant::now()) {
        app.language
            .text("alt+p makes this a chat of its own")
            .clone_into(&mut notice);
    }
    let (input_tokens, output_tokens) = app.usage_totals();
    let usage = (input_tokens + output_tokens > 0).then(|| {
        let fill = app
            .context_fill()
            .filter(|fill| *fill >= 0.01)
            .map_or_else(String::new, |fill| {
                format!("{:.0}% ctx  ", (fill * 100.0).clamp(0.0, 100.0))
            });
        let cost = app.usage_cost().map_or_else(String::new, |cost| {
            if cost <= 0.0 {
                String::new()
            } else if cost < 0.005 {
                "  <$0.01".to_owned()
            } else {
                format!("  ${cost:.2}")
            }
        });
        let flow = format!(
            "{}↑ {}↓",
            compact_count(input_tokens),
            compact_count(output_tokens)
        );
        (format!("{fill}{flow}{cost}"), format!("{fill}{flow}"), flow)
    });
    // A notice that fits nowhere whole is cut to the room the band has left
    // (`status_band`), not to a fixed share of it. Commands in the background
    // stay beside it while there is room, and take its place once it fades.
    // So is a team between two turns.
    let quietly = match (team, running_commands) {
        (Some(team), Some(commands)) => Some(format!("{team}  {commands}")),
        (team, commands) => team.or(commands),
    };
    if let Some(commands) = quietly {
        let mut variants = Vec::new();
        let tiers = usage.map_or_else(Vec::new, |(full, medium, flow)| vec![full, medium, flow]);
        let lead = if notice.is_empty() {
            commands.clone()
        } else {
            format!("{notice}  {commands}")
        };
        for tier in tiers {
            variants.push(plain(format!("{lead}  {tier}"), theme.muted));
        }
        variants.push(plain(lead, theme.muted));
        // Narrow, a notice that answers what was just done keeps its place;
        // an older one gives it to the commands.
        if !notice.is_empty() {
            if app.notice_is_fresh(std::time::Instant::now()) {
                variants.push(plain(notice.clone(), theme.muted));
            } else {
                variants.push(plain(commands, theme.muted));
            }
        }
        return detail(variants);
    }
    match (notice.is_empty(), usage) {
        (false, Some((full, medium, flow))) => detail(vec![
            plain(format!("{notice}  {full}"), theme.muted),
            plain(format!("{notice}  {medium}"), theme.muted),
            plain(format!("{notice}  {flow}"), theme.muted),
            plain(notice.clone(), theme.muted),
        ]),
        (false, None) => detail(vec![plain(notice.clone(), theme.muted)]),
        (true, Some((full, medium, flow))) => detail(vec![
            plain(full, theme.muted),
            plain(medium, theme.muted),
            plain(flow, theme.muted),
        ]),
        // Place already sits in the identity half, so the quietest possible
        // band just carries the build.
        (true, None) => detail(vec![plain(
            app.server_info
                .as_ref()
                .map_or_else(String::new, |info| format!("v{}", info.version)),
            theme.muted,
        )]),
    }
}

/// What the band says while the conversation is scrolled back, with the key
/// that returns to the latest reply.
const SCROLLED: &str = "scrolled  End";

/// How many agents this chat has working ("1 agent", "3 agents").
fn agent_count(app: &App, count: usize) -> String {
    app.language
        .count(count as u64, "1 agent", "{count} agents")
}

/// A running turn narrates what it is actually doing (from `turn.status`),
/// never a stale free-text notice. Its interrupt escape hatch is the last
/// thing dropped; optional queue text and the key that opens the agents at
/// work yield first.
fn running_segments(app: &App, theme: &Theme) -> (Vec<Vec<Span>>, usize) {
    let phase = phase_text(app);
    let interrupt = interrupt_hint(app);
    let agents_at_work = app
        .phase
        .as_ref()
        .is_some_and(|phase| phase.state == "child_tasks")
        && app.running_children() > 0;
    let hint = if interrupt.is_empty() && agents_at_work {
        "ctrl+o"
    } else {
        interrupt
    };
    // The strip above the prompt already lists the messages themselves.
    let steering = match app.pending_follow_ups().len() {
        0 => String::new(),
        count => app
            .language
            .count(count as u64, "1 steering", "{count} steering"),
    };
    let build = |show_phase: bool, details: [&str; 3]| {
        let mut spans = Vec::new();
        if show_phase {
            spans.push(
                Span::new(phase.clone(), theme.primary)
                    .on(theme.surface)
                    .with_attributes(attr::BOLD),
            );
        }
        for detail in details.into_iter().filter(|detail| !detail.is_empty()) {
            let gap = if spans.is_empty() { "" } else { "  " };
            spans.push(Span::new(format!("{gap}{detail}"), theme.muted).on(theme.surface));
        }
        spans
    };
    if app.effective_viewport_offset() > 0 {
        return (
            vec![
                build(true, [&steering, SCROLLED, hint]),
                build(true, ["", SCROLLED, interrupt]),
                build(false, ["", SCROLLED, interrupt]),
                build(false, ["", "scrolled", interrupt]),
                build(true, ["", "", interrupt]),
                build(true, [""; 3]),
            ],
            1,
        );
    }
    (
        vec![
            build(true, [&steering, "", hint]),
            build(true, ["", "", hint]),
            build(true, ["", "", interrupt]),
            build(true, [""; 3]),
        ],
        2,
    )
}

fn interrupt_hint(app: &App) -> &str {
    // The phase itself says that the turn is stopping.
    if app
        .phase
        .as_ref()
        .is_some_and(|phase| phase.state == "stopping")
    {
        return "";
    }
    // Unarmed, there is no hint: the band shows what the session is doing,
    // and the first ctrl+c or esc press explains the second one.
    app.active_turn.map_or("", |turn| {
        if app
            .ctrl_c_action
            .as_ref()
            .is_some_and(|(candidate, armed)| {
                *candidate == InterruptTarget::Turn(turn)
                    && armed.elapsed() <= std::time::Duration::from_secs(5)
            })
        {
            app.language.text("ctrl+c to stop")
        } else if app
            .escape_interrupt
            .as_ref()
            .is_some_and(|(candidate, armed)| {
                *candidate == InterruptTarget::Turn(turn)
                    && armed.elapsed() <= std::time::Duration::from_secs(5)
            })
        {
            app.language.text("esc to stop")
        } else {
            ""
        }
    })
}

/// Render the lifecycle of the child task backing the currently viewed
/// thread. Only genuinely live states receive a timer; terminal states never
/// derive elapsed time from `started_at`, so their display cannot keep ticking.
fn child_lifecycle(app: &App, compact: bool) -> (String, Color) {
    let task = app
        .children
        .values()
        .find(|task| task.child_thread_id == app.thread.id);
    let Some(task) = task else {
        if let Some(state) = super::swarm::member_state(app) {
            return state;
        }
        return if app.active_turn.is_some() {
            (app.language.text("running").into(), app.theme.primary)
        } else {
            (
                if compact {
                    "unknown".into()
                } else {
                    "status unavailable".into()
                },
                app.theme.muted,
            )
        };
    };
    let elapsed = || {
        task.elapsed_seconds()
            .map_or_else(String::new, |seconds| format!(" {seconds}s"))
    };
    match task.state.as_str() {
        "running" if compact => (app.language.text("running").into(), app.theme.primary),
        "running" => (
            format!("{}{}", app.language.text("running"), elapsed()),
            app.theme.primary,
        ),
        "waiting_permission" if compact => (app.language.text("waiting").into(), app.theme.accent),
        "waiting_permission" => (
            format!("{}{}", app.language.text("waiting for approval"), elapsed()),
            app.theme.accent,
        ),
        "done" => (app.language.text("completed").into(), app.theme.success()),
        "failed" => (app.language.text("failed").into(), app.theme.danger),
        "cancelled" => (app.language.text("cancelled").into(), app.theme.muted),
        // Pengby stopped it before it finished, as its delegation's row says.
        "interrupted" => (app.language.text("didn't finish").into(), app.theme.muted),
        state => (state.to_owned(), app.theme.muted),
    }
}

/// How long Auto's reviewer runs before the activity text says so: a quick
/// review never flashes a word.
const REVIEW_NOTICE_MS: u128 = 800;

/// Human phrase for the turn's current phase, with per-phase elapsed time.
fn phase_text(app: &App) -> String {
    let turn_elapsed = app
        .turn_started
        .map_or(0, |started| started.elapsed().as_secs());
    // Before a first token the model may be thinking or still on its way:
    // only reasoning that actually streams is called thinking.
    let waiting = if app.reasoning_preview.is_empty() {
        "working"
    } else {
        "thinking"
    };
    // Waiting on computer use's strip, which the person paused: nothing moves
    // until they resume, so no seconds count either. A question for the
    // person still comes first, and other work shows as usual.
    if app.screen_waiting()
        && !app.phase.as_ref().is_some_and(|phase| {
            matches!(
                phase.state.as_str(),
                "waiting_permission" | "waiting_question" | "stopping"
            )
        })
    {
        return app.language.text("paused").into();
    }
    // A plan that waits is known from the server's list also right after the
    // terminal was opened again, before any news of the turn itself.
    if app.plan_card().is_some() {
        return app.language.text("waiting for your decision").into();
    }
    let Some(phase) = &app.phase else {
        return format!("{} {turn_elapsed}s", app.language.text(waiting));
    };
    let elapsed = phase.elapsed_seconds();
    match phase.state.as_str() {
        "responding" => format!("{} {turn_elapsed}s", app.language.text("writing")),
        // A quick review shows as the tool it is about; a slow one says so,
        // with its seconds once there is a whole one to show.
        "reviewing" if phase.heard_millis() >= REVIEW_NOTICE_MS => {
            let seconds = phase.heard_millis() / 1000;
            if seconds == 0 {
                app.language.text("reviewing…").to_owned()
            } else {
                format!("{} {seconds}s", app.language.text("reviewing…"))
            }
        }
        "tool" | "reviewing" => {
            let tool = phase.tool.as_deref().unwrap_or("tool");
            let agents = if app.is_child_view() {
                0
            } else {
                app.running_children()
            };
            match agents {
                0 => format!("{tool} {elapsed}s"),
                count => format!("{tool} + {} {elapsed}s", agent_count(app, count)),
            }
        }
        "waiting_permission" => app.language.text("waiting for approval").into(),
        "waiting_question" => app.language.text("waiting for your answer").into(),
        "child_tasks" => match app.running_children() {
            0 => format!("{} {elapsed}s", app.language.text("agents")),
            running => format!("{} {elapsed}s", agent_count(app, running)),
        },
        "compacting" => crate::compaction::compacting_text(elapsed),
        "retrying" => format!("recovering incomplete response {elapsed}s"),
        "stopping" => app.language.text("stopping").into(),
        "done" => app.language.text("finishing").into(),
        _ => format!("{} {turn_elapsed}s", app.language.text(waiting)),
    }
}

/// What the empty prompt says it is for. While work runs that is what Enter
/// does with a message, which the project's input mode decides (`/input-mode`;
/// Alt+Enter always queues).
pub(crate) fn placeholder(app: &App) -> &'static str {
    if app.shell_mode {
        "shell command…"
    } else if !app.attachments.is_empty() {
        "Add a question, or Enter to send media"
    } else if app.active_turn.is_some()
        && app.queue_edit.is_none()
        && app.first_pending_question().is_none()
    {
        if app.only_queues() || app.input_delivery == Some(haarness_protocol::InputDelivery::Queue)
        {
            "Enter queues"
        } else {
            "Enter steers · alt+enter queues"
        }
    } else {
        "Ask anything…"
    }
}

/// What the empty prompt says while the card above it has the keyboard.
pub(crate) fn card_hint(app: &App) -> &'static str {
    if app.plan_writing() {
        "Say what to change above · esc to go back"
    } else if app.plan_owns_keys() {
        "Decide on the plan above · ctrl+g to type"
    } else if app.elicitation_owns_keys() {
        "Fill in the request above · ctrl+g to type"
    } else {
        "Answer the approval above · ctrl+g to type"
    }
}

/// Multiline input rows: logical lines soft-wrap to the frame width (long
/// prompts stay fully visible while typing), windowed to `MAX_INPUT_ROWS`
/// around the cursor, with the cursor cell on the selection background.
fn input_rows(app: &App, width: usize) -> Vec<Line> {
    let theme = &app.theme;
    // While the approval card owns the keyboard the prompt draws no live
    // cursor: keys answer the card until one is clearly typing, or ctrl+g
    // hands the keyboard back.
    let card_owns_keys =
        app.form_owns_keys() || app.permission_focus && !app.pending_permissions.is_empty();
    if app.composer.is_empty() && card_owns_keys {
        // Wrapped rather than cut: the way back to typing is its last words.
        let hint = app.language.text(card_hint(app));
        return textwrap::wrap(hint, width.saturating_sub(INSET * 2).max(10))
            .into_iter()
            .map(|row| {
                clamp(
                    vec![
                        Span::new(" ".repeat(INSET), theme.muted),
                        Span::new(row.into_owned(), theme.muted),
                    ],
                    width,
                )
            })
            .collect();
    }
    let lead = app
        .shell_mode
        .then(|| Span::new("! ", theme.accent).with_attributes(attr::BOLD));
    editor_rows(
        app,
        &app.composer,
        app.language.text(placeholder(app)),
        lead,
        !card_owns_keys,
        width,
    )
}

/// What `composer` holds, wrapped to `width` with its cursor, or its
/// `placeholder` while it is empty; `lead` opens the first row. Without
/// `focused` the cursor is not drawn.
pub(crate) fn editor_rows(
    app: &App,
    composer: &crate::input::composer::Composer,
    placeholder: &str,
    lead: Option<Span>,
    focused: bool,
    width: usize,
) -> Vec<Line> {
    let theme = &app.theme;
    if composer.is_empty() {
        let mut spans = vec![Span::new(" ".repeat(INSET), theme.muted)];
        spans.extend(lead);
        if app.language.is_rtl() {
            // A bidi-aware terminal reverses a right-to-left placeholder in
            // place, which would carry a cursor drawn on its first letter to
            // the middle of the row. The cursor gets a cell of its own.
            spans.push(cursor_span(" ".to_owned(), app));
            spans.push(Span::new(placeholder.to_owned(), theme.muted));
            return vec![clamp(spans, width)];
        }
        let mut characters = placeholder.chars();
        let head = characters
            .next()
            .map_or_else(|| " ".to_owned(), String::from);
        spans.push(cursor_span(head, app));
        spans.push(Span::new(characters.as_str().to_owned(), theme.muted));
        return vec![clamp(spans, width)];
    }
    let text = composer.text();
    let cursor = composer.cursor();
    let inner_width = width.saturating_sub(INSET * 2 + 2).max(10);

    // Flatten logical rows into display-cell-wrapped rows, tracking the cursor
    // as a UTF-8 boundary inside its segment.
    let mut display: Vec<(String, Option<usize>)> = Vec::new();
    let mut byte_offset = 0;
    for row in text.split('\n') {
        let row_start = byte_offset;
        byte_offset += row.len() + 1;
        let cursor_here = cursor >= row_start && cursor <= row_start + row.len();
        let cursor_byte = if cursor_here {
            (cursor - row_start).min(row.len())
        } else {
            0
        };
        if row.is_empty() {
            display.push((String::new(), cursor_here.then_some(0)));
            continue;
        }
        // Rows break after the last space that fits, as prose wraps; a word
        // longer than a row (a path, a URL) breaks where it reaches the edge.
        // Every byte stays in exactly one row, so the cursor maps exactly. A
        // tab reaches the next stop counted from its row's start, as
        // `drawn` opens it.
        let mut start = 0;
        let mut cells = 0;
        let mut after_space: Option<usize> = None;
        for (index, character) in row.char_indices() {
            let mut character_width = draft_cells(character, cells);
            while index > start && cells + character_width > inner_width {
                let cut = after_space
                    .take()
                    .filter(|cut| *cut > start)
                    .unwrap_or(index);
                let segment = row[start..cut].to_owned();
                let holds_cursor = cursor_here && cursor_byte >= start && cursor_byte < cut;
                display.push((segment, holds_cursor.then(|| cursor_byte - start)));
                start = cut;
                cells = row[start..index]
                    .chars()
                    .fold(0, |used, character| used + draft_cells(character, used));
                character_width = draft_cells(character, cells);
            }
            cells += character_width;
            if character == ' ' {
                after_space = Some(index + 1);
            }
        }
        {
            let end = row.len();
            let segment = row[start..end].to_owned();
            let holds_cursor = cursor_here && cursor_byte >= start && cursor_byte <= end;
            display.push((segment, holds_cursor.then(|| cursor_byte - start)));
        }
    }

    let cursor_display = display
        .iter()
        .position(|(_, cursor)| cursor.is_some())
        .unwrap_or(0);
    let visible = display.len().min(MAX_INPUT_ROWS);
    let start = (cursor_display + 1)
        .saturating_sub(visible)
        .min(display.len().saturating_sub(visible));

    let mut lead = lead;
    let mut lines = Vec::new();
    let last = start + visible - 1;
    for (index, (row, cursor_column)) in display.iter().enumerate() {
        if index < start || index > last {
            continue;
        }
        // Rows of the draft out of the window above or below are marked in
        // the margin, where they cost no room.
        let margin = if index == start && start > 0 {
            "▴ "
        } else if index == last && last + 1 < display.len() {
            "▾ "
        } else {
            "  "
        };
        let mut spans = vec![Span::new(margin, theme.muted)];
        if index == start {
            spans.extend(lead.take());
        }
        let plain = Span::new("", theme.text);
        let mut drawn_to = 0;
        if let Some(column) = cursor_column {
            let column = (*column).min(row.len());
            drawn(&mut spans, &row[..column], &mut drawn_to, &plain);
            let mut tail = row[column..].chars();
            let cursor_cell = |value: String| {
                if focused {
                    cursor_span(value, app)
                } else {
                    Span::new(value, theme.text)
                }
            };
            match tail.next() {
                None => spans.push(cursor_cell(" ".to_owned())),
                // On a tab the cursor takes the first of its cells, which a
                // selection copies as the tab; the rest are drawn only.
                Some('\t') => {
                    let cells = draft_cells('\t', drawn_to);
                    let mut first = cursor_cell(" ".to_owned());
                    first.tab = true;
                    spans.push(first);
                    spans.push(Span::new(" ".repeat(cells - 1), theme.text).unselectable());
                    drawn_to += cells;
                }
                Some(value) => {
                    spans.push(cursor_cell(value.to_string()));
                    drawn_to += draft_cells(value, drawn_to);
                }
            }
            drawn(&mut spans, tail.as_str(), &mut drawn_to, &plain);
        } else {
            drawn(&mut spans, row, &mut drawn_to, &plain);
        }
        lines.push(clamp(spans, width));
    }
    lines
}

/// Cells a character of the draft takes `cells` into its row: a tab reaches
/// the next stop.
fn draft_cells(character: char, cells: usize) -> usize {
    if character == '\t' {
        crate::view::span::tab_cells(cells, crate::view::span::CODE_TABS)
    } else {
        character.width().unwrap_or(0)
    }
}

/// A piece of a draft row as drawn, in `template`'s style: each tab as a
/// [`crate::view::span::tab_span`] to its stop; `column` counts the cells
/// drawn so far.
fn drawn(spans: &mut Vec<Span>, text: &str, column: &mut usize, template: &Span) {
    for (index, piece) in text.split('\t').enumerate() {
        if index > 0 {
            let cells = draft_cells('\t', *column);
            spans.push(crate::view::span::tab_span(template, cells));
            *column += cells;
        }
        if !piece.is_empty() {
            *column += piece
                .chars()
                .map(|character| character.width().unwrap_or(0))
                .sum::<usize>();
            let mut span = template.clone();
            piece.clone_into(&mut span.text);
            spans.push(span);
        }
    }
}

/// A cursor must remain unmistakable on every theme and at end-of-line,
/// where the cell is a styled space rather than a visible glyph.
fn cursor_span(text: impl Into<String>, app: &App) -> Span {
    Span::new(text, app.theme.bg)
        .on(app.theme.primary)
        .with_attributes(attr::BOLD)
}

/// Trim styled runs to `width` display cells without splitting a wide glyph.
fn clamp(content: Vec<Span>, width: usize) -> Line {
    let mut remaining = width;
    let mut spans = Vec::with_capacity(content.len());
    for mut span in content {
        if remaining == 0 {
            break;
        }
        let mut text = String::new();
        for character in span.text.chars() {
            let cells = character.width().unwrap_or(0);
            if cells > remaining {
                break;
            }
            text.push(character);
            remaining -= cells;
        }
        if !text.is_empty() {
            span.text = text;
            spans.push(span);
        }
    }
    Line::new(spans)
}

/// One continuous raised strip, filled to the frame edge so the band reads as
/// a physical edge of the application rather than a line of text.
fn band(content: Vec<Span>, width: usize, theme: &Theme) -> Line {
    let mut line = clamp(content, width);
    let used: usize = line.spans.iter().map(Span::width).sum();
    if used < width {
        line.spans
            .push(Span::new(" ".repeat(width - used), theme.muted).on(theme.surface));
    }
    for span in &mut line.spans {
        span.bg.get_or_insert(theme.surface);
    }
    line
}
