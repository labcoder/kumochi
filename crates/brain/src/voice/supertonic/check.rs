//! Private check, never merged: times the real Supertonic and writes one log line per try. Silent:
//! the audio goes nowhere, and the texts below are the only words.

use std::sync::Arc;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{RunId, SegmentId, SpokenLanguage};
use tokio::time::sleep;

use super::{Resident, SpeechWorker};
use crate::voice::pump::Pump;
use crate::voice::resident::Shown;
use crate::voice::tts::{TtsEvent, TtsHandle};

const RATE: u32 = 48_000;

const SHORT: [(SpokenLanguage, &str); 3] = [
    (SpokenLanguage::Spanish, "Tus notas están guardadas."),
    (SpokenLanguage::French, "Tes notes sont enregistrées."),
    (
        SpokenLanguage::BrazilianPortuguese,
        "Suas notas estão salvas.",
    ),
];

/// About the longest piece one request carries, which a Stop can't interrupt.
const LONG: &str = "El tren sale muy temprano y conviene dejar la maleta lista esta noche junto a la puerta con el abrigo y los zapatos y las llaves de casa y el billete";
const _: () = assert!(LONG.len() > 140 && LONG.len() <= 160, "one long piece");

/// Waits for the voice, lets the other voices finish loading, then measures once.
pub(crate) async fn when_ready(voice: Shown<SpeechWorker>, tts: TtsHandle) {
    let resident = loop {
        if let Some(resident) = voice.ready() {
            break resident;
        }
        sleep(Duration::from_millis(250)).await;
    };
    sleep(Duration::from_secs(15)).await;
    measure(&resident, tts, |line| tracing::info!("check: {line}")).await;
}

pub(crate) async fn measure(voice: &Arc<Resident>, tts: TtsHandle, mut say: impl FnMut(&str)) {
    let mut pump = Pump::new(tts);
    let mut run = 0;
    let mut speak = |pump: &mut Pump, text: &str, language| {
        run += 1;
        let run = RunId(run);
        pump.set_supertonic(Some(voice));
        pump.speak(run, SegmentId(0), RATE, text.to_owned(), language, None);
        pump.credit(run, u64::MAX);
        (run, Instant::now())
    };
    for turn in 1..=3 {
        for (language, text) in SHORT {
            let (_, asked) = speak(&mut pump, text, language);
            say(&format!(
                "short {language:?} try={turn} {}",
                heard(&mut pump, asked).await
            ));
        }
        let (_, asked) = speak(&mut pump, LONG, SpokenLanguage::Spanish);
        say(&format!(
            "long Spanish try={turn} {}",
            heard(&mut pump, asked).await
        ));
    }
    for turn in 1..=3 {
        for wait in [50, 500, 1_500] {
            let (stopped, _) = speak(&mut pump, LONG, SpokenLanguage::Spanish);
            sleep(Duration::from_millis(wait)).await;
            pump.revoke(stopped);
            let (language, text) = SHORT[0];
            let (_, asked) = speak(&mut pump, text, language);
            say(&format!(
                "stop after {wait} ms, then the next answer try={turn} {}",
                heard(&mut pump, asked).await
            ));
        }
    }
    for turn in 1..=3 {
        let (stopped, _) = speak(&mut pump, LONG, SpokenLanguage::Spanish);
        sleep(Duration::from_millis(50)).await;
        pump.revoke(stopped);
        let (_, asked) = speak(&mut pump, LONG, SpokenLanguage::Spanish);
        say(&format!(
            "stop after 50 ms, then a long answer try={turn} {}",
            heard(&mut pump, asked).await
        ));
    }
    say("done");
}

async fn heard(pump: &mut Pump, asked: Instant) -> String {
    let (mut first, mut samples) = (None, 0_usize);
    let end = loop {
        match pump.next().await.1 {
            TtsEvent::Pcm { samples: pcm, .. } => {
                first.get_or_insert(asked.elapsed().as_millis());
                samples += pcm.len();
            }
            TtsEvent::Done { .. } => break "done".to_owned(),
            TtsEvent::Failed { error, .. } => break format!("failed {error:?}"),
        }
    };
    let rate = usize::try_from(RATE).expect("a rate");
    format!(
        "end={end} first_sound_ms={first:?} audio_ms={}",
        samples * 1_000 / rate
    )
}

/// The same on a machine without the app: the real downloads, both workers at once, then the
/// measurement. `CHECK_EXE` is `kumochid.exe` beside sherpa's DLLs and `CHECK_MODELS` a folder.
#[cfg(test)]
#[tokio::test]
#[ignore = "private check: downloads both voice parts and runs them on real Windows"]
async fn real_files() {
    use std::path::{Path, PathBuf};

    use kumochi_protocol::voice::VoicePart;
    use tokio::runtime::Handle;
    use tokio::sync::watch;

    use super::Supertonic;
    use crate::platform::Job;
    use crate::speech::SpeechSupervisor;
    use crate::voice::download::{Fetch as _, FetchPhase, Online, Progress};
    use crate::voice::tts::{Engine, TtsError};
    use crate::voice::{LoadEvent, Reports};

    struct Silent;
    impl Engine for Silent {
        type Stream = std::iter::Empty<Result<Vec<f32>, TtsError>>;
        fn stream(&self, _: &str) -> Result<Self::Stream, TtsError> {
            Ok(std::iter::empty())
        }
    }

    let set = |name: &str| PathBuf::from(std::env::var_os(name).expect("the environment above"));
    let (exe, models) = (set("CHECK_EXE"), set("CHECK_MODELS"));
    let natives = exe.parent().expect("a folder").to_path_buf();
    for part in [VoicePart::SpokenRepliesMultilingual, VoicePart::SpeechInput] {
        let (progress, _) = watch::channel(Progress {
            phase: FetchPhase::Verifying,
            done: 0,
            total: 0,
        });
        let (_keep, cancel) = watch::channel(false);
        let started = Instant::now();
        let fetched = Online(models.clone()).fetch(part, &progress, &cancel).await;
        println!(
            "{part:?} fetched {fetched:?} ms={}",
            started.elapsed().as_millis()
        );
        fetched.expect("the pinned files download");
    }
    let staged = crate::platform::data_dir()
        .expect("a data folder")
        .join("natives");
    let mut last = None;
    for round in 1..=5 {
        drop(last.take());
        sleep(Duration::from_secs(3)).await;
        if round > 1 {
            std::fs::remove_dir_all(&staged).expect("the staged libraries go");
        }
        let job = Arc::new(Job::new().expect("a job"));
        let speech = SpeechSupervisor::start(exe.clone(), Arc::clone(&job)).expect("starts");
        let (reports, mut loaded) = Reports::new();
        let voice = Supertonic::start(exe.clone(), Arc::clone(&job), reports);
        let started = Instant::now();
        voice.load(models.join(VoicePart::SpokenRepliesMultilingual.dir()), 1);
        let input = models.join(VoicePart::SpeechInput.dir());
        let ((input, input_ms), (output, output_ms)) = tokio::join!(
            async {
                let result = speech.load(natives.clone(), input).await;
                (result, started.elapsed().as_millis())
            },
            async {
                let report = loaded.recv().await.expect("a report");
                (report.event, started.elapsed().as_millis())
            },
        );
        println!(
            "round={round} speech input {input:?} ms={input_ms}, Supertonic {output:?} ms={output_ms}"
        );
        input.expect("speech input loads");
        assert_eq!(output, LoadEvent::Loaded, "Supertonic loads");
        last = Some((job, speech, voice));
    }
    let (job, speech, voice) = last.expect("the last round");
    let resident = voice.voice().ready().expect("ready");
    for (language, text) in SHORT {
        let pcm = resident
            .speak(text.to_owned(), language)
            .await
            .expect("speech");
        let read = speech.decode(super::RATE, &pcm).await;
        println!("{language:?} said {text:?}, read back {read:?}");
    }
    let tts = TtsHandle::spawn_with(Handle::current(), Reports::new().0, |_: &Path| Ok(Silent))
        .expect("the owner starts");
    measure(&resident, tts, |line| println!("{line}")).await;
    drop((resident, voice, speech));
    job.terminate().expect("every worker exits");
}
