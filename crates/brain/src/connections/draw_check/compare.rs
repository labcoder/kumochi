//! `kumochid --draw-check compare <tool file> <budget> [<account>/<case>,...]`, behind
//! `cargo xtask live draw compare`: the built-in `draw` tool beside one read from a file, on the
//! eight questions in [`cases`], through the user's own `ChatGPT` connection and Anthropic key.
//! Each answer is one request, counted on disk before it's sent ([`ledger`]) and never retried,
//! played as the product plays a call and scored on what the finished drawing shows ([`seen`]).
//! It prints fixed words, counts and error codes only, never the model's text or arguments. The
//! run's folder keeps the finished drawings as `drawings.html`; every question and screen in it
//! is made up.

mod cases;
mod ledger;
mod page;
mod seen;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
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
use zeroize::Zeroizing;

use self::cases::{CASES, Case, Given, SAVED, SAVED_ASK, Want};
use self::ledger::{Ledger, TOTAL};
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
    DISPLAY, SCREEN_SIZE, account_refusal, boxes_row, error_screen, outcome, row_screen,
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
use crate::dispatch::model_schemas;
use crate::drawing::{CallEnd, Remaining};
use crate::engines::anthropic::{Mapper, encode::admitted_body};
use crate::engines::responses::{Round, body, wipe_images};
use crate::engines::{CallId, DRAW, Finish, Tokens, TurnEvent};
use crate::platform::credential::{admitted_store, native_session_lock_path};

/// The key's model: the newest Haiku a key user can pick.
const KEY_MODEL: &str = "claude-haiku-5-5";
/// Exit code when the start count couldn't be read; nothing was sent.
const UNCOUNTED: u8 = 19;
/// How long one answer may take. A slower one stops the run.
const ANSWER_LIMIT: Duration = Duration::from_secs(120);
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

type Pick = (Route, &'static Case);

/// What a run was asked for.
struct Ask {
    tool: PathBuf,
    budget: u32,
    picks: Vec<Pick>,
}

impl Ask {
    fn parse(args: &[OsString]) -> Option<Self> {
        let (tool, budget, only) = match args {
            [tool, budget] => (tool, budget, None),
            [tool, budget, only] => (tool, budget, Some(only.to_str()?)),
            _ => return None,
        };
        Some(Self {
            tool: tool.into(),
            budget: budget.to_str()?.parse().ok().filter(|n| *n <= TOTAL)?,
            picks: picks(only)?,
        })
    }
}

/// The questions to ask and where: every one on both accounts, or the `account/case` pairs
/// named, in order, where a pair named twice is asked twice.
fn picks(only: Option<&str>) -> Option<Vec<Pick>> {
    let Some(only) = only else {
        return Some(
            CASES
                .iter()
                .flat_map(|case| Route::ALL.map(|route| (route, case)))
                .collect(),
        );
    };
    only.split(',')
        .map(|pick| {
            let (route, case) = pick.split_once('/')?;
            Some((
                Route::ALL.into_iter().find(|known| known.name() == route)?,
                CASES.iter().find(|known| known.name == case)?,
            ))
        })
        .collect()
}

/// A tool file: what the provider is told about `draw`, and nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolFile {
    description: String,
    parameters: Map<String, Value>,
}

/// The two tools compared, in [`ARMS`] order.
fn tools(file: &str) -> Option<[ToolSchema; 2]> {
    let file: ToolFile = serde_json::from_str(file).ok()?;
    let built_in = model_schemas(Origin::Kumo)
        .into_iter()
        .find(|tool| tool.name == DRAW)?;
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

/// One request: a question, the account that answers it and the tool it's offered.
struct Trial {
    case: &'static Case,
    route: Route,
    arm: usize,
    body: Body,
}

impl Trial {
    fn label(&self) -> String {
        format!(
            "case={} account={} tool={}",
            self.case.name,
            self.route.name(),
            ARMS[self.arm]
        )
    }
}

/// Every pick with both tools, each account's first tool alternating from one pick to the next.
fn prepare(tools: &[ToolSchema; 2], picks: &[Pick]) -> Option<Vec<Trial>> {
    let mut trials = Vec::with_capacity(picks.len() * 2);
    for (at, &(route, case)) in picks.iter().enumerate() {
        let before = picks[..at].iter().filter(|pick| pick.0 == route).count();
        for arm in [before % 2, 1 - before % 2] {
            let request = request(case, route, tools[arm].clone())?;
            trials.push(Trial {
                case,
                route,
                arm,
                body: encode(&request, route)?,
            });
        }
    }
    Some(trials)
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
    if let Some(jpeg) = screen(case.given) {
        let geometry = Geometry {
            display: DISPLAY,
            picture: SCREEN_SIZE,
        };
        let jpeg = Jpeg::sealed(Zeroizing::new(jpeg), SCREEN_SIZE, None);
        request
            .add_screen(&Screen::Picture(jpeg, None, geometry), true, Attached::Hold)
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

/// The generated picture that goes with the question.
fn screen(given: Given) -> Option<Vec<u8>> {
    match given {
        Given::Nothing | Given::Saved => None,
        Given::Rows => row_screen(),
        Given::Error => error_screen(),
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
        // No model list is read here, so no effort is sent and the model uses its own default.
        Route::AnthropicKey => {
            let (built, _) =
                admitted_body(request, ConnectionTag(1), PictureRoutes::SHIPPED, None).ok()?;
            Some(Body::Key(built))
        }
    }
}

/// What an answer held. In memory only, and never printed.
#[derive(Default)]
struct Answer {
    text: String,
    draws: Vec<String>,
    tokens: Option<Tokens>,
}

impl Answer {
    fn keep(&mut self, events: Vec<TurnEvent>) {
        for event in events {
            match event {
                TurnEvent::TextDelta(text) => self.text.push_str(&text),
                // `draw` is the only tool offered; another tool's arguments won't draw.
                TurnEvent::ToolCallReady { args, .. } => self.draws.push(args),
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
    Completed,
    /// The model reached its output limit or refused. The run goes on.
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
    async fn ask(&mut self, trial: &Trial) -> io::Result<(Answer, End)> {
        let mut answer = Answer::default();
        // The ledger is the count; this only keeps one start from ever sending twice.
        let (once, unlimited) = (Budget::limited(Some(1)), Budget::default());
        let end = match &trial.body {
            Body::ChatGpt(body) => {
                let Some(bearer) = (self.bearer)() else {
                    return Ok((answer, End::Stopped(STOPPED, "sign-in-stale".to_owned())));
                };
                if !self.ledger.start(trial.route)? {
                    return Ok((answer, End::NotRun));
                }
                let mut round = Round::default();
                let sent = stream(
                    &self.chatgpt,
                    body,
                    &bearer,
                    std::future::ready(Some(())),
                    &once,
                    |event: &SseEvent| {
                        round.event(event);
                        answer.keep(round.take());
                    },
                );
                match tokio::time::timeout(ANSWER_LIMIT, sent).await {
                    Ok(Ok(())) => match round.end(Ok(Progress::Completed)) {
                        Some(TurnEvent::Finished(Finish::Completed)) => End::Completed,
                        _ => End::chatgpt(Err(Failure::Protocol)),
                    },
                    Ok(result) => End::chatgpt(result),
                    Err(_) => End::Stopped(STOPPED, "timeout".to_owned()),
                }
            }
            Body::Key(body) => {
                let Some(key) = &self.key else {
                    return Ok((answer, End::Stopped(STOPPED, "no-key".to_owned())));
                };
                if !self.ledger.start(trial.route)? {
                    return Ok((answer, End::NotRun));
                }
                let mut mapper = Mapper::default();
                let sent = messages::stream(
                    &self.anthropic,
                    body,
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
        Ok((answer, end))
    }

    /// Asks each question in turn, printing its line and adding its picture to `page`. The first
    /// failure that isn't the answer's own ends the sending; the rest print as not run.
    async fn run(
        &mut self,
        trials: &[Trial],
        out: &mut impl Write,
        page: &mut impl Write,
    ) -> io::Result<u8> {
        let mut exit = 0;
        let mut tally = [[[0_u32; 2]; ARMS.len()]; Route::ALL.len()];
        page.write_all(page::HEAD.as_bytes())?;
        for trial in trials {
            let start = Instant::now();
            let (answer, end) = if exit == 0 {
                self.ask(trial).await?
            } else {
                (Answer::default(), End::NotRun)
            };
            let ms = start.elapsed().as_millis();
            let [passed, starts] = &mut tally[trial.route.index()][trial.arm];
            let result = match end {
                End::NotRun => {
                    writeln!(out, "{} starts=0 result=not-run", trial.label())?;
                    continue;
                }
                End::Completed => {
                    let judged = judge(trial.case, &answer);
                    *passed += u32::from(judged.lacks.is_none());
                    let result = judged
                        .lacks
                        .as_ref()
                        .map_or_else(|| "pass".to_owned(), |lacks| format!("fail {lacks}"));
                    page.write_all(judged.figure(trial, &result).as_bytes())?;
                    page.flush()?;
                    result
                }
                End::Cut => "cut".to_owned(),
                End::Stopped(code, why) => {
                    exit = code;
                    format!("stopped reason={why}")
                }
            };
            *starts += 1;
            writeln!(
                out,
                "{} starts=1 {} draws={} ms={ms} result={result}",
                trial.label(),
                answer.counts(),
                answer.draws.len()
            )?;
        }
        for route in Route::ALL {
            for (arm, [passed, starts]) in tally[route.index()].iter().enumerate() {
                writeln!(
                    out,
                    "summary account={} tool={} passed={passed} starts={starts}",
                    route.name(),
                    ARMS[arm]
                )?;
            }
        }
        writeln!(out, "summary approval {}", self.ledger.words())?;
        Ok(exit)
    }
}

/// An answer's score and the drawings it left.
struct Judged {
    /// The expected contents it lacks or the refusal that stopped it, in fixed words.
    lacks: Option<String>,
    stage: Stage,
    painted: Vec<Painted>,
}

impl Judged {
    fn figure(&self, trial: &Trial, result: &str) -> String {
        let drawn: Vec<_> = self
            .stage
            .scenes
            .iter()
            .map(SceneState::header)
            .zip(&self.painted)
            .collect();
        let caption = format!(
            "{}, {}, {} tool: {result}",
            trial.case.name,
            trial.route.name(),
            ARMS[trial.arm]
        );
        page::figure(&caption, &drawn, screen(trial.case.given).as_deref())
    }
}

/// Plays an answer's calls from the question's starting state and checks what they leave.
fn judge(case: &Case, answer: &Answer) -> Judged {
    let mut stage = starting(case.given);
    let played = answer
        .draws
        .iter()
        .try_for_each(|args| stage.play(args, case.given));
    let painted: Option<Vec<Painted>> = stage.scenes.iter().map(Painted::of).collect();
    let lacks = match (&played, &painted) {
        (Err(refusal), _) => Some(format!("refused={} field={}", refusal.code, refusal.field)),
        (Ok(()), None) => Some("refused=paint field=-".to_owned()),
        (Ok(()), Some(painted)) => {
            let missing = match &case.want {
                Want::Drawing(_) if answer.draws.is_empty() => vec!["drawing"],
                Want::Drawing(want) => Seen::of(&stage.scenes, painted).missing(want),
                Want::RowBoxed => match answer.draws.as_slice() {
                    [args] if boxes_row(args) => Vec::new(),
                    _ => vec!["row"],
                },
                Want::Said(words) => {
                    let said = answer.text.to_lowercase().contains(words);
                    [(said, "words"), (answer.draws.is_empty(), "no-drawing")]
                        .into_iter()
                        .filter_map(|(right, name)| (!right).then_some(name))
                        .collect()
                }
            };
            (!missing.is_empty()).then(|| format!("missing={}", missing.join(",")))
        }
    };
    Judged {
        lacks,
        painted: painted.unwrap_or_default(),
        stage,
    }
}

/// The count's file, beside the Dev profile rather than in it, so neither a build, a new run
/// folder nor an erased profile starts it again. Only a person deletes it, for a new approval.
fn ledger_path() -> Option<PathBuf> {
    let lock = native_session_lock_path().ok()?;
    Some(
        lock.parent()?
            .with_file_name(format!("{OBJECT_PREFIX}-draw-compare.ledger")),
    )
}

/// Runs the comparison and returns its exit code: 0 when every answer was worked through, 10–17
/// as the drawing check's preflight, 18 when the tool file or a body couldn't be used and 19 when
/// the start count couldn't (all nothing sent), 20 once an answer couldn't be read whole or a line
/// or a start couldn't be written, and 21 once a provider refused the account. A budget of zero
/// builds every body, prints its size and stops there.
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
    let Some(tools) = std::fs::read_to_string(&ask.tool)
        .ok()
        .and_then(|file| tools(&file))
    else {
        return UNBUILT;
    };
    let Some(trials) = prepare(&tools, &ask.picks) else {
        return UNBUILT;
    };
    let mut out = io::stdout().lock();
    if ask.budget == 0 {
        return dry(&tools, &trials, &mut out).map_or(STOPPED, |()| 0);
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
    let needs = |route| ask.picks.iter().any(|pick| pick.0 == route);
    for (route, ready) in [
        (Route::ChatGpt, bearer().map(drop)),
        (
            Route::AnthropicKey,
            key.as_ref().map(drop).ok_or(Outcome::NoAccount),
        ),
    ] {
        if let (true, Err(outcome)) = (needs(route), ready) {
            if writeln!(out, "summary account={} result=not-ready", route.name()).is_err() {
                return STOPPED;
            }
            return outcome.code();
        }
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
    let Some(ledger) = ledger_path().and_then(|path| Ledger::open(&path, ask.budget).ok()) else {
        return UNCOUNTED;
    };
    let mut session = Session {
        ledger,
        chatgpt: ModelClient::new(chatgpt),
        bearer: Box::new(move || bearer().ok()),
        anthropic: ModelClient::new(anthropic),
        key,
    };
    let code = File::create_new(folder.join(PAGE))
        .and_then(|mut page| runtime.block_on(session.run(&trials, &mut out, &mut page)))
        .unwrap_or(STOPPED);
    drop(vault);
    code
}

fn dry(tools: &[ToolSchema; 2], trials: &[Trial], out: &mut impl Write) -> io::Result<()> {
    for trial in trials {
        writeln!(out, "{} starts=0 result=dry", trial.label())?;
    }
    let [built_in, file] = tools
        .each_ref()
        .map(|tool| tool.description.len() + tool.parameters.to_string().len());
    writeln!(
        out,
        "summary planned={} built-in-bytes={built_in} file-bytes={file} result=dry",
        trials.len()
    )
}
