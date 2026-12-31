use super::{tests::fixture, *};
use haarness_core::{MemoryProvider as _, MemoryQuery, ProvidedMemory};
use haarness_protocol::ThreadId;
use std::time::Instant;

/// `body` installed as `notes` and chosen for memory.
fn chosen(body: &str, timeout_ms: u64) -> (tempfile::TempDir, Config) {
    let (root, mut config) = fixture(body);
    config.timeout_ms = 60_000;
    config.entries[0].name = Some("notes".into());
    config.memory = MemoryConfig {
        providers: vec!["notes".into()],
        timeout_ms,
        ..MemoryConfig::default()
    };
    (root, config)
}

fn asking(text: &str) -> MemoryQuery {
    MemoryQuery::new(ThreadId::new(), text)
}

/// Ask until `ready` likes the answer: a busy computer may take longer to
/// start the process than one turn waits.
async fn until(
    memory: &ExtensionMemory,
    query: &MemoryQuery,
    ready: impl Fn(&ProvidedMemory) -> bool,
) -> ProvidedMemory {
    let begun = Instant::now();
    loop {
        let provided = memory.for_turn(query).await;
        if ready(&provided) {
            return provided;
        }
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "last: {provided:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

const NOTES: &str = r"
let asked = 0;
export default (ctx) => ({
  apiVersion: 1, name: 'notes',
  memory: {
    prompt: () => `${ctx.options.greeting}: 2 notes\u0007`,
    recall: ({query, threadId}) => {
      if (query === 'throw') throw new Error('no such note');
      if (query === 'long') return 'é'.repeat(20000);
      return query === 'nothing' ? undefined : `${++asked} ${query} ${threadId.length}`;
    },
  },
});
";

#[tokio::test]
async fn a_chosen_extension_gives_its_index_and_what_it_recalls() {
    let (root, config) = chosen(NOTES, 30_000);
    let memory = ExtensionMemory::new(&config, root.path()).unwrap();
    assert_eq!(memory.names(), ["notes"]);
    let first = memory.for_turn(&asking("deploy steps")).await;
    assert_eq!(
        first.index, "notes:\nhello: 2 notes",
        "no control character"
    );
    assert_eq!(first.recalled, "notes:\n1 deploy steps 36");
    // Nothing to say, or nothing asked: the index alone.
    for text in ["nothing", ""] {
        let provided = memory.for_turn(&asking(text)).await;
        assert_eq!(
            (provided.index, provided.recalled),
            (first.index.clone(), String::new())
        );
    }
    // An error is the extension's own: the index stands and it goes on.
    let thrown = memory.for_turn(&asking("throw")).await;
    assert_eq!(
        (thrown.index, thrown.recalled),
        (first.index, String::new())
    );
    let next = memory.for_turn(&asking("again")).await;
    assert_eq!(next.recalled, "notes:\n2 again 36", "the same process");
    // An answer is cut at a character, and says so.
    let long = memory.for_turn(&asking("long")).await.recalled;
    assert!(long.len() <= config.memory.max_bytes + "notes:\n".len());
    assert!(long.contains("éé") && long.ends_with("may add.]"), "{long}");
}

#[tokio::test]
async fn a_memory_that_hangs_costs_a_turn_its_wait_and_nothing_more() {
    let (root, config) = chosen(
        r"
export default () => ({
  apiVersion: 1, name: 'notes',
  tools: { ping: { description: 'Ping', parameters: {type:'object'}, execute: () => 'pong' } },
  memory: {
    prompt: () => 'an index',
    recall: ({query}) => query === 'hang' ? new Promise(() => {}) : 'found',
  },
});
",
        1_500,
    );
    // Its tools run in a process of their own.
    let extensions = Extensions::load(&config, root.path()).await.unwrap();
    assert_eq!(extensions.with_memory(), ["notes"]);
    let tools = extensions
        .wrap_tools(Arc::new(haarness_core::EmptyToolRegistry))
        .await
        .unwrap();
    let memory = ExtensionMemory::new(&config, root.path()).unwrap();
    until(&memory, &asking("ready"), |provided| {
        !provided.recalled.is_empty()
    })
    .await;
    let begun = Instant::now();
    let hung = memory.for_turn(&asking("hang")).await;
    assert_eq!(hung.recalled, "");
    assert_eq!(hung.index, "notes:\nan index", "what it said last stands");
    assert!(
        begun.elapsed() < Duration::from_secs(10),
        "{:?}",
        begun.elapsed()
    );
    // Left alone for a while: the next turns do not wait for it again.
    let begun = Instant::now();
    let resting = memory.for_turn(&asking("ready")).await;
    assert_eq!(
        (resting.index, resting.recalled),
        (hung.index, String::new())
    );
    assert!(
        begun.elapsed() < Duration::from_millis(1_400),
        "{:?}",
        begun.elapsed()
    );
    let context = super::tests::context(root.path());
    let pong = tools.get("ext__notes__ping").unwrap();
    assert_eq!(pong.execute(json!({}), context).await.unwrap().text, "pong");
}

#[tokio::test]
async fn a_slow_start_is_not_waited_for_and_not_given_up() {
    let (root, config) = chosen(
        r"
await new Promise((resolve) => setTimeout(resolve, 2500));
export default { apiVersion: 1, name: 'notes', memory: { recall: () => 'found' } };
",
        200,
    );
    let memory = ExtensionMemory::new(&config, root.path()).unwrap();
    let begun = Instant::now();
    let early = memory.for_turn(&asking("one")).await;
    assert_eq!(early, ProvidedMemory::default());
    assert!(
        begun.elapsed() < Duration::from_secs(2),
        "{:?}",
        begun.elapsed()
    );
    let later = until(&memory, &asking("two"), |provided| {
        !provided.recalled.is_empty()
    })
    .await;
    assert_eq!(later.recalled, "notes:\nfound");
}

#[tokio::test]
async fn a_turn_stopped_while_it_waits_leaves_the_memory_working() {
    let (root, config) = chosen(
        r"
let calls = 0;
export default { apiVersion: 1, name: 'notes', memory: { recall: async ({query}) => {
  calls += 1;
  if (query === 'slow') await new Promise((resolve) => setTimeout(resolve, 400));
  return `${calls} ${query}`;
} } };
",
        30_000,
    );
    let memory = ExtensionMemory::new(&config, root.path()).unwrap();
    memory.for_turn(&asking("first")).await;
    let slow = asking("slow");
    tokio::select! {
        _ = memory.for_turn(&slow) => panic!("it was still waiting"),
        () = tokio::time::sleep(Duration::from_millis(100)) => {}
    }
    // The answer nobody waited for is not taken for this one's.
    let next = memory.for_turn(&asking("next")).await;
    assert_eq!(next.recalled, "notes:\n3 next");
}

#[tokio::test]
async fn only_an_installed_extension_that_is_on_and_chosen_is_asked() {
    let (root, config) = chosen(NOTES, 1_000);
    let with = |change: fn(&mut Config)| {
        let mut config = config.clone();
        change(&mut config);
        ExtensionMemory::new(&config, root.path())
    };
    assert!(with(|_| {}).is_some());
    assert!(with(|config| config.memory.providers.clear()).is_none());
    assert!(with(|config| config.enabled = false).is_none());
    assert!(with(|config| config.entries[0].enabled = false).is_none());
    assert!(with(|config| config.memory.providers = vec!["other".into()]).is_none());
    // An unset section is not written into files that never had one.
    let text = serde_json::to_string(&Config::default()).unwrap();
    assert!(!text.contains("\"memory\""), "{text}");
    let read: Config = serde_json::from_str(r#"{"memory":{"providers":["notes"]}}"#).unwrap();
    assert_eq!(read.memory.timeout_ms, 3_000);
}

#[tokio::test]
async fn a_memory_function_the_api_does_not_have_is_refused() {
    let (root, config) = fixture(
        "export default { apiVersion: 1, name: 'notes', memory: { remember: () => 'x' } };",
    );
    let error = Extensions::load(&config, root.path()).await.err().unwrap();
    assert!(
        format!("{error:#}").contains("Unsupported memory function: remember"),
        "{error:#}"
    );
}
