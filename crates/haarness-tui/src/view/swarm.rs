//! The pane behind `/swarm`: members, tasks and the board.
//!
//! Like the side chat it is a place, so a long board has the whole terminal.
//! On 80 columns the three lie under each other and the board takes what is
//! left; a wide terminal puts the board beside the others.

use chrono::Local;
use haarness_opentui::{Color, Line, Span, attr};
use haarness_protocol::{
    TEAM_USER, TeamMember, TeamMemberStatus, TeamMessage, TeamSnapshot, TeamStatus, TeamTask,
    TeamTaskStatus,
};

use crate::escapes::without_escapes;
use crate::markdown::render_markdown;
use crate::state::App;
use crate::view::frame::HitRegion;
use crate::view::span::{single_line, spinner};
use crate::width::DisplayWidth as _;

/// From here on the board has a column of its own.
const WIDE: usize = 104;
/// The columns of members and tasks beside it.
const SIDE: usize = 46;
/// The fewest rows the board keeps under the others.
const BOARD: usize = 6;
/// The fewest tasks shown above it.
const TASKS: usize = 3;

pub fn frame(app: &App, width: usize, height: usize) -> (Vec<Line>, Vec<HitRegion>) {
    let theme = &app.theme;
    let Some(team) = &app.swarm.team else {
        return (vec![Line::empty(); height], Vec::new());
    };
    let mut lines = vec![
        header(app, team, width),
        Line::plain("─".repeat(width), theme.hairline()),
    ];
    let open = team.team.status.open();
    let mut bottom = vec![Line::empty()];
    if open {
        bottom.extend(super::composer::editor_rows(
            app,
            &app.swarm.composer,
            app.language
                .text("Post to the board, or @mention a teammate…"),
            None,
            true,
            width,
        ));
    }
    bottom.push(super::composer::pulse_rule(
        app,
        width,
        team.counts().working > 0,
    ));
    bottom.push(footer(app, team, width));

    let room = height.saturating_sub(lines.len() + bottom.len());
    if width >= WIDE {
        let board_width = width - SIDE - 3;
        let mut side = members(app, team, SIDE, true);
        side.push(Line::empty());
        let left = room.saturating_sub(side.len());
        side.extend(tasks(app, team, SIDE, left));
        let board = board(app, team, board_width, room);
        for row in 0..room {
            let mut spans = side
                .get(row)
                .map_or_else(Vec::new, |line| line.spans.clone());
            let used: usize = spans.iter().map(|span| span.text.width()).sum();
            spans.push(Span::new(
                " ".repeat((SIDE + 1).saturating_sub(used)),
                theme.muted,
            ));
            spans.push(Span::new("│ ", theme.hairline()));
            if let Some(line) = board.get(row) {
                spans.extend(line.spans.iter().cloned());
            }
            lines.push(Line::new(spans));
        }
    } else {
        lines.extend(members(app, team, width, false));
        lines.push(Line::empty());
        let used = lines.len() - 2;
        // A heading, the tasks, a gap.
        let left = room.saturating_sub(used + BOARD + 1).max(TASKS + 1);
        let shown = tasks(app, team, width, left);
        if !shown.is_empty() {
            lines.extend(shown);
            lines.push(Line::empty());
        }
        let used = lines.len() - 2;
        lines.extend(board(app, team, width, room.saturating_sub(used)));
    }
    lines.truncate(height.saturating_sub(bottom.len()));
    lines.resize_with(height.saturating_sub(bottom.len()), Line::empty);
    lines.extend(bottom);
    (lines, Vec::new())
}

/// The team's name, and how it stands.
fn header(app: &App, team: &TeamSnapshot, width: usize) -> Line {
    let theme = &app.theme;
    let status = app
        .swarm_hint()
        .map(|hint| {
            hint.split_once(' ')
                .map_or(String::new(), |(_, rest)| rest.to_owned())
        })
        .unwrap_or_else(|| {
            app.language
                .text(match team.team.status {
                    TeamStatus::Completed => "completed",
                    _ => "stopped",
                })
                .to_owned()
        });
    let room = width.saturating_sub(status.width() + 5);
    let title = single_line(&without_escapes(&team.team.title), room);
    let pad = width.saturating_sub(title.width() + status.width() + 2);
    Line::new(vec![
        Span::new(format!(" {title}"), theme.primary).with_attributes(attr::BOLD),
        Span::new(" ".repeat(pad), theme.muted),
        Span::new(format!("{status} "), theme.muted),
    ])
}

fn footer(app: &App, team: &TeamSnapshot, width: usize) -> Line {
    let theme = &app.theme;
    let language = app.language;
    let picked = app.swarm.picked();
    let armed = picked.filter(|member| app.swarm.armed(&member.name));
    let (text, color) = if let Some(member) = armed {
        let text = if member.leads() {
            language
                .text("ctrl+x again stops the whole team")
                .to_owned()
        } else {
            language.format("ctrl+x again stops {name}", &[("name", &member.name)])
        };
        (text, theme.danger)
    } else if !app.notice.trim().is_empty() {
        (app.notice.clone(), theme.text)
    } else {
        let mut hints = Vec::new();
        if app.swarm.composer.text().trim().is_empty() {
            hints.push(language.text("enter open chat"));
        } else {
            hints.push(language.text("enter post"));
        }
        hints.push(language.text("↑↓ member"));
        if team.team.status.open() {
            hints.push(language.text("tab mention"));
            hints.push(language.text("ctrl+x stop"));
        }
        hints.push(language.text("esc back"));
        (hints.join("  \u{00b7}  "), theme.muted)
    };
    Line::new(vec![
        Span::new("  ", theme.muted),
        Span::new(single_line(&text, width.saturating_sub(3)), color),
    ])
}

fn heading(app: &App, text: &str, detail: &str) -> Line {
    let theme = &app.theme;
    Line::new(vec![
        Span::new(format!("  {}", app.language.text(text)), theme.muted)
            .with_attributes(attr::BOLD),
        Span::new(format!("  {detail}"), theme.muted),
    ])
}

fn member_look(app: &App, status: TeamMemberStatus) -> (char, Color, &'static str) {
    let theme = &app.theme;
    match status {
        TeamMemberStatus::Working => (spinner(app.tick), theme.primary, "working"),
        TeamMemberStatus::Waiting => ('⚠', theme.accent, "waiting"),
        TeamMemberStatus::Done => ('✓', theme.success(), "Done"),
        TeamMemberStatus::Failed => ('✗', theme.danger, "failed"),
        TeamMemberStatus::Stopped => ('⊘', theme.muted, "stopped"),
        TeamMemberStatus::Idle => ('○', theme.muted, "Idle"),
    }
}

/// How the member whose chat is open stands, in a word and its colour.
pub(crate) fn member_state(app: &App) -> Option<(String, Color)> {
    let (_, color, word) = member_look(app, app.swarm_member()?.status);
    Some((app.language.text(word).to_lowercase(), color))
}

/// What a team tool's row says after its name (`step` is that name without
/// `team_`): the member, the task and how it stands, or the message.
pub(crate) fn tool_argument(step: &str, arguments: &serde_json::Value) -> Option<String> {
    let text = |key: &str| {
        arguments
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(crate::escapes::spelled_out)
    };
    let member = |name: String| format!("@{}", name.trim_start_matches('@'));
    match step {
        "create" => text("title"),
        "spawn" => text("name").map(member),
        "post" => text("body").map(|body| body.split_whitespace().collect::<Vec<_>>().join(" ")),
        "task" => {
            let task = text("title").or_else(|| text("id"))?;
            Some(match text("status") {
                Some(status) => format!("{task} · {status}"),
                None => task,
            })
        }
        "stop" => text("member").map(member),
        _ => None,
    }
}

/// `text` in exactly `width` columns.
fn cell(text: &str, width: usize) -> String {
    let text = single_line(text, width);
    let pad = width.saturating_sub(text.width());
    format!("{text}{}", " ".repeat(pad))
}

/// `text` in at most `width` columns, its start cut off: the end of a branch
/// is what tells two apart.
fn tail(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut kept = String::new();
    for character in text.chars().rev() {
        let next = format!("{character}{kept}");
        if next.width() + 1 > width {
            break;
        }
        kept = next;
    }
    format!("…{kept}")
}

/// One row for each member, or two where the pane is narrow and high.
fn members(app: &App, team: &TeamSnapshot, width: usize, tall: bool) -> Vec<Line> {
    let theme = &app.theme;
    let picked = app.swarm.picked().map(|member| member.id);
    let name_width = team
        .members
        .iter()
        .map(|member| member.name.width())
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    for member in &team.members {
        let (glyph, color, word) = member_look(app, member.status);
        let word = app.language.text(word).to_lowercase();
        let here = picked == Some(member.id);
        let name = Span::new(
            cell(&member.name, name_width),
            if here { theme.primary } else { theme.text },
        );
        let mut spans = vec![
            Span::new(if here { "› " } else { "  " }, theme.primary),
            Span::new(format!("{glyph} "), color),
            if here {
                name.with_attributes(attr::BOLD)
            } else {
                name
            },
        ];
        let role = without_escapes(&member.role).into_owned();
        let branch = branch(member);
        if tall {
            spans.push(Span::new(format!("  {word}"), theme.muted));
            lines.push(Line::new(spans));
            let detail = [Some(role), branch]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            for text in detail {
                lines.push(Line::plain(
                    format!("    {}", single_line(&text, width.saturating_sub(4))),
                    theme.muted,
                ));
            }
        } else {
            let status = cell(&word, 10);
            let left = width.saturating_sub(4 + name_width + 2 + status.width() + 1);
            let branch = branch.map(|branch| tail(&branch, left / 2));
            let role_width =
                left.saturating_sub(branch.as_ref().map_or(0, |branch| branch.width() + 2));
            spans.push(Span::new(format!("  {status}"), theme.muted));
            spans.push(Span::new(
                format!(" {}", cell(&role, role_width.saturating_sub(1))),
                theme.text,
            ));
            if let Some(branch) = branch {
                spans.push(Span::new(format!(" {branch}"), theme.muted));
            }
            lines.push(Line::new(spans));
        }
    }
    lines
}

fn branch(member: &TeamMember) -> Option<String> {
    member
        .branch
        .as_deref()
        .map(|branch| without_escapes(branch).into_owned())
}

fn task_look(app: &App, status: TeamTaskStatus) -> (char, Color) {
    let theme = &app.theme;
    match status {
        TeamTaskStatus::Open => ('○', theme.muted),
        TeamTaskStatus::InProgress => ('◐', theme.primary),
        TeamTaskStatus::Review => ('◑', theme.accent),
        TeamTaskStatus::Done => ('✓', theme.success()),
        TeamTaskStatus::Blocked => ('✗', theme.danger),
    }
}

/// The tasks in at most `room` rows: when they do not all fit, those that
/// are done give way.
fn tasks(app: &App, team: &TeamSnapshot, width: usize, room: usize) -> Vec<Line> {
    let theme = &app.theme;
    if team.tasks.is_empty() || room < 2 {
        return Vec::new();
    }
    let counts = team.counts();
    let mut lines = vec![heading(
        app,
        "Tasks",
        &format!("{}/{}", counts.done, counts.tasks),
    )];
    let rows = room - 1;
    let mut shown: Vec<&TeamTask> = team.tasks.iter().collect();
    let mut hidden = 0;
    if shown.len() > rows {
        shown.sort_by_key(|task| task.status == TeamTaskStatus::Done);
        hidden = shown.len() - (rows - 1);
        shown.truncate(rows - 1);
        shown.sort_by_key(|task| team.tasks.iter().position(|known| known.id == task.id));
    }
    for task in shown {
        let (glyph, color) = task_look(app, task.status);
        let owner = task
            .owner
            .as_ref()
            .map_or_else(String::new, |owner| format!("  @{owner}"));
        let done = task.status == TeamTaskStatus::Done;
        lines.push(Line::new(vec![
            Span::new(format!("  {glyph} "), color),
            Span::new(
                single_line(
                    &without_escapes(&task.title),
                    width.saturating_sub(5 + owner.width()),
                ),
                if done { theme.muted } else { theme.text },
            ),
            Span::new(owner, theme.muted),
        ]));
    }
    if hidden > 0 {
        lines.push(Line::plain(
            format!(
                "    {}",
                app.language
                    .format("+{count} more", &[("count", &hidden.to_string())])
            ),
            theme.muted,
        ));
    }
    lines
}

/// The board's newest messages in exactly `room` rows, its heading first.
fn board(app: &App, team: &TeamSnapshot, width: usize, room: usize) -> Vec<Line> {
    if room == 0 {
        return Vec::new();
    }
    let theme = &app.theme;
    let mut body = Vec::new();
    for (index, message) in team.messages.iter().enumerate() {
        if index > 0 {
            body.push(Line::empty());
        }
        body.extend(post(app, message, width));
    }
    if body.is_empty() {
        body.push(Line::plain(
            format!("  {}", app.language.text("Nothing on the board yet")),
            theme.muted,
        ));
    }
    let rows = room - 1;
    let max = body.len().saturating_sub(rows);
    app.swarm.max_scroll.set(max);
    app.swarm.page.set(rows);
    let end = body.len() - app.swarm.scroll.min(max);
    let start = end.saturating_sub(rows);
    let above = if start > 0 { "↑" } else { "" };
    let mut lines = vec![heading(app, "Board", above)];
    lines.extend(body[start..end].iter().cloned());
    lines
}

fn post(app: &App, message: &TeamMessage, width: usize) -> Vec<Line> {
    let theme = &app.theme;
    let (author, color) = if message.author == TEAM_USER {
        (app.language.text("You"), theme.accent)
    } else {
        (message.author.as_str(), theme.text)
    };
    let at = message
        .created_at
        .with_timezone(&Local)
        .format("%H:%M")
        .to_string();
    let mut lines = vec![Line::new(vec![
        Span::new(format!("  {author}"), color).with_attributes(attr::BOLD),
        Span::new(format!("  {at}"), theme.muted),
    ])];
    lines.extend(render_markdown(
        &message.body,
        width.saturating_sub(1),
        theme,
        "  ",
    ));
    lines
}
