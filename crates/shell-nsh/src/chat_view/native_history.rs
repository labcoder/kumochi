use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::AtomicU32;

use kumochi_brain::store::Store;
use nsh_core::element::{computed, set_tokens};
use nsh_platform_windows::{AppOptions, AppView, CacheOptions};

use super::*;
use kumochi_protocol::message::DraftId;

struct HistoryProgress<T> {
    last: Option<(T, Instant)>,
}

impl<T: PartialEq> HistoryProgress<T> {
    fn stalled(&mut self, sample: T, now: Instant) -> bool {
        if let Some((old, changed)) = &self.last
            && *old == sample
        {
            return now.duration_since(*changed) >= Duration::from_secs(10);
        }
        self.last = Some((sample, now));
        false
    }
}

const MIXED_EVENTS: u64 = 10_004;
const HISTORY_CARD: DraftId = DraftId(7);

fn mixed_message(id: u64) -> bool {
    !matches!(id, 2_503 | 2_504 | 2_524 | 7_525)
}

fn mixed_store() -> (crate::scratch::Scratch, kumochi_brain::store::Store) {
    let dir = crate::scratch::dir("osc-1296");
    let mut store =
        kumochi_brain::store::Store::open(&dir.join("store.db")).expect("scratch store");
    store.seed_c7_for_tests(MAIN).expect("seed scratch history");
    (dir, store)
}

fn store_page(store: &kumochi_brain::store::Store, request: u32, page: PageOf) -> DataToShell {
    use kumochi_protocol::frame::{self, Pipe};

    let request = DataToBrain::PageRequest { request, page };
    let bytes = frame::encode(&request, Pipe::Data).expect("encode page request");
    let Some(DataToBrain::PageRequest { request, page }) =
        frame::read(&mut bytes.as_slice(), Pipe::Data).expect("decode page request")
    else {
        panic!("page request");
    };
    let response = store
        .page_for_tests(request, page)
        .expect("read stored page");
    let bytes = frame::encode(&response, Pipe::Data).expect("encode stored page");
    frame::read(&mut bytes.as_slice(), Pipe::Data)
        .expect("decode stored page")
        .expect("stored page frame")
}

fn receive_dismissed_issue(threads: &mut Threads, request: u32, draft: DraftId) {
    use kumochi_protocol::message::{
        ActionState, ContentHash, IssueBody, IssueCard, IssueCardsStatus, IssueTitle, StateVersion,
    };
    threads.receive(
        DataToShell::IssueCardRead {
            request,
            card: IssueCard {
                draft,
                thread: MAIN,
                repo: None,
                account: None,
                title: IssueTitle::new("Saved card").expect("fixture title"),
                body: IssueBody::new("Fixture details").expect("fixture body"),
                hash: ContentHash([7; 32]),
                approval: None,
                version: StateVersion(2),
                state: ActionState::Discarded { maybe_filed: false },
            },
        },
        1,
    );
    threads.receive(
        DataToShell::IssueCardsDone {
            request,
            status: IssueCardsStatus::Complete,
        },
        1,
    );
}

thread_local! {
    static LIST: RefCell<Option<Arc<AtomicU32>>> = const { RefCell::new(None) };
}

pub(in crate::platform::chat_view) fn observe_list(element: ElementRef) {
    LIST.with_borrow(|node| {
        if let (Some(node), Some(id)) = (node, element.node()) {
            node.store(id, Ordering::Release);
        }
    });
}

#[derive(Clone, Copy)]
enum Pulse {
    Step,
    BeginNewer,
}

struct Config {
    history: PathBuf,
    pulse: Receiver<Pulse>,
    ends: Sender<usize>,
    list: Arc<AtomicU32>,
    trace: Arc<Mutex<HistoryState>>,
}

#[derive(Clone, Copy, PartialEq)]
struct HistoryState {
    first: Option<u64>,
    last: Option<u64>,
    reading: Reading,
    edge: HistoryEdge,
    pending: bool,
}

impl HistoryState {
    const START: Self = Self {
        first: None,
        last: None,
        reading: Reading::Following,
        edge: HistoryEdge::Inside,
        pending: false,
    };

    fn sample(chat: &Chat, reading: Reading, edge: HistoryEdge) -> Self {
        chat.read(|threads, _, _| Self {
            first: threads.events.first().map(|event| event.id.0),
            last: threads.events.last().map(|event| event.id.0),
            reading,
            edge,
            pending: threads.reading(),
        })
    }
}

type ScrollY = (f32, f32, f32);

struct HistoryWatch {
    trace: Arc<Mutex<HistoryState>>,
    progress: HistoryProgress<(&'static str, HistoryState, Option<ScrollY>)>,
    tick: u64,
    stalled: bool,
}

impl HistoryWatch {
    fn check(&mut self, direction: &'static str, offset: Option<ScrollY>) -> bool {
        let snapshot = *self.trace.lock().expect("C7 history state");
        let HistoryState {
            first,
            last,
            reading,
            edge,
            pending,
        } = snapshot;
        self.stalled = self
            .progress
            .stalled((direction, snapshot, offset), Instant::now());
        let status = if self.stalled { "STALLED" } else { "PROGRESS" };
        let tick = self.tick;
        let (raw_y, list_y, list_end) = offset.map_or((None, None, None), |(raw, y, end)| {
            (Some(raw), Some(y), Some(end))
        });
        writeln!(
            std::io::stderr().lock(),
            "HISTORY {status} direction={direction} tick={tick} first_reversed={first:?} last_reversed={last:?} reading={reading:?} edge={edge:?} raw_y={raw_y:?} list_y={list_y:?} list_end={list_end:?} page_pending={pending}"
        )
        .expect("C7 progress receipt");
        !self.stalled
    }
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

struct Sweep {
    store: Store,
    newer: bool,
    seen: Vec<bool>,
}

impl Sweep {
    fn new(path: &std::path::Path) -> Self {
        Self {
            store: Store::open_existing(path).expect("open C7 scratch for paging"),
            newer: false,
            seen: vec![false; usize::try_from(MIXED_EVENTS + 1).expect("small workload")],
        }
    }

    fn begin_newer(&mut self, chat: &Chat) {
        self.newer = true;
        self.seen.fill(false);
        chat.read(|threads, _, _| {
            for row in &threads.events {
                self.seen[usize::try_from(row.id.0).expect("fixture event")] = true;
            }
        });
    }

    fn page(&mut self, chat: &Chat) -> (bool, Option<usize>) {
        let (mut changed, mut complete) = (false, false);
        chat.fixture_update(|threads, _| {
            for request in threads.requests() {
                changed = true;
                match request {
                    DataToBrain::PageRequest { request, page } => {
                        let boundary = if self.newer {
                            matches!(page, PageOf::EventsAfter { .. })
                        } else {
                            matches!(
                                page,
                                PageOf::Events {
                                    before: Some(_),
                                    ..
                                }
                            )
                        };
                        let reply = store_page(&self.store, request, page);
                        if let DataToShell::Page { events, next, .. } = &reply {
                            for row in events {
                                self.seen[usize::try_from(row.id.0).expect("fixture event")] = true;
                            }
                            complete |= boundary && next.is_none();
                        }
                        threads.receive(reply, 1);
                    }
                    DataToBrain::IssueCardsRequest { request, drafts } => {
                        assert_eq!(
                            &drafts[..],
                            &[HISTORY_CARD],
                            "only the C7 saved card is requested"
                        );
                        receive_dismissed_issue(threads, request, HISTORY_CARD);
                    }
                    _ => panic!("unexpected C7 history request"),
                }
            }
        });
        let total = complete.then(|| {
            assert!(
                self.seen[1..].iter().all(|seen| *seen),
                "a stored C7 event was skipped"
            );
            assert!(!self.seen[0], "fixture IDs start at one");
            self.seen
                .iter()
                .enumerate()
                .skip(1)
                .filter(|&(id, seen)| {
                    *seen && mixed_message(u64::try_from(id).expect("fixture ID"))
                })
                .count()
        });
        (changed, total)
    }
}

struct BenchChat;

impl Component for BenchChat {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let config = CONFIG
            .lock()
            .expect("C7 configuration")
            .take()
            .expect("one C7 root");
        set_tokens(crate::ui::theme::tokens().expect("C7 product theme"));
        LIST.replace(Some(Arc::clone(&config.list)));
        let sweep = Sweep::new(&config.history);
        let chat = Chat::default();
        chat.fixture_update(|threads, runs| {
            runs.settings(MAIN);
            threads.connected();
            threads.show_for(Some(MAIN));
        });
        chat.fixture_input(&Input::Enter);
        let conversation = Conversation::new(chat.clone());
        let (inputs, received) = async_channel::unbounded();
        spawn(run(config, chat, conversation, received, sweep));
        let (history, recovery) = content(
            conversation,
            element_ref(),
            || true,
            signal(Some(Visit::new(Host::Panel(1)))),
            move |_, input| inputs.try_send(input).expect("C7 mounted chat input"),
            || panic!("C7 never opens settings"),
            (
                Moves {
                    manage_usage: computed(|| false),
                    pick_model: computed(|| false),
                },
                || false,
            ),
        );
        view().size_full().flex_col().child(history).child(recovery)
    }
}

async fn run(
    config: Config,
    chat: Chat,
    conversation: Conversation,
    input: Receiver<Input>,
    mut history: Sweep,
) {
    let mut edge = HistoryEdge::Inside;
    let observe = |edge| {
        let state = HistoryState::sample(&chat, conversation.reading.get_untracked(), edge);
        *config.trace.lock().expect("C7 history state") = state;
    };
    observe(edge);
    history.page(&chat);
    conversation.changed();
    observe(edge);
    let mut sampled = Instant::now();
    let mut at_end = None;
    while let Ok(pulse) = config.pulse.recv().await {
        if matches!(pulse, Pulse::BeginNewer) {
            history.begin_newer(&chat);
        }
        let (changed, total) = history.page(&chat);
        if changed {
            conversation.changed();
        }
        if let Some(total) = total {
            assert!(at_end.replace(total).is_none(), "duplicate terminal page");
        }
        while let Ok(input) = input.try_recv() {
            if let Input::Scrolled(_, reading, landed_edge, ..) = input {
                edge = landed_edge;
                chat.fixture_input(&input);
                conversation.changed();
                let landed = if history.newer {
                    edge == HistoryEdge::Newer && reading == Reading::Following
                } else {
                    matches!(reading, Reading::At(at) if at.event == EventId(1))
                };
                if landed && let Some(total) = at_end.take() {
                    config.ends.try_send(total).expect("C7 history completion");
                }
            }
        }
        if changed || sampled.elapsed() >= Duration::from_millis(250) {
            observe(edge);
            sampled = Instant::now();
        }
    }
}

fn options(scratch: &crate::scratch::Scratch) -> AppOptions {
    AppOptions {
        title: "Synthetic history diagnostic".into(),
        app_id: "local.kumochi.historydiag".into(),
        size: (480, 240),
        transparent: true,
        skip_taskbar: true,
        fps: true,
        data_dir: Some(scratch.join("nsh")),
        cache: CacheOptions::off(),
        ..AppOptions::default()
    }
}

#[test]
#[ignore = "Windows desktop only: staged executable with --ignored --exact platform::chat_view::tests::native_history::history_edges"]
fn history_edges() {
    let (scratch, store) = mixed_store();
    drop(store);
    let routed = std::env::var("HISTORY_WHEEL_ROUTE").as_deref() == Ok("routed");
    let (step, pulse) = async_channel::bounded(1);
    let (ends, done) = async_channel::bounded(2);
    let list = Arc::new(AtomicU32::new(0));
    let trace = Arc::new(Mutex::new(HistoryState::START));
    assert!(
        CONFIG
            .lock()
            .expect("history configuration")
            .replace(Config {
                history: scratch.join("store.db"),
                pulse,
                ends,
                list: Arc::clone(&list),
                trace: Arc::clone(&trace),
            })
            .is_none()
    );
    let mut watch = HistoryWatch {
        trace,
        progress: HistoryProgress { last: None },
        tick: 0,
        stalled: false,
    };
    let mut finish: Option<(u64, usize)> = None;
    let mut newer = false;
    let mut started = false;
    let mut warm = None;
    AppView::c7_run(
        Root::new::<BenchChat>(|| ()),
        options(&scratch),
        true,
        |app, tick| {
            let node = list.load(Ordering::Acquire);
            let Some(tick) = tick else {
                return watch.check(if newer { "newer" } else { "older" }, app.c7_scroll_y(node));
            };
            watch.tick = tick;
            if node == 0 {
                return true;
            }
            if !started {
                if warm.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(2) {
                    return true;
                }
                started = true;
            }
            if let Ok(units) = done.try_recv() {
                assert!(
                    finish.replace((tick + 8, units)).is_none(),
                    "duplicate C7 completion"
                );
            }
            if let Some((end, units)) = finish {
                if tick < end {
                    return true;
                }
                let row = if newer { "newer" } else { "older" };
                eprintln!("HISTORY END {row} {units}");
                if newer {
                    return false;
                }
                finish = None;
                newer = true;
                step.try_send(Pulse::BeginNewer)
                    .expect("begin the newer C7 sweep");
                return true;
            }
            app.c7_scroll(node, if newer { 110.0 } else { -110.0 }, routed);
            if let Err(error) = step.try_send(Pulse::Step) {
                assert!(
                    error.is_full(),
                    "C7 engine stopped before the case completed"
                );
            }
            true
        },
    );
    assert!(!watch.stalled, "C7 history stalled; see last stderr state");
}
