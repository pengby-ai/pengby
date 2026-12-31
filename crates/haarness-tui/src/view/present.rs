//! What a `present` call shows in the conversation: a plan with what became
//! of it, folded to a row or two once it is decided, or the report of
//! finished work as a small bordered block.

use crate::width::DisplayWidth as _;
use haarness_opentui::{Color, Line, Span, attr};
use haarness_protocol::{
    CompletionReport, Item, ItemData, PlanReviewAction, Presentation, PresentedPlan,
    ReportCheckStatus,
};

use crate::markdown::render_markdown;
use crate::plan_review::decision_text;
use crate::state::App;
use crate::theme::Theme;
use crate::view::frame::{HitTarget, TaggedLines};
use crate::view::span::{single_line, spinner, wrap_spans};

/// The widest a report gets, on however wide a terminal: past this its lines
/// are hard to read.
const MAX_REPORT: usize = 96;
/// Files named under a report before it only counts them, unless opened.
const FILE_ROWS: usize = 3;

/// What `item`, a `present` call, shows. `None` for one whose input says
/// neither a plan nor a report: its row reads as any tool's does.
pub fn call_block(
    app: &App,
    item: &Item,
    call_id: &str,
    arguments: &serde_json::Value,
    result: Option<&Item>,
    width: usize,
) -> Option<TaggedLines> {
    let (metadata, failed) = match result.map(|result| &result.data) {
        Some(ItemData::ToolResult {
            metadata, is_error, ..
        }) => (Some(metadata), *is_error),
        _ => (None, false),
    };
    let kept = metadata.is_some_and(|metadata| metadata.get("present").is_some());
    if failed && !kept && !stopped(result) {
        return None;
    }
    match Presentation::of_call(arguments, metadata)? {
        Presentation::Plan(plan) => Some(plan_block(app, item, call_id, &plan, result, width)),
        Presentation::Report(report) => Some(report_block(app, item, &report, result, width)),
    }
}

/// Whether the call ended because its turn did, before anybody decided.
fn stopped(result: Option<&Item>) -> bool {
    result.is_some_and(|item| {
        matches!(&item.data, ItemData::ToolResult { output, metadata, .. }
            if output.trim() == "operation cancelled" || crate::state::unfinished(metadata))
    })
}

fn plan_block(
    app: &App,
    item: &Item,
    call_id: &str,
    plan: &PresentedPlan,
    result: Option<&Item>,
    width: usize,
) -> TaggedLines {
    let theme = &app.theme;
    let mut block = TaggedLines::default();
    let waits = app
        .pending_plans
        .iter()
        .any(|pending| pending.call_id.as_deref() == Some(call_id));
    let action = plan
        .action
        .or_else(|| result.map(|_| PlanReviewAction::Cancel));
    let (mark, tone, state) = match action {
        None if waits => (
            "◆".to_owned(),
            theme.accent,
            app.language.text("waiting for your decision").to_owned(),
        ),
        None if item.turn_id.is_some() && item.turn_id == app.active_turn => {
            (spinner(app.tick).to_string(), theme.accent, String::new())
        }
        None => (
            "◇".to_owned(),
            theme.muted,
            decision_text(PlanReviewAction::Cancel, None, app.language),
        ),
        Some(action) => {
            let (mark, tone) = match action {
                PlanReviewAction::Approve | PlanReviewAction::ApproveClear => {
                    ("✓", theme.success())
                }
                PlanReviewAction::Revise => ("↺", theme.accent),
                PlanReviewAction::Dismiss | PlanReviewAction::Cancel => ("◇", theme.muted),
            };
            let agent = plan.target_agent.as_deref().filter(|_| plan.switched);
            (
                mark.to_owned(),
                tone,
                decision_text(action, agent, app.language),
            )
        }
    };
    // The state is what a glance is for: the title gives way to it.
    let label = app.language.text("Plan");
    let state = if state.is_empty() {
        state
    } else {
        format!("  {state}")
    };
    let room = width.saturating_sub(4 + label.width() + 3 + state.width() + 3);
    let title = crate::escapes::spelled_out(&plan.title);
    let mut row = Line::new(vec![
        Span::new(format!("  {mark} "), tone).with_attributes(attr::BOLD),
        Span::new(format!("{label} · "), theme.muted),
        Span::new(single_line(&title, room.max(12)), theme.text),
        Span::new(state, tone),
    ]);
    // The card shows a plan that waits; its row has nothing to open.
    let open = result.map(|result| (result.id, app.expanded.contains(&result.id)));
    if let Some((_, open)) = open {
        let fold = if open { "  ▾" } else { "  ▸" };
        row.spans.push(Span::new(fold, theme.muted).unselectable());
    }
    match open {
        Some((result, _)) => block.push_tagged(row, HitTarget::ToolToggle(result)),
        None => block.push(row),
    }
    if let Some(feedback) = &plan.feedback {
        let feedback = crate::escapes::spelled_out(feedback.trim());
        let shown = match open {
            Some((_, true)) => feedback,
            _ => single_line(&feedback, width.saturating_sub(8)),
        };
        for part in shown.lines() {
            block.extend(wrap_spans(
                &[Span::new(part.to_owned(), theme.muted)],
                width,
                "    │ ",
                "    │ ",
                theme.hairline(),
            ));
        }
    }
    if let Some((_, true)) = open {
        block.push(Line::empty());
        for part in plan.summary.lines() {
            block.extend(wrap_spans(
                &[Span::new(crate::escapes::spelled_out(part), theme.muted)],
                width,
                "    ",
                "    ",
                theme.muted,
            ));
        }
        block.push(Line::empty());
        block.extend(app.cached_render(item.id, width, || {
            render_markdown(&plan.body, width, theme, "    ")
        }));
    }
    block
}

/// A bordered block being filled, a row at a time.
struct Frame<'a> {
    theme: &'a Theme,
    /// Cells between the border's sides, their margins left out.
    inner: usize,
    rows: TaggedLines,
}

impl Frame<'_> {
    fn edge(&self) -> Color {
        self.theme.hairline()
    }

    fn rule(&mut self, left: char, right: char) {
        let line = "─".repeat(self.inner + 2);
        let rule = Span::new(format!("  {left}{line}{right}"), self.edge()).unselectable();
        self.rows.push(Line::new(vec![rule]));
    }

    fn row(&mut self, spans: Vec<Span>, target: Option<HitTarget>) {
        let used: usize = spans.iter().map(Span::width).sum();
        let mut row = vec![Span::new("  │ ", self.edge()).unselectable()];
        row.extend(spans);
        let pad = " ".repeat(self.inner.saturating_sub(used) + 1);
        row.push(Span::new(pad, self.theme.text).unselectable());
        row.push(Span::new("│", self.edge()).unselectable());
        match target {
            Some(target) => self.rows.push_tagged(Line::new(row), target),
            None => self.rows.push(Line::new(row)),
        }
    }

    /// Text wrapped to the block, after `lead` on its first row.
    fn wrapped(&mut self, lead: &str, spans: &[Span], tone: Color, target: Option<&HitTarget>) {
        let hang = " ".repeat(lead.width());
        for line in wrap_spans(spans, self.inner, lead, &hang, tone) {
            self.row(line.spans, target.cloned());
        }
    }
}

fn report_block(
    app: &App,
    item: &Item,
    report: &CompletionReport,
    result: Option<&Item>,
    width: usize,
) -> TaggedLines {
    let theme = &app.theme;
    let clean = |text: &str| crate::escapes::spelled_out(text);
    let fold = result.map(|result| result.id);
    let open = fold.is_some_and(|id| app.expanded.contains(&id));
    let toggle = fold.map(HitTarget::ToolToggle);
    let failed = report
        .checks
        .iter()
        .any(|check| check.status == ReportCheckStatus::Failed);
    let mut frame = Frame {
        theme,
        inner: width.min(MAX_REPORT).saturating_sub(6).max(20),
        rows: TaggedLines::default(),
    };
    frame.rule('╭', '╮');
    let (mark, tone) = if failed {
        ("! ", theme.accent)
    } else {
        ("✓ ", theme.success())
    };
    let title = Span::new(clean(&report.title), theme.text).with_attributes(attr::BOLD);
    frame.wrapped(mark, &[title], tone, toggle.as_ref());
    for part in report.summary.lines() {
        let words = Span::new(clean(part), theme.text);
        frame.wrapped("  ", &[words], theme.text, None);
    }

    if !report.checks.is_empty() {
        frame.row(Vec::new(), None);
        check_rows(app, report, &mut frame);
    }
    if !report.files.is_empty() {
        file_rows(app, report, open, toggle.as_ref(), &mut frame);
    }
    if let Some(body) = &report.body {
        frame.row(Vec::new(), None);
        let words = app.language.text("Details");
        let mark = if open { "▾ " } else { "▸ " };
        let row = vec![Span::new(format!("{mark}{words}"), theme.muted)];
        frame.row(row, toggle.clone());
        if open {
            let inner = frame.inner;
            let lines =
                app.cached_render(item.id, inner, || render_markdown(body, inner, theme, "  "));
            for line in lines {
                frame.row(line.spans, None);
            }
        }
    }
    if !report.next_steps.is_empty() {
        frame.row(Vec::new(), None);
        for step in &report.next_steps {
            let step = clean(step);
            let target = HitTarget::Suggest(step.as_str().into());
            let words = Span::new(step, theme.primary);
            frame.wrapped("→ ", &[words], theme.muted, Some(&target));
        }
    }
    frame.rule('╰', '╯');
    frame.rows
}

const fn check_mark(status: ReportCheckStatus, theme: &Theme) -> (&'static str, Color) {
    match status {
        ReportCheckStatus::Passed => ("✓", theme.diff.added),
        ReportCheckStatus::Failed => ("✗", theme.danger),
        ReportCheckStatus::Skipped => ("–", theme.muted),
    }
}

/// The checks side by side, as many as a row holds, then why each that did
/// not pass did not.
fn check_rows(app: &App, report: &CompletionReport, frame: &mut Frame<'_>) {
    const GAP: usize = 3;
    let theme = &app.theme;
    let mut row: Vec<Span> = Vec::new();
    let mut used = 0;
    for check in &report.checks {
        let (mark, tone) = check_mark(check.status, theme);
        let label = crate::escapes::spelled_out(&check.label);
        let label = single_line(&label, frame.inner.saturating_sub(4));
        let wide = 2 + label.width();
        if used > 0 && used + GAP + wide > frame.inner {
            frame.row(std::mem::take(&mut row), None);
            used = 0;
        }
        let lead = if used == 0 { 2 } else { GAP };
        row.push(Span::new(" ".repeat(lead), theme.text));
        row.push(Span::new(format!("{mark} "), tone).with_attributes(attr::BOLD));
        let words = if check.status == ReportCheckStatus::Skipped {
            theme.muted
        } else {
            theme.text
        };
        row.push(Span::new(label, words));
        used += lead + wide;
    }
    if !row.is_empty() {
        frame.row(row, None);
    }
    for check in &report.checks {
        if check.status == ReportCheckStatus::Passed {
            continue;
        }
        let Some(detail) = &check.detail else {
            continue;
        };
        let words = format!("{}: {detail}", check.label);
        let words = Span::new(crate::escapes::spelled_out(&words), theme.muted);
        frame.wrapped("    ", &[words], theme.muted, None);
    }
}

/// How many files changed and by how much, then the first few by name, or
/// all of them once the report is open.
fn file_rows(
    app: &App,
    report: &CompletionReport,
    open: bool,
    toggle: Option<&HitTarget>,
    frame: &mut Frame<'_>,
) {
    let theme = &app.theme;
    let count = report.files.len();
    let sum = |of: fn(&haarness_protocol::ReportFile) -> Option<u64>| {
        report.files.iter().filter_map(of).sum::<u64>()
    };
    let known = report
        .files
        .iter()
        .any(|file| file.additions.is_some() || file.deletions.is_some());
    // A side with no lines is left out.
    let lines = |added: u64, removed: u64| {
        [(added, '+', theme.diff.added), (removed, '−', theme.danger)]
            .into_iter()
            .filter(|(count, ..)| *count > 0)
            .enumerate()
            .map(|(index, (count, sign, tone))| {
                let gap = if index == 0 { "  " } else { " " };
                Span::new(format!("{gap}{sign}{count}"), tone)
            })
            .collect::<Vec<_>>()
    };
    frame.row(Vec::new(), None);
    let words = app
        .language
        .count(count as u64, "{count} file", "{count} files");
    let mut row = vec![Span::new(format!("  {words}"), theme.muted)];
    if known {
        row.extend(lines(
            sum(|file| file.additions),
            sum(|file| file.deletions),
        ));
    }
    frame.row(row, toggle.cloned());
    let named = if open || count <= FILE_ROWS {
        count
    } else {
        FILE_ROWS - 1
    };
    for file in &report.files[..named] {
        let stat = (count > 1 && (file.additions.is_some() || file.deletions.is_some()))
            .then(|| lines(file.additions.unwrap_or(0), file.deletions.unwrap_or(0)));
        let wide: usize = stat.iter().flatten().map(Span::width).sum();
        let path = crate::escapes::spelled_out(&file.path);
        // A path's end says more than its start.
        let path = tail(&path, frame.inner.saturating_sub(4 + wide));
        let mut row = vec![Span::new(format!("    {path}"), theme.text)];
        row.extend(stat.into_iter().flatten());
        frame.row(row, None);
    }
    if named < count {
        let more = app
            .language
            .format("+{count} more", &[("count", &(count - named).to_string())]);
        let row = vec![Span::new(format!("    … {more}"), theme.muted)];
        frame.row(row, toggle.cloned());
    }
}

/// The last `room` cells of `path`, after an ellipsis when some are left out.
fn tail(path: &str, room: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation as _;
    if path.width() <= room {
        return path.to_owned();
    }
    let mut used = 1;
    let mut from = path.len();
    for (at, grapheme) in path.grapheme_indices(true).rev() {
        used += grapheme.width();
        if used > room {
            break;
        }
        from = at;
    }
    format!("…{}", &path[from..])
}
