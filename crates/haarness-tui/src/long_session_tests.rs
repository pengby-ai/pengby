//! A session left open for days: what the transcript keeps between frames
//! stays small, a frame draws only what is on screen, and a Stop pressed
//! again and again is sent once.
use super::*;
use crate::state::cache::{KEPT_ITEMS, KEPT_OUTPUT_BYTES, KEPT_ROWS};
use crate::view::transcript::{lay_out, transcript_lines};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// `rounds` requests, each answered with a reply, a shell command and its
/// output, an edit with its diff, and a `batch` with its two outcomes.
fn long_work(thread: &Thread, rounds: usize) -> Vec<Item> {
    let mut items = Vec::with_capacity(rounds * 8);
    for round in 0..rounds {
        let turn = TurnId::new();
        let mut push = |data| {
            let sequence = u64::try_from(items.len()).unwrap() + 1;
            items.push(message_item_for_turn(sequence, thread, turn, data));
        };
        push(ItemData::UserMessage {
            text: format!("request {round}"),
            attachments: Vec::new(),
            queued: false,
            synthetic: false,
            command_line: None,
            hook: None,
        });
        for (name, arguments, output, metadata) in [
            (
                "bash",
                serde_json::json!({"command": format!("make step-{round}")}),
                (0..12).fold(String::new(), |text, row| {
                    text + &format!("\u{1b}[32mstep {round} row {row}\u{1b}[0m\n")
                }),
                serde_json::Value::Null,
            ),
            (
                "edit",
                serde_json::json!({"path": format!("src/part_{round}.rs")}),
                "Edited".to_owned(),
                serde_json::json!({"diffs": [{
                    "file": format!("src/part_{round}.rs"),
                    "status": "modified",
                    "additions": 2,
                    "deletions": 1,
                    "before": format!("fn part() {{\n    old({round});\n}}\n"),
                    "after": format!("fn part() {{\n    new({round});\n    more();\n}}\n"),
                }]}),
            ),
            (
                "batch",
                serde_json::json!({"tool_calls": [
                    {"tool": "read", "parameters": {"path": "a.rs"}},
                    {"tool": "read", "parameters": {"path": "b.rs"}},
                ]}),
                "two files read".to_owned(),
                serde_json::json!({"results": [{"tool": "read"}, {"tool": "read"}]}),
            ),
        ] {
            let call_id = format!("{name}-{round}");
            push(ItemData::ToolCall {
                call_id: call_id.clone(),
                name: name.into(),
                arguments,
                provider_metadata: serde_json::Value::Null,
            });
            push(ItemData::ToolResult {
                call_id,
                name: name.into(),
                output,
                is_error: false,
                metadata,
            });
        }
        push(ItemData::AssistantMessage {
            text: format!(
                "Reply {round}: `src/part_{round}.rs` now calls **new**.\n\n\
                 - first point of round {round}\n- second point, long enough that it wraps \
                 onto another row when the terminal is a narrow one\n"
            ),
            note: false,
        });
    }
    items
}

fn assert_bounded(app: &App) {
    let renders = app.render_cache.borrow();
    assert!(renders.len() <= KEPT_ITEMS, "renders: {}", renders.len());
    assert!(renders.held() <= KEPT_ROWS, "rows: {}", renders.held());
    let outputs = app.shown_outputs.borrow();
    assert!(outputs.len() <= KEPT_ITEMS, "outputs: {}", outputs.len());
    assert!(
        outputs.held() <= KEPT_OUTPUT_BYTES,
        "output bytes: {}",
        outputs.held()
    );
    let (stats, batches) = (app.diff_stats.borrow(), app.batch_results.borrow());
    assert!(stats.len() <= KEPT_ITEMS, "diff stats: {}", stats.len());
    assert!(batches.len() <= KEPT_ITEMS, "batches: {}", batches.len());
}

fn kept(app: &App) -> [usize; 4] {
    [
        app.render_cache.borrow().len(),
        app.diff_stats.borrow().len(),
        app.batch_results.borrow().len(),
        app.shown_outputs.borrow().len(),
    ]
}

/// Eight thousand items, the first read of which goes past every limit, and
/// then a scroll from one end to the other.
#[test]
fn what_a_long_chat_keeps_between_frames_is_bounded() {
    let thread = fixture_thread();
    let items = long_work(&thread, 1000);
    let count = items.len();
    assert_eq!(count, 8000);
    let mut app = App::new(thread.clone(), vec![thread], items, vec![], vec![]);
    app.tool_details = true;
    let size = (120, 48);
    let _ = app.lines(size);
    assert_bounded(&app);
    let used = kept(&app);
    assert!(
        used.iter().all(|kept| *kept > KEPT_ITEMS / 2),
        "every cache was filled past its limit: {used:?}"
    );
    let end = app.max_viewport_offset.get();
    assert!(end > count, "a transcript of many rows: {end}");
    for step in 0..=80 {
        app.viewport_offset = end * step / 80;
        let _ = app.lines(size);
        assert_bounded(&app);
    }
    assert!(
        app.block_heights.borrow().len() <= count,
        "one height for each item"
    );
}

/// A frame draws the blocks it shows and no others: neither the live end of
/// a running turn nor a scroll has the rest of the chat drawn again.
#[test]
fn a_frame_draws_only_the_blocks_on_screen() {
    let thread = fixture_thread();
    let mut app = App::new(
        thread.clone(),
        vec![thread.clone()],
        long_work(&thread, 300),
        vec![],
        vec![],
    );
    let size = (120, 48);
    let first = app.lines(size);
    let screen = usize::try_from(size.1).unwrap();
    app.drop_renders();
    assert_eq!(app.lines(size), first, "the same frame, drawn anew");
    let on_screen = kept(&app);
    assert!(
        on_screen.iter().all(|kept| *kept <= screen),
        "only what the screen shows: {on_screen:?}"
    );
    // The reply being written grows; everything above it is left alone.
    app.drop_renders();
    for _ in 0..20 {
        app.preview.push_str("another word ");
        let _ = app.lines(size);
    }
    let writing = kept(&app);
    assert!(
        writing.iter().all(|kept| *kept <= screen),
        "a growing reply draws nothing off screen: {writing:?}"
    );
    // So does an item landing at the end.
    app.drop_renders();
    app.preview.clear();
    app.items.push(message_item(
        9_999,
        &thread,
        ItemData::AssistantMessage {
            text: "landed".into(),
            note: false,
        },
    ));
    let landed: String = app.lines(size).iter().map(line_text).collect();
    assert!(landed.contains("landed"));
    assert!(kept(&app).iter().all(|kept| *kept <= screen));
    // Page after page, the frame reads as it does in one drawing of it all.
    app.scroll(200);
    app.drop_renders();
    let _ = app.lines(size);
    assert!(kept(&app).iter().all(|kept| *kept <= screen));
}

/// Any window of the transcript is the same rows, colours and click targets
/// as that part of the whole transcript drawn at once.
#[test]
fn a_window_reads_as_that_part_of_the_whole_transcript() {
    let thread = fixture_thread();
    let mut items = long_work(&thread, 12);
    items.push(message_item(
        1_000,
        &thread,
        ItemData::Error {
            message: "the provider closed the connection".into(),
            retryable: true,
            turn_left_out: false,
            reset_at: None,
        },
    ));
    let opened = items[2].id;
    let mut app = App::new(thread.clone(), vec![thread], items, vec![], vec![]);
    app.expanded.insert(opened);
    app.preview = "and so on".into();
    for (width, details) in [(118, false), (118, true), (60, true), (34, false)] {
        app.tool_details = details;
        let whole = transcript_lines(&app, width);
        let rows = whole.lines.len();
        assert_eq!(lay_out(&app, width).len(), rows);
        assert_eq!(lay_out(&app, width).messages, whole.messages);
        for height in [1, 7, 40] {
            for start in (0..rows).step_by(5) {
                let range = start..(start + height).min(rows);
                let window = lay_out(&app, width).window(range.clone());
                assert_eq!(window.lines, whole.lines[range.clone()], "{range:?}");
                let tags: Vec<_> = whole
                    .tags
                    .iter()
                    .filter(|(row, _)| range.contains(row))
                    .map(|(row, tag)| (row - start, tag.clone()))
                    .collect();
                assert_eq!(window.tags, tags, "{width} {range:?}");
                let ranged: Vec<_> = whole
                    .ranged
                    .iter()
                    .filter(|(row, ..)| range.contains(row))
                    .map(|(row, from, to, tag)| (row - start, *from, *to, tag.clone()))
                    .collect();
                assert_eq!(window.ranged, ranged, "{width} {range:?}");
            }
        }
    }
}

/// Opening something above the screen, or a result landing for a call there,
/// moves the rows below by exactly what it adds: a height once measured is
/// measured again when what it depends on changes.
#[test]
fn a_block_that_changes_off_screen_is_measured_again() {
    let thread = fixture_thread();
    let items = long_work(&thread, 60);
    let output = items[2].id;
    let mut app = App::new(thread.clone(), vec![thread], items, vec![], vec![]);
    let size = (120, 40);
    let _ = app.lines(size);
    let rows = |app: &App| lay_out(app, 80).len();
    let closed = rows(&app);
    app.expanded.insert(output);
    let open = rows(&app);
    assert!(open > closed, "{open} rows opened, {closed} closed");
    // The same as measuring everything afresh.
    app.invalidate_renders();
    assert_eq!(rows(&app), open);
    app.expanded.remove(&output);
    assert_eq!(rows(&app), closed);
    if let ItemData::ToolResult { output, .. } = &mut app.items[2].data {
        output.push_str(&"one more row\n".repeat(30));
    }
    app.tool_details = true;
    let longer = rows(&app);
    app.invalidate_renders();
    assert_eq!(rows(&app), longer);
}

/// A server that has a chat of `rounds` rounds for every chat id asked for.
async fn chats_server(threads: &[Thread], rounds: usize) -> crate::api::ApiClient {
    let items: Arc<Vec<(String, String)>> = Arc::new(
        threads
            .iter()
            .map(|thread| {
                (
                    format!("/v1/threads/{}/items", thread.id),
                    serde_json::to_string(&long_work(thread, rounds)).unwrap(),
                )
            })
            .collect(),
    );
    let (client, _) = background_tests::recording_server(move |line, _| {
        match items.iter().find(|(path, _)| line.contains(path.as_str())) {
            Some((_, body)) => ("200 OK", body.clone()),
            None if line.contains("/input-queue") => ("404 Not Found", "{}".into()),
            None => ("200 OK", "[]".into()),
        }
    })
    .await;
    client
}

/// Going from chat to chat keeps nothing of the one left behind, and coming
/// back shows it as it was.
#[tokio::test]
async fn switching_chats_keeps_nothing_of_the_one_left() {
    let chats: Vec<Thread> = (0..4).map(|_| fixture_thread()).collect();
    let client = chats_server(&chats, 120).await;
    let mut app = App::new(chats[0].clone(), chats.clone(), vec![], vec![], vec![]);
    let size = (120, 48);
    let mut seen: std::collections::HashMap<ThreadId, String> = std::collections::HashMap::new();
    for round in 0..3 {
        // The first chat is open already, so its turn comes last.
        for chat in chats.iter().skip(1).chain(chats.first()) {
            app.switch_thread(chat.clone(), &client).await.unwrap();
            assert_eq!(app.items.len(), 960);
            assert_eq!(kept(&app), [0; 4], "nothing of the chat before");
            let _ = app.lines(size);
            assert_bounded(&app);
            app.sidebar_open = false;
            let text: String = app
                .lines(size)
                .iter()
                .take(30)
                .map(|line| line_text(line) + "\n")
                .collect();
            if round == 0 {
                seen.insert(chat.id, text);
            } else {
                assert_eq!(seen[&chat.id], text);
            }
        }
    }
    assert!(app.block_heights.borrow().len() <= 960 * 4 + 8192);
}

/// A server that takes a Stop and answers it only once told to, counting
/// what each chat was sent.
struct SlowStops {
    client: crate::api::ApiClient,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
    answered: Arc<AtomicUsize>,
    answer: tokio::sync::watch::Sender<bool>,
}

impl SlowStops {
    async fn start() -> Self {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let answered = Arc::new(AtomicUsize::new(0));
        let (answer, waits) = tokio::sync::watch::channel(false);
        let (log, done) = (requests.clone(), answered.clone());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (log, done, mut waits) = (log.clone(), done.clone(), waits.clone());
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut chunk = [0_u8; 1024];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        match socket.read(&mut chunk).await {
                            Ok(read) if read > 0 => request.extend_from_slice(&chunk[..read]),
                            _ => return,
                        }
                    }
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let line = text.lines().next().unwrap_or_default().to_owned();
                    let stop = line.contains("/interrupt");
                    log.lock().unwrap().push(line);
                    if stop {
                        let _ = waits.wait_for(|answer| *answer).await;
                    }
                    let _ = socket
                        .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]")
                        .await;
                    if stop {
                        done.fetch_add(1, Ordering::SeqCst);
                    }
                });
            }
        });
        Self {
            client: crate::api::ApiClient::new(&format!("http://{address}"), "test-token").unwrap(),
            requests,
            answered,
            answer,
        }
    }

    fn stops(&self, chat: &Thread) -> usize {
        let path = format!("/v1/threads/{}/interrupt", chat.id);
        let requests = self.requests.lock().unwrap();
        requests.iter().filter(|line| line.contains(&path)).count()
    }

    /// Wait until `chat` was sent `count` stops, then a little longer for one
    /// too many.
    async fn expect(&self, chat: &Thread, count: usize) {
        for _ in 0..500 {
            if self.stops(chat) >= count {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        assert_eq!(self.stops(chat), count);
    }
}

async fn press(app: &mut App, client: &crate::api::ApiClient, key: KeyEvent, times: usize) {
    for _ in 0..times {
        crate::input::handle_key(app, key, client).await.unwrap();
    }
}

#[tokio::test]
async fn a_stop_pressed_again_while_it_travels_is_sent_once_for_each_chat() {
    let server = SlowStops::start().await;
    let (first, second) = (fixture_thread(), fixture_thread());
    let mut app = App::new(
        first.clone(),
        vec![first.clone(), second.clone()],
        vec![],
        vec![],
        vec![],
    );
    let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    app.active_turn = Some(TurnId::new());
    press(&mut app, &server.client, escape, 8).await;
    press(&mut app, &server.client, interrupt, 6).await;
    app.execute_command("/stop", &server.client).await.unwrap();
    assert_eq!(app.notice, "Stopping task…");
    assert_eq!(app.phase.as_ref().unwrap().state, "stopping");
    server.expect(&first, 1).await;

    // Another chat stops at once, whatever the first is waiting for.
    app.switch_thread(second.clone(), &server.client)
        .await
        .unwrap();
    app.active_turn = Some(TurnId::new());
    press(&mut app, &server.client, escape, 6).await;
    server.expect(&second, 1).await;
    assert_eq!(server.stops(&first), 1);
    assert_eq!(app.stops.in_flight(), 2);

    // The server answers: Stop means a new one again.
    server.answer.send(true).unwrap();
    for _ in 0..500 {
        if app.stops.in_flight() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(app.stops.in_flight(), 0);
    assert_eq!(server.answered.load(Ordering::SeqCst), 2);
    press(&mut app, &server.client, escape, 2).await;
    server.expect(&second, 2).await;
}

#[tokio::test]
async fn the_end_of_a_turn_frees_its_chats_stop() {
    let server = SlowStops::start().await;
    let chat = fixture_thread();
    let mut app = App::new(chat.clone(), vec![chat.clone()], vec![], vec![], vec![]);
    let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    app.active_turn = Some(TurnId::new());
    press(&mut app, &server.client, escape, 4).await;
    server.expect(&chat, 1).await;
    assert_eq!(app.stops.in_flight(), 1);
    app.reduce(
        fixture_event("turn.finished", chat.id, chat.id, serde_json::json!({})),
        &server.client,
    )
    .await
    .unwrap();
    assert_eq!(app.stops.in_flight(), 0);
    // The next turn is stopped at once, the old request still unanswered.
    app.active_turn = Some(TurnId::new());
    press(&mut app, &server.client, escape, 4).await;
    server.expect(&chat, 2).await;
}

#[tokio::test]
async fn a_stop_the_server_refuses_can_be_pressed_again_at_once() {
    let chat = fixture_thread();
    let (client, seen) =
        background_tests::recording_server(|_, _| ("500 Internal Server Error", "{}".into())).await;
    let mut app = App::new(chat.clone(), vec![chat], vec![], vec![], vec![]);
    let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    app.active_turn = Some(TurnId::new());
    for sent in 1..=2 {
        press(&mut app, &client, escape, 2).await;
        for _ in 0..500 {
            if background_tests::requested(&seen).len() == sent && app.stops.in_flight() == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(background_tests::requested(&seen).len(), sent);
        assert_eq!(app.stops.in_flight(), 0);
    }
}
