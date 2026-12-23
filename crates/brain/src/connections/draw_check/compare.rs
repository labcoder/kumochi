//! `kumochid --draw-check compare [decide] <tool file> <budget> [<account>/<case>[/<tool>],...]`, behind
//! `cargo xtask live draw compare` and `draw decide`: the built-in `draw` tool beside one read from
//! a file, on the eight questions in [`cases`] or the twelve in [`decide`], through the user's own
//! `ChatGPT` connection and Anthropic key.
//! Each answer is one request, counted on disk before it's sent ([`ledger`]) and never retried,
//! played as the product plays a call and scored on what the finished drawing shows ([`seen`]).
//! Nothing is sent without a grant a person wrote beforehand for this machine, Dev profile and
//! tool file.
//! It prints fixed words, counts and error codes only, never the model's text or arguments. The
//! run's folder keeps the finished drawings and any refused call as `drawings.html`; every question
//! and screen in it is made up.

mod cases;
mod decide;
mod ledger;
mod page;
mod seen;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use kumochi_protocol::Secret;
use kumochi_protocol::constants::{CREDENTIAL_SERVICE, DATA_DIR, OBJECT_PREFIX};
use kumochi_protocol::message::{ConnectionKind, ModelChoice, ModelSlug, RunId};
use kumochi_scene::SceneState;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::Notify;
use zeroize::Zeroizing;

use self::cases::{CASES, Case, Given, SAVED, SAVED_ASK, Want};
use self::ledger::{Grant, Ledger, PER_ACCOUNT, Refused, TOTAL, usd};
use self::seen::{Painted, Seen, Stage};
use super::{EFFORT, INSTRUCTIONS, REFUSED, STOPPED, UNBUILT};
use crate::connections::anthropic::error::{Failure as KeyFailure, Kind};
use crate::connections::anthropic::key::AnthropicKey;
use crate::connections::anthropic::sse_map::Capture;
use crate::connections::anthropic::tls::{AnthropicConnect, AnthropicTls};
use crate::connections::anthropic::{KeyOp, messages};
use crate::connections::catalog::DEFAULT_SLUG;
use crate::connections::clock::{Clock as _, SystemClock};
use crate::connections::error::VaultError;
use crate::connections::marks_check::{
    DISPLAY, SCREEN_SIZE, account_refusal, desk_screen, error_screen, outcome, row_screen,
};
use crate::connections::model::budget::Budget;
use crate::connections::model::conn::{Connect, ModelClient, Tls};
use crate::connections::model::error::Failure;
use crate::connections::model::sse::{Progress, SseEvent};
use crate::connections::model::{Lease, ResponsesBody, stream};
use crate::connections::provenance::{Outcome, dev_names, output_path, usable};
use crate::connections::vault::Vault;
use crate::context::{
    Attached, ConnectionTag, Geometry, InputItem, Jpeg, ModelRequest, Origin, Role, Screen,
    ToolSchema,
};
use crate::coordinator::PictureRoutes;
use crate::dispatch::{fit_draw, model_schemas};
use crate::drawing::{CallEnd, Remaining};
use crate::engines::anthropic::{Mapper, encode::admitted_body};
use crate::engines::responses::{Round, body, wipe_images};
use crate::engines::{CallId, DRAW, Finish, Tokens, ToolName, TurnEvent};
use crate::platform::credential::{account_here, admitted_store, native_session_lock_path};
use crate::screen::InkBounds;

/// The key's model.
const KEY_MODEL: &str = "claude-sonnet-5-6";
/// Exit code when no grant covers this run or its count couldn't be read; nothing was sent.
const UNAPPROVED: u8 = 19;
/// How long one answer may take. A slower one stops the run.
const ANSWER_LIMIT: Duration = Duration::from_secs(120);
/// The most output an Anthropic answer may cost, in tokens, thinking included.
const ANSWER_TOKENS: u64 = 4096;
/// Where this check stops reading a `ChatGPT` answer, whose request can carry no output limit:
/// about [`ANSWER_TOKENS`] of drawing JSON at 3.5 bytes each. The provider may still generate and
/// count more, hidden reasoning included.
const ANSWER_BYTES: usize = 14 * 1024;
/// The tool each arm offers: the build's own, then the file's.
const ARMS: [&str; 2] = ["built-in", "file"];
const PAGE: &str = "drawings.html";

/// The account an answer comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    ChatGpt,
    AnthropicKey,
}

impl Route {
    const ALL: [Self; 2] = [Self::ChatGpt, Self::AnthropicKey];

    fn name(self) -> &'static str {
        match self {
            Self::ChatGpt => "chatgpt",
            Self::AnthropicKey => "anthropic-key",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::ChatGpt => 0,
            Self::AnthropicKey => 1,
        }
    }

    fn choice(self) -> Option<ModelChoice> {
        let (connection, model) = match self {
            Self::ChatGpt => (ConnectionKind::ChatGpt, DEFAULT_SLUG),
            Self::AnthropicKey => (ConnectionKind::AnthropicKey, KEY_MODEL),
        };
        Some(ModelChoice {
            model: ModelSlug::new(model).ok()?,
            effort: EFFORT,
            connection,
        })
    }
}

/// A question on an account, and the one tool to ask it with when not both.
type Pick = (Route, &'static Case, Option<usize>);

/// A list of questions and the approval it runs under, counted in a file of its own.
struct Set {
    cases: &'static [Case],
    ledger: &'static str,
    per_account: u32,
    total: u32,
}

const EIGHT: Set = Set {
    cases: &CASES,
    ledger: "draw-compare",
    per_account: PER_ACCOUNT,
    total: TOTAL,
};
const DECIDE: Set = Set {
    cases: &decide::CASES,
    ledger: "draw-decide",
    per_account: decide::PER_ACCOUNT,
    total: decide::IN_ALL,
};

/// What a run was asked for.
struct Ask {
    set: &'static Set,
    tool: PathBuf,
    budget: u32,
    picks: Vec<Pick>,
}

impl Ask {
    fn parse(args: &[OsString]) -> Option<Self> {
        let (set, args) = match args {
            [word, rest @ ..] if word == "decide" => (&DECIDE, rest),
            _ => (&EIGHT, args),
        };
        let (tool, budget, only) = match args {
            [tool, budget] => (tool, budget, None),
            [tool, budget, only] => (tool, budget, Some(only.to_str()?)),
            _ => return None,
        };
        Some(Self {
            set,
            tool: tool.into(),
            budget: budget.to_str()?.parse().ok().filter(|n| *n <= set.total)?,
            picks: picks(only, set.cases)?,
        })
    }
}

/// The questions to ask and where: every one on both accounts, or the `account/case` pairs
/// named, in order, where a pair named twice is asked twice. A pair that ends in `/built-in` or
/// `/file` is asked with that tool only.
fn picks(only: Option<&str>, cases: &'static [Case]) -> Option<Vec<Pick>> {
    let Some(only) = only else {
        return Some(
            cases
                .iter()
                .flat_map(|case| Route::ALL.map(|route| (route, case, None)))
                .collect(),
        );
    };
    only.split(',')
        .map(|pick| {
            let (route, case) = pick.split_once('/')?;
            let (case, only) = match case.split_once('/') {
                Some((case, tool)) => (case, Some(ARMS.iter().position(|arm| *arm == tool)?)),
                None => (case, None),
            };
            Some((
                Route::ALL.into_iter().find(|known| known.name() == route)?,
                cases.iter().find(|known| known.name == case)?,
                only,
            ))
        })
        .collect()
}

/// What the provider is told about `draw`, and nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Told {
    description: String,
    parameters: Map<String, Value>,
}

/// A tool for each account, where the product gives their models different ones.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Each {
    chatgpt: Told,
    #[serde(rename = "anthropic-key")]
    key: Told,
}

/// A tool file: one tool for both accounts, or one for each under its name.
#[derive(Deserialize)]
#[serde(untagged)]
enum ToolFile {
    One(Told),
    Each(Each),
}

/// The two tools compared on `route`, in [`ARMS`] order: the one the product offers its model,
/// and the file's.
fn tools(file: &str, route: Route) -> Option<[ToolSchema; 2]> {
    let file = match (serde_json::from_str(file).ok()?, route) {
        (ToolFile::One(told), _) => told,
        (ToolFile::Each(each), Route::ChatGpt) => each.chatgpt,
        (ToolFile::Each(each), Route::AnthropicKey) => each.key,
    };
    let offered = fit_draw(model_schemas(Origin::Kumo), route.choice().as_ref());
    let built_in = offered.into_iter().find(|tool| tool.name == DRAW)?;
    Some([
        built_in,
        ToolSchema {
            name: DRAW,
            description: file.description.leak(),
            parameters: file.parameters.into(),
        },
    ])
}

enum Body {
    ChatGpt(ResponsesBody),
    Key(messages::MessagesBody),
}

/// Anthropic's published prices for [`KEY_MODEL`], in ten-millionths of a dollar a token: $2 a
/// million tokens of uncached input, $2.50 written to the five-minute cache, $0.10 read from it
/// and $10 of output.
const INPUT: u64 = 20;
const WRITTEN: u64 = 25;
const CACHED: u64 = 1;
const OUTPUT: u64 = 100;

/// What an answer on the key cost, from the counts it reported.
fn cost(tokens: &Tokens) -> u64 {
    u64::from(tokens.input) * INPUT
        + u64::from(tokens.cache_write) * WRITTEN
        + u64::from(tokens.cache_read) * CACHED
        + u64::from(tokens.output) * OUTPUT
}

impl Body {
    /// The most this call can cost. The plan's calls aren't charged. On the key, a token is at
    /// least one byte of the body, so its size bounds the input, priced at the dearest input
    /// rate, and the answer stops at [`ANSWER_TOKENS`].
    fn worst(&self) -> u64 {
        match self {
            Self::ChatGpt(_) => 0,
            Self::Key(body) => u64::try_from(body.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(WRITTEN)
                .saturating_add(ANSWER_TOKENS * OUTPUT),
        }
    }
}

/// One question on one account, with each tool's request in [`ARMS`] order.
struct Pair {
    case: &'static Case,
    route: Route,
    bodies: [Body; ARMS.len()],
    /// The one tool to ask with, when not both.
    only: Option<usize>,
}

impl Pair {
    /// Whether this tool is asked.
    fn asks(&self, arm: usize) -> bool {
        self.only.is_none_or(|only| only == arm)
    }

    /// How many requests this is.
    fn starts(&self) -> u32 {
        if self.only.is_some() { 1 } else { 2 }
    }

    fn label(&self, arm: usize) -> String {
        format!(
            "case={} account={} tool={}",
            self.case.name,
            self.route.name(),
            ARMS[arm]
        )
    }
}

/// Each account's two tools, in [`Route::ALL`] order.
type Offers = [[ToolSchema; ARMS.len()]; Route::ALL.len()];

fn offers(file: &str) -> Option<Offers> {
    Some([
        tools(file, Route::ChatGpt)?,
        tools(file, Route::AnthropicKey)?,
    ])
}

/// Every pick with both tools' requests.
fn prepare(offers: &Offers, picks: &[Pick]) -> Option<Vec<Pair>> {
    picks
        .iter()
        .map(|&(route, case, only)| {
            let tools = &offers[route.index()];
            let body = |tool: &ToolSchema| encode(&request(case, route, tool.clone())?, route);
            Some(Pair {
                case,
                route,
                bodies: [body(&tools[0])?, body(&tools[1])?],
                only,
            })
        })
        .collect()
}

/// The question as the product would send it, with short fixed instructions: the exchange before
/// it, the drawings on screen and the picture that goes with it.
fn request(case: &Case, route: Route, tool: ToolSchema) -> Option<ModelRequest> {
    let message = |role, text: String| InputItem::Message { role, text };
    let mut input = Vec::new();
    if case.given == Given::Saved {
        let call = CallId::new("call_saved").ok()?;
        input.extend([
            message(Role::User, SAVED_ASK.to_owned()),
            InputItem::FunctionCall {
                call: call.clone(),
                name: DRAW.to_owned(),
                arguments: SAVED.to_owned(),
            },
            InputItem::FunctionOutput {
                output: saved_result(call.clone())?,
                call,
            },
            message(Role::Assistant, "Here they are.".to_owned()),
        ]);
    }
    let listed = listed(&starting(case.given).scenes);
    input.push(message(
        Role::User,
        format!("{}\nDrawings on screen: {listed}", case.ask),
    ));
    let mut request = ModelRequest {
        choice: route.choice(),
        instructions: INSTRUCTIONS.to_owned(),
        input,
        tools: vec![tool],
    };
    if let Some((jpeg, ink)) = screen(case.given) {
        let geometry = Geometry {
            display: DISPLAY,
            picture: SCREEN_SIZE,
        };
        let jpeg = Jpeg::sealed(Zeroizing::new(jpeg), SCREEN_SIZE, None);
        request
            .add_screen(&Screen::Picture(jpeg, ink, geometry), true, Attached::Hold)
            .ok()?;
    }
    Some(request)
}

/// The result the product gave the saved drawing's call.
fn saved_result(call: CallId) -> Option<String> {
    let end = CallEnd {
        run: RunId(1),
        call,
        scene: None,
        drawn: vec!["flow".to_owned().try_into().ok()?],
        shortened: Vec::new(),
        anonymous: Vec::new(),
        error: None,
        remaining: Remaining::Steps,
        after_records: false,
        confirmed: true,
        picture: None,
    };
    Some(end.tool_text())
}

/// The scenes as the product's `Drawings on screen` line lists them.
fn listed(scenes: &[SceneState]) -> String {
    let scenes: Vec<String> = scenes
        .iter()
        .map(|scene| {
            let mut objects: Vec<_> = scene.objects().collect();
            objects.sort_unstable_by_key(|&(_, handle, _)| handle);
            let objects: Vec<Value> = objects
                .into_iter()
                .map(|(id, _, kind)| json!([id, kind]))
                .collect();
            format!(
                "{{\"begin\":{},\"objects\":{}}}",
                json!(scene.header()),
                json!(objects)
            )
        })
        .collect();
    format!("[{}]", scenes.join(","))
}

/// The drawings on screen when the question arrives.
fn starting(given: Given) -> Stage {
    let mut stage = Stage::default();
    if given == Given::Saved {
        stage
            .play(SAVED, given)
            .expect("the saved drawing is one this build draws");
    }
    stage
}

/// The generated picture that goes with the question, and where the pointer went on it.
fn screen(given: Given) -> Option<(Vec<u8>, Option<InkBounds>)> {
    match given {
        Given::Nothing | Given::Saved => None,
        Given::Rows => Some((row_screen()?, None)),
        Given::Error => Some((error_screen()?, None)),
        Given::Desk(desk) => desk_screen(desk),
    }
}

fn encode(request: &ModelRequest, route: Route) -> Option<Body> {
    match route {
        Route::ChatGpt => {
            let mut value = body(request).ok()?;
            let built = ResponsesBody::new(&value).ok();
            wipe_images(&mut value);
            Some(Body::ChatGpt(built?))
        }
        // No model list is read here; `KEY_MODEL`'s page documents this effort.
        Route::AnthropicKey => {
            let routes = PictureRoutes::SHIPPED;
            let (built, _) = admitted_body(request, ConnectionTag(1), routes, Some(EFFORT)).ok()?;
            Some(Body::Key(built.capped(ANSWER_TOKENS).ok()?))
        }
    }
}

/// What an answer held. In memory only, and never printed.
#[derive(Default)]
struct Answer {
    text: String,
    /// The calls started as `draw`. A call of any other name draws nothing in the product.
    started: Vec<CallId>,
    draws: Vec<String>,
    tokens: Option<Tokens>,
}

impl Answer {
    fn keep(&mut self, events: Vec<TurnEvent>) {
        for event in events {
            match event {
                TurnEvent::TextDelta(text) => self.text.push_str(&text),
                TurnEvent::ToolCallStarted {
                    call,
                    name: ToolName::Draw,
                } => self.started.push(call),
                TurnEvent::ToolCallReady { call, args } if self.started.contains(&call) => {
                    self.draws.push(args);
                }
                TurnEvent::Usage(usage) => self.tokens = Some(usage.whole),
                _ => {}
            }
        }
    }

    /// Uncached input, cache reads, cache writes and output as reported, or `unknown`.
    fn counts(&self) -> String {
        let count = |of: fn(&Tokens) -> u32| {
            self.tokens
                .as_ref()
                .map_or_else(|| "unknown".to_owned(), |tokens| of(tokens).to_string())
        };
        format!(
            "input={} cached={} written={} output={}",
            count(|tokens| tokens.input),
            count(|tokens| tokens.cache_read),
            count(|tokens| tokens.cache_write),
            count(|tokens| tokens.output)
        )
    }
}

/// How a request ended.
enum End {
    /// Not sent: the run's budget or the approval is spent.
    NotRun,
    /// Not sent, for this reason in fixed words, which the next request would meet too.
    Unsent(&'static str),
    Completed,
    /// The answer reached its output limit or the model refused. The run goes on.
    Cut,
    /// The account, the request or the connection failed, which the next request would too. The
    /// run ends with this exit code, for this reason in fixed words.
    Stopped(u8, String),
}

impl End {
    fn chatgpt(result: Result<(), Failure>) -> Self {
        let exit = match result {
            Ok(()) => return Self::Completed,
            Err(Failure::Incomplete) => return Self::Cut,
            Err(Failure::Provider(error)) if account_refusal(error) => REFUSED,
            Err(_) => STOPPED,
        };
        let [status, code, param, word] = outcome(result);
        Self::Stopped(
            exit,
            format!("{word} status={status} code={code} param={param}"),
        )
    }

    fn key(failure: &KeyFailure) -> Self {
        let KeyFailure::Provider(error) = failure else {
            return match failure {
                KeyFailure::Exhausted | KeyFailure::Refused => Self::Cut,
                other => Self::Stopped(STOPPED, format!("{other:?}").to_lowercase()),
            };
        };
        let exit = match error.kind() {
            Kind::Authentication | Kind::Permission | Kind::RateLimited | Kind::Credit => REFUSED,
            _ => STOPPED,
        };
        Self::Stopped(
            exit,
            format!("refused status={} code={:?}", error.status(), error.kind()),
        )
    }
}

/// The send of a picture this check generated, which no coordinator leases.
struct Generated;

impl Lease for Generated {
    type Write = ();

    fn admit(&self) -> Option<()> {
        Some(())
    }

    fn wrote(&mut self) {}

    fn carries_picture(&self) -> bool {
        true
    }
}

type Bearer = Secret<Zeroizing<String>>;

struct Session<C: Connect, A: AnthropicConnect> {
    ledger: Ledger,
    chatgpt: ModelClient<C>,
    /// The bearer while it outlives a request; this check never renews one.
    bearer: Box<dyn Fn() -> Option<Bearer>>,
    anthropic: ModelClient<A>,
    key: Option<Secret<AnthropicKey>>,
}

impl<C: Connect, A: AnthropicConnect> Session<C, A> {
    /// Counts one start on disk, then sends one request.
    ///
    /// # Errors
    /// The start couldn't be counted, so nothing was sent.
    async fn ask(&mut self, route: Route, body: &Body) -> io::Result<(Answer, End)> {
        let mut answer = Answer::default();
        // The ledger is the count; this only keeps one start from ever sending twice.
        let (once, unlimited) = (Budget::limited(Some(1)), Budget::default());
        let end = match body {
            Body::ChatGpt(body) => {
                let Some(bearer) = (self.bearer)() else {
                    return Ok((answer, End::Unsent("sign-in-stale")));
                };
                if !self.ledger.start(route, 0)? {
                    return Ok((answer, End::NotRun));
                }
                let (mut round, mut read) = (Round::default(), 0);
                let full = Notify::new();
                let sent = stream(
                    &self.chatgpt,
                    body,
                    &bearer,
                    std::future::ready(Some(())),
                    &once,
                    |event: &SseEvent| {
                        read += event.value()["delta"].as_str().map_or(0, str::len);
                        if read > ANSWER_BYTES {
                            full.notify_one();
                        }
                        round.event(event);
                        answer.keep(round.take());
                    },
                );
                let bounded = async {
                    tokio::select! {
                        biased;
                        () = full.notified() => None,
                        result = sent => Some(result),
                    }
                };
                match tokio::time::timeout(ANSWER_LIMIT, bounded).await {
                    Err(_) => End::Stopped(STOPPED, "timeout".to_owned()),
                    Ok(None) => End::Cut,
                    Ok(Some(_)) if read > ANSWER_BYTES => End::Cut,
                    Ok(Some(Ok(()))) => match round.end(Ok(Progress::Completed)) {
                        Some(TurnEvent::Finished(Finish::Completed)) => End::Completed,
                        _ => End::chatgpt(Err(Failure::Protocol)),
                    },
                    Ok(Some(result)) => End::chatgpt(result),
                }
            }
            Body::Key(sent) => {
                let Some(key) = &self.key else {
                    return Ok((answer, End::Unsent("no-key")));
                };
                if !self.ledger.start(route, body.worst())? {
                    return Ok((answer, End::NotRun));
                }
                let mut mapper = Mapper::default();
                let sent = messages::stream(
                    &self.anthropic,
                    sent,
                    key,
                    std::future::ready(Some(Generated)),
                    &once,
                    &unlimited,
                    Capture::Nothing,
                    |event: &SseEvent| {
                        mapper.event(event);
                        answer.keep(mapper.take());
                    },
                );
                match tokio::time::timeout(ANSWER_LIMIT, sent).await {
                    Ok(read) => {
                        let end = match &read {
                            Ok(_) => End::Completed,
                            Err(failure) => End::key(failure),
                        };
                        let finish = mapper.finish(read.map(|_| Progress::Completed));
                        answer.keep(mapper.take());
                        if matches!(end, End::Completed) && finish != Some(Finish::Completed) {
                            End::key(&KeyFailure::Protocol)
                        } else {
                            end
                        }
                    }
                    Err(_) => End::Stopped(STOPPED, "timeout".to_owned()),
                }
            }
        };
        // Only a whole answer reports counts; any other stays charged at its worst case.
        if let (Body::Key(_), Some(tokens)) = (body, &answer.tokens) {
            self.ledger.settle(cost(tokens))?;
        }
        Ok((answer, end))
    }

    /// Asks each question with both tools, printing a line per answer and adding its picture to
    /// `page`. Which tool goes first alternates across every run the ledger has seen. The first
    /// failure that isn't the answer's own ends the sending; the rest print as not run. Only a
    /// question both tools finished counts towards a tool's `passed`.
    async fn run(
        &mut self,
        pairs: &[Pair],
        out: &mut impl Write,
        page: &mut impl Write,
    ) -> io::Result<u8> {
        let mut exit = 0;
        let mut tally = [Tally::default(); Route::ALL.len()];
        page.write_all(page::HEAD.as_bytes())?;
        for pair in pairs {
            let tally = &mut tally[pair.route.index()];
            let first = usize::from(!self.ledger.pairs(pair.route).is_multiple_of(2));
            let asked = (0..ARMS.len()).filter(|arm| pair.asks(*arm));
            let worst = asked.map(|arm| pair.bodies[arm].worst()).sum();
            let room = self.ledger.has_room(pair.route, pair.starts(), worst);
            let mut finished = [None; ARMS.len()];
            for arm in [first, 1 - first] {
                if !pair.asks(arm) {
                    continue;
                }
                let label = pair.label(arm);
                let start = Instant::now();
                let (answer, end) = if exit == 0 && room {
                    self.ask(pair.route, &pair.bodies[arm]).await?
                } else {
                    (Answer::default(), End::NotRun)
                };
                let ms = start.elapsed().as_millis();
                let result = match end {
                    End::NotRun => {
                        let limit = pair.route == Route::AnthropicKey && self.ledger.over();
                        let why = if limit { " reason=key-limit" } else { "" };
                        writeln!(out, "{label} starts=0 result=not-run{why}")?;
                        continue;
                    }
                    End::Unsent(why) => {
                        exit = STOPPED;
                        writeln!(out, "{label} starts=0 result=stopped reason={why}")?;
                        continue;
                    }
                    End::Completed => {
                        let judged = judge(pair.case, &answer);
                        finished[arm] = Some(judged.lacks.is_none());
                        let result = judged
                            .lacks
                            .as_ref()
                            .map_or_else(|| "pass".to_owned(), |lacks| format!("fail {lacks}"));
                        page.write_all(judged.figure(pair, arm, &result).as_bytes())?;
                        page.flush()?;
                        result
                    }
                    End::Cut => {
                        finished[arm] = Some(false);
                        "cut".to_owned()
                    }
                    End::Stopped(code, why) => {
                        exit = code;
                        format!("stopped reason={why}")
                    }
                };
                tally.starts[arm] += 1;
                let spent = match pair.route {
                    Route::ChatGpt => String::new(),
                    Route::AnthropicKey => format!(" key-usd={}", usd(self.ledger.spent())),
                };
                writeln!(
                    out,
                    "{label} starts=1 {} draws={} ms={ms}{spent} result={result}",
                    answer.counts(),
                    answer.draws.len()
                )?;
            }
            if let [Some(built_in), Some(file)] = finished {
                tally.pairs += 1;
                tally.passed[0] += u32::from(built_in);
                tally.passed[1] += u32::from(file);
            }
        }
        for (route, tally) in Route::ALL.into_iter().zip(tally) {
            for (arm, name) in ARMS.into_iter().enumerate() {
                writeln!(
                    out,
                    "summary account={} tool={name} pairs={} passed={} starts={}",
                    route.name(),
                    tally.pairs,
                    tally.passed[arm],
                    tally.starts[arm]
                )?;
            }
        }
        writeln!(out, "summary approval {}", self.ledger.words())?;
        Ok(exit)
    }
}

/// One account's results.
#[derive(Clone, Copy, Default)]
struct Tally {
    /// Questions both tools finished, an answer cut at its limit included.
    pairs: u32,
    /// Those each tool passed.
    passed: [u32; ARMS.len()],
    starts: [u32; ARMS.len()],
}

/// An answer's score and the drawings it left.
struct Judged {
    /// The expected contents it lacks or the refusal that stopped it, in fixed words.
    lacks: Option<String>,
    /// The arguments of the call the product refused.
    refused: Option<String>,
    stage: Stage,
    painted: Vec<Painted>,
}

impl Judged {
    fn figure(&self, pair: &Pair, arm: usize, result: &str) -> String {
        let drawn: Vec<_> = self
            .stage
            .scenes
            .iter()
            .map(SceneState::header)
            .zip(&self.painted)
            .collect();
        let caption = format!(
            "{}, {}, {} tool: {result}",
            pair.case.name,
            pair.route.name(),
            ARMS[arm]
        );
        page::figure(
            &caption,
            &drawn,
            screen(pair.case.given).as_ref().map(|(jpeg, _)| &**jpeg),
            self.refused.as_deref(),
        )
    }
}

/// Plays an answer's calls from the question's starting state and checks what they leave.
fn judge(case: &Case, answer: &Answer) -> Judged {
    let mut stage = starting(case.given);
    let refused = answer.draws.iter().find_map(|args| {
        let refusal = stage.play(args, case.given).err()?;
        Some((refusal, args.clone()))
    });
    let painted: Option<Vec<Painted>> = stage.scenes.iter().map(Painted::of).collect();
    let lacks = match (&refused, &painted) {
        (Some((refusal, _)), _) => {
            Some(format!("refused={} field={}", refusal.code, refusal.field))
        }
        (None, None) => Some("refused=paint field=-".to_owned()),
        (None, Some(painted)) => {
            let missing = match &case.want {
                Want::Drawing(_) if answer.draws.is_empty() => vec!["drawing"],
                Want::Drawing(want) => Seen::of(&stage.scenes, painted).missing(want),
                Want::RowBoxed if stage.boxes_row() => Vec::new(),
                Want::RowBoxed => vec!["row"],
                Want::Said(words) => {
                    let said = answer.text.to_lowercase().contains(words);
                    lacking([(said, "words"), (answer.draws.is_empty(), "no-drawing")])
                }
                Want::Marked(want) => decide::marked(want, &stage.puts(), &answer.text),
                Want::Drawn(steps) => {
                    let puts = stage.puts();
                    lacking([
                        (!puts.is_empty(), "drawing"),
                        (puts.len() >= *steps, "steps"),
                    ])
                }
            };
            (!missing.is_empty()).then(|| format!("missing={}", missing.join(",")))
        }
    };
    Judged {
        lacks,
        refused: refused.map(|(_, args)| args),
        painted: painted.unwrap_or_default(),
        stage,
    }
}

/// The names of what an answer lacks, from each thing it should have and whether it has it.
fn lacking<const N: usize>(checks: [(bool, &'static str); N]) -> Vec<&'static str> {
    let lacks = checks.into_iter().filter(|(has, _)| !has);
    lacks.map(|(_, name)| name).collect()
}

/// A set's count file, beside the Dev profile rather than in it, so neither a build, a new run
/// folder nor an erased profile starts it again. Only a person deletes it, for a new approval.
fn ledger_path(set: &Set) -> Option<PathBuf> {
    let lock = native_session_lock_path().ok()?;
    Some(
        lock.parent()?
            .with_file_name(format!("{OBJECT_PREFIX}-{}.ledger", set.ledger)),
    )
}

/// This user, machine and Dev profile as one digest: it names none of them.
fn place() -> Option<String> {
    let lock = native_session_lock_path().ok()?;
    let profile = lock.parent()?.as_os_str().as_encoded_bytes();
    Some(digest(&[account_here()?.as_bytes(), profile]))
}

fn digest(parts: &[&[u8]]) -> String {
    let mut hash = Sha256::new_with_prefix(b"kumochi/draw-compare/v1");
    for part in parts {
        hash.update([0]);
        hash.update(part);
    }
    let mut hex = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(hex, "{byte:02x}").expect("a String takes writes");
    }
    hex
}

/// Prints whether each account is connected and returns what the first one that isn't lacks. Both
/// must be, whichever questions were picked: half a comparison would spend the approval for nothing.
fn unready(
    ready: [Result<(), Outcome>; Route::ALL.len()],
    out: &mut impl Write,
) -> io::Result<Option<Outcome>> {
    let mut lacks = None;
    for (route, ready) in Route::ALL.into_iter().zip(ready) {
        let word = match ready {
            Ok(()) => "connected",
            Err(Outcome::NoAccount) => "not-connected",
            Err(Outcome::Plan) => "plan-off",
            Err(Outcome::Due) => "sign-in-due",
            Err(_) => "unsettled",
        };
        writeln!(out, "summary account={} result={word}", route.name())?;
        lacks = lacks.or(ready.err());
    }
    Ok(lacks)
}

/// Runs the comparison and returns its exit code: 0 when every answer was worked through, 10–17
/// as the drawing check's preflight, 18 when the tool file or a body couldn't be used and 19 when
/// no grant covers this run or its count couldn't be read (all nothing sent), 20 once an
/// answer couldn't be read whole or a line or a start couldn't be written, and 21 once a provider
/// refused the account. A budget of zero builds every body, prints this place and whether both
/// accounts are connected, and stops there.
pub fn run(args: &[OsString]) -> u8 {
    let folder = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(output_path(&exe)?.parent()?.to_owned()));
    let (Some(folder), Some(ask)) = (folder, Ask::parse(args)) else {
        return Outcome::Preflight.code();
    };
    if !dev_names(CREDENTIAL_SERVICE, DATA_DIR) {
        return Outcome::Preflight.code();
    }
    let Ok(file) = std::fs::read_to_string(&ask.tool) else {
        return UNBUILT;
    };
    let Some(offers) = offers(&file) else {
        return UNBUILT;
    };
    let Some(pairs) = prepare(&offers, &ask.picks) else {
        return UNBUILT;
    };
    let (place, tool) = (place(), digest(&[file.as_bytes()]));
    let mut out = io::stdout().lock();
    if ask.budget == 0 && dry(&offers, &pairs, place.as_deref(), &tool, &mut out).is_err() {
        return STOPPED;
    }
    let mut vault = match admitted_store()
        .map_err(VaultError::from)
        .and_then(Vault::open)
    {
        Ok(vault) => vault,
        Err(VaultError::Busy) => return Outcome::Busy.code(),
        Err(_) => return Outcome::Vault.code(),
    };
    let (Ok(account), (_, Ok(key))) = (vault.load_account(), vault.anthropic(KeyOp::Load)) else {
        return Outcome::Vault.code();
    };
    let bearer = move || {
        usable(
            account.as_ref().map(Secret::expose),
            SystemClock.unix_seconds(),
        )
    };
    let ready = [
        bearer().map(drop),
        key.as_ref().map(drop).ok_or(Outcome::NoAccount),
    ];
    match unready(ready, &mut out) {
        Ok(Some(outcome)) => return outcome.code(),
        Ok(None) if ask.budget == 0 => return 0,
        Ok(None) => {}
        Err(_) => return STOPPED,
    }
    let (Ok(runtime), Ok(chatgpt), Ok(anthropic)) = (
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build(),
        Tls::build(),
        AnthropicTls::build(),
    ) else {
        return Outcome::NoClient.code();
    };
    let ledger = ledger_path(ask.set)
        .zip(place)
        .ok_or(Refused::Place)
        .and_then(|(path, place)| {
            let grant = Grant { place, tool };
            Ledger::open(
                &path,
                &grant,
                ask.budget,
                ask.set.per_account,
                ask.set.total,
            )
        });
    let ledger = match ledger {
        Ok(ledger) => ledger,
        Err(why) => {
            return writeln!(out, "summary approval=refused reason={}", why.word())
                .map_or(STOPPED, |()| UNAPPROVED);
        }
    };
    let mut session = Session {
        ledger,
        chatgpt: ModelClient::new(chatgpt),
        bearer: Box::new(move || bearer().ok()),
        anthropic: ModelClient::new(anthropic),
        key,
    };
    let code = File::create_new(folder.join(PAGE))
        .and_then(|mut page| runtime.block_on(session.run(&pairs, &mut out, &mut page)))
        .unwrap_or(STOPPED);
    drop(vault);
    code
}

fn dry(
    offers: &Offers,
    pairs: &[Pair],
    place: Option<&str>,
    tool: &str,
    out: &mut impl Write,
) -> io::Result<()> {
    writeln!(
        out,
        "summary planned={} result=dry",
        pairs.iter().map(Pair::starts).sum::<u32>()
    )?;
    for (route, tools) in Route::ALL.into_iter().zip(offers) {
        let [built_in, file] = tools
            .each_ref()
            .map(|tool| tool.description.len() + tool.parameters.to_string().len());
        writeln!(
            out,
            "summary account={} built-in-bytes={built_in} file-bytes={file}",
            route.name()
        )?;
    }
    let place = place.unwrap_or("unknown");
    writeln!(out, "summary place={place} tool={tool}")
}
