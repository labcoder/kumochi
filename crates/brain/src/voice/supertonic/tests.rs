use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use kumochi_protocol::message::{RunId, SegmentId, SpokenLanguage::*};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::time::timeout;

use super::*;
use crate::platform::speech_wire::{SpeechReply, SpeechRequest};
use crate::speech::Speech;
use crate::supervise::Played;
use crate::voice::Reports;
use crate::voice::pump::Pump;
pub(crate) use crate::voice::resident::Command;
use crate::voice::tts::{Engine, TtsError, TtsEvent, TtsHandle};

const WAIT: Duration = Duration::from_secs(5);
const RUN: RunId = RunId(1);

struct English1;

impl Engine for English1 {
    type Stream = std::iter::Once<Result<Vec<f32>, TtsError>>;

    fn stream(&self, _: &str) -> Result<Self::Stream, TtsError> {
        Ok(std::iter::once(Ok(vec![0.0])))
    }
}

struct Rig {
    voice: Arc<Resident>,
    requests: Played<Speech>,
    commands: mpsc::UnboundedReceiver<Command>,
    _owner: mpsc::UnboundedSender<Command>,
    pump: Pump,
}

/// A loaded voice whose requests the test answers, and its owner's two ends.
pub(crate) fn resident() -> (
    Arc<Resident>,
    Played<Speech>,
    mpsc::UnboundedSender<Command>,
    mpsc::UnboundedReceiver<Command>,
) {
    let (speech, requests) = SpeechHandle::detached();
    let (owner, commands) = mpsc::unbounded_channel();
    let voice = Arc::new(Resident {
        rate: RATE,
        ask: 11,
        ended: speech.ended(),
        voice: SpeechWorker {
            speech,
            natives: PathBuf::new(),
        },
        loaded: Generation(0),
        admission: Mutex::default(),
        card: None,
        commands: owner.downgrade(),
    });
    (voice, requests, owner, commands)
}

/// A loaded Supertonic beside a Phonon that nothing has loaded.
fn rig() -> Rig {
    let (voice, requests, owner, commands) = resident();
    let tts = TtsHandle::spawn_with(Handle::current(), Reports::new().0, |_: &Path| Ok(English1))
        .expect("TTS starts");
    Rig {
        voice,
        requests,
        commands,
        _owner: owner,
        pump: Pump::new(tts),
    }
}

impl Rig {
    fn say(&mut self, segment: u32, text: &str, language: SpokenLanguage) {
        self.pump.set_supertonic(Some(&self.voice));
        self.pump.speak(
            RUN,
            SegmentId(segment),
            RATE,
            text.to_owned(),
            language,
            None,
        );
        self.pump.credit(RUN, 1_000_000);
    }

    /// The next Speak's text and language, once answered with `reply`.
    async fn answer(&mut self, reply: SpeechReply) -> (String, SpokenLanguage) {
        let (request, answer) = timeout(WAIT, self.requests.recv())
            .await
            .expect("a Speak in time")
            .expect("a Speak");
        let SpeechRequest::Speak { text, language } = request else {
            panic!("only Speaks are sent");
        };
        answer.send(Ok((reply, Generation(0)))).ok();
        (text, language)
    }

    async fn event(&mut self) -> TtsEvent {
        timeout(WAIT, self.pump.next()).await.expect("an event").1
    }
}

pub(crate) fn spoken(rate: u32, samples: usize) -> SpeechReply {
    let pcm = [0, 8].repeat(samples);
    SpeechReply::Spoken { rate, pcm }
}

fn failed(segment: u32, error: TtsError) -> TtsEvent {
    TtsEvent::Failed { segment, error }
}

#[tokio::test]
async fn a_refused_load_says_whether_a_file_or_its_path_was_refused() {
    for (refusal, event) in [
        (NativeError::Pin, LoadEvent::Corrupt),
        (NativeError::ModelPath, LoadEvent::ModelPath),
        (NativeError::Create, LoadEvent::Failed),
    ] {
        let (speech, mut requests) = SpeechHandle::detached();
        let worker = SpeechWorker {
            speech,
            natives: PathBuf::new(),
        };
        let answer = async {
            let (_, answer) = requests.recv().await.expect("the load");
            answer
                .send(Ok((SpeechReply::Failed(refusal), Generation(0))))
                .ok();
        };
        let exchange = async { tokio::join!(worker.load(PathBuf::new()), answer) };
        let (loaded, ()) = timeout(WAIT, exchange).await.expect("an answer in time");
        assert_eq!(loaded, Err(event), "{event:?}");
    }
}

#[tokio::test]
async fn only_the_first_piece_loses_quiet_before_the_first_words_lead() {
    let mut rig = rig();
    let line = format!("{}, al final.", "a".repeat(150));
    for (segment, lead, onset, cut) in [(0, 2_210, -99_i16, 5), (1, 2, 99, 0), (2, 2_210, -98, 0)] {
        let mut piece = vec![98; lead];
        piece.extend([onset, 0, 0, -98]);
        rig.say(segment, &line, Spanish);
        for expected in [&piece[cut..], &piece[..]] {
            let pcm = piece.iter().flat_map(|s| s.to_le_bytes()).collect();
            rig.answer(SpeechReply::Spoken { rate: RATE, pcm }).await;
            let TtsEvent::Pcm { samples, .. } = rig.event().await else {
                panic!("expected audio");
            };
            assert_eq!(samples.len(), expected.len());
            assert_eq!(samples, expected);
        }
        let total = u32::try_from(2 * piece.len() - cut).unwrap();
        assert_eq!(rig.event().await, TtsEvent::Done { segment, total });
    }
}

/// It speaks with Phonon unloaded, its numbers spelled in its language, a long sentence cut at a
/// clause, and the sound in frames of at most 100 ms.
#[tokio::test]
async fn a_reply_in_another_language_is_spoken_by_supertonic() {
    let mut rig = rig();
    let head = format!("{},", "a".repeat(150));
    rig.say(0, &format!("{head} son 42."), Spanish);
    assert_eq!(rig.answer(spoken(RATE, 4_411)).await, (head, Spanish));
    for samples in [4_410, 1] {
        let samples = vec![2_048; samples];
        assert_eq!(
            rig.event().await,
            TtsEvent::Pcm {
                segment: 0,
                samples
            }
        );
    }
    assert_eq!(
        rig.answer(spoken(RATE, 1)).await,
        ("son cuarenta y dos.".to_owned(), Spanish)
    );
    let samples = vec![2_048];
    assert_eq!(
        rig.event().await,
        TtsEvent::Pcm {
            segment: 0,
            samples
        }
    );
    let total = 4_412;
    assert_eq!(rig.event().await, TtsEvent::Done { segment: 0, total });
}

#[tokio::test]
async fn english_never_goes_to_supertonic_and_no_voice_leaves_the_reply_as_text() {
    let mut rig = rig();
    rig.say(0, "Hello.", English);
    assert_eq!(rig.event().await, failed(0, TtsError::NotLoaded));
    rig.pump.set_supertonic(None);
    rig.pump.speak(
        RunId(2),
        SegmentId(0),
        RATE,
        "Olá.".to_owned(),
        BrazilianPortuguese,
        None,
    );
    assert_eq!(rig.event().await, failed(0, TtsError::Language));
    assert!(rig.requests.try_recv().is_err(), "nothing was sent");
}

/// Words that can't be spoken fail their segment only; an answer that means the worker has no
/// voice retires it.
#[tokio::test]
async fn only_a_broken_worker_retires_the_voice() {
    for (reply, usable) in [
        (SpeechReply::Failed(NativeError::Synthesis), true),
        (spoken(48_000, 1), true),
        (SpeechReply::NotLoaded, false),
        (SpeechReply::Unloaded, false),
    ] {
        let mut rig = rig();
        rig.say(0, "Bonjour.", French);
        assert_eq!(rig.answer(reply).await, ("Bonjour.".to_owned(), French));
        assert_eq!(rig.event().await, failed(0, TtsError::Synthesis));
        assert_eq!(rig.voice.usable(), usable);
        let told = matches!(
            rig.commands.try_recv(),
            Ok(Command::Stop(11, LoadEvent::Lost))
        );
        assert_eq!(told, !usable);
    }
}

/// A Stop doesn't wait for the words being made, and nothing of them is heard later.
#[tokio::test]
async fn a_stopped_speak_is_let_go_and_the_next_one_goes_ahead() {
    let mut rig = rig();
    rig.say(0, "Uno.", Spanish);
    let (_, late) = timeout(WAIT, rig.requests.recv())
        .await
        .expect("a Speak in time")
        .expect("a Speak");
    rig.pump.cancel(RUN);
    rig.say(1, "Dos.", Spanish);
    assert_eq!(rig.answer(spoken(RATE, 1)).await.0, "Dos.");
    late.send(Ok((spoken(RATE, 9), Generation(0)))).ok();
    let samples = vec![2_048];
    assert_eq!(
        rig.event().await,
        TtsEvent::Pcm {
            segment: 1,
            samples
        }
    );
    assert_eq!(
        rig.event().await,
        TtsEvent::Done {
            segment: 1,
            total: 1
        }
    );
}

/// A reply holds the voice it was given, so one retired since then is sent no more words, and words
/// it was already making aren't heard.
#[tokio::test]
async fn a_retired_voice_takes_no_more_words_and_its_last_ones_are_dropped() {
    let mut rig = rig();
    rig.say(0, "Uno.", Spanish);
    let (_, late) = timeout(WAIT, rig.requests.recv())
        .await
        .expect("a Speak in time")
        .expect("a Speak");
    rig.voice.lost();
    late.send(Ok((spoken(RATE, 9), Generation(0)))).ok();
    assert_eq!(rig.event().await, failed(0, TtsError::Synthesis));

    let voice = Arc::clone(&rig.voice);
    let refused = timeout(WAIT, voice.speak("Dos.".to_owned(), Spanish)).await;
    assert_eq!(
        refused.expect("refused at once"),
        Err(SpeechError::WorkerLost)
    );
    assert!(rig.requests.try_recv().is_err(), "nothing more was sent");
}

/// Audio made before the voice retired isn't heard after, whether it was read ahead or not, and a
/// reply another voice speaks goes on.
#[tokio::test]
async fn audio_already_made_stops_when_its_voice_retires() {
    let mut rig = rig();
    let speak = |rig: &mut Rig, run, language, credit| {
        rig.pump.set_supertonic(Some(&rig.voice));
        let text = "Uno.".to_owned();
        rig.pump
            .speak(run, SegmentId(0), RATE, text, language, None);
        rig.pump.credit(run, credit);
    };
    speak(&mut rig, RUN, Spanish, 1);
    rig.answer(spoken(RATE, 44_100)).await;
    let samples = vec![2_048; 4_410];
    let first = TtsEvent::Pcm {
        segment: 0,
        samples,
    };
    assert_eq!(rig.event().await, first);
    let waits = timeout(Duration::from_millis(100), rig.pump.next()).await;
    assert!(waits.is_err(), "the next frame waits for credit");
    rig.voice.lost();
    rig.pump.credit(RUN, 1_000_000);
    assert_eq!(rig.event().await, failed(0, TtsError::Synthesis));
    let more = timeout(Duration::from_millis(100), rig.pump.next()).await;
    assert!(more.is_err(), "nothing of it is left");

    rig.pump.tts().load(PathBuf::new(), 1);
    speak(&mut rig, RunId(2), English, 1_000_000);
    assert!(matches!(rig.event().await, TtsEvent::Pcm { .. }));
    assert!(matches!(
        rig.event().await,
        TtsEvent::Done { segment: 0, .. }
    ));
}
