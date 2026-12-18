//! Parent-bound starts under real session custody in a fixture Support folder: the opened state
//! runs on custody's loan, every profile file lands in the folder custody locked, and custody
//! outlives the stages until the item settles.

use std::io::Write as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU8;

use kumochi_protocol::constants::{
    AUTHORITY_FILE, CONFIG_FILE, DATA_DIR, SESSION_LOCK, STORE_FILE,
};
use kumochi_protocol::message::{ControlToBrain, ControlToShell};
#[cfg(target_os = "macos")]
use kumochi_protocol::message::{DataToBrain, Phase, RunId, ScreenChoice};

use super::admit_tests::{Item, inherited, parent};
use super::tests::{SHORT, bounded, by};
use crate::ParentBoundError;
use crate::platform::{instance_fixture, instance_fixture_clean};
use crate::shell_process::ShellProcess;
use crate::startup::custody::{CustodyError, SessionCustody};
use crate::startup::parent_bound::fixture::{LoseAt, Script, run_on_fixtures};
use crate::test_support::Scratch;

fn fixture() -> ShellProcess {
    ShellProcess::fixture(1, Arc::new(AtomicU8::new(0)))
}

fn entries(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("list the fixture folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn sorted(names: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    names.sort();
    names
}

fn assert_edition_lock(support: &Path) {
    let name = format!("{DATA_DIR}.instance.lock");
    assert_eq!(
        entries(support),
        sorted(&[DATA_DIR, &name]),
        "only the product folder and its edition lock"
    );
    let lock = std::fs::symlink_metadata(support.join(name)).expect("edition lock metadata");
    let owner = support.metadata().expect("fixture Support metadata").uid();
    assert_eq!(
        (
            lock.is_file(),
            lock.len(),
            lock.mode() & 0o7777,
            lock.nlink(),
            lock.uid(),
        ),
        (true, 0, 0o600, 1, owner),
        "the edition lock is an empty, private regular file owned by the fixture owner"
    );
}

/// The open takes no lock of its own: with custody's flock held, a second one would be Busy and
/// the open would refuse. The store and the authority land in custody's product folder, and the
/// authority is this open's: the parent is lost once the store opens, so no accounts start.
#[tokio::test]
#[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
async fn a_lent_open_takes_no_second_lock_and_makes_its_files_in_the_locked_folder() {
    let support = instance_fixture("lent-open");
    let product = support.join(DATA_DIR);
    let custody = SessionCustody::bootstrap_at(&support).expect("custody");
    let before = entries(&product);
    let scratch = Scratch::new("lent-open");
    let item = Item::default();
    let shell = fixture();
    let (pair, ends) = inherited();
    let script = Script {
        lose: Some(LoseAt::Open),
        ..Script::default()
    };
    let ((ran, stages), ()) = bounded(async {
        tokio::join!(
            run_on_fixtures(&scratch, pair, &shell, by(), item.clone(), custody, script),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                greeter.read_to_end().await;
            },
        )
    })
    .await;
    // Placement first, so a misplaced file fails here and stays as evidence.
    assert_eq!(before, sorted(&[SESSION_LOCK]), "custody made no authority");
    assert_eq!(
        entries(&product),
        sorted(&[SESSION_LOCK, STORE_FILE, AUTHORITY_FILE])
    );
    assert_edition_lock(&support);
    assert_eq!(
        [STORE_FILE, AUTHORITY_FILE].map(|name| scratch.dir().join(name).exists()),
        [false, false],
        "nothing in the fixture's scratch"
    );
    assert_eq!(
        ran,
        Err(ParentBoundError::Incomplete),
        "a store opened and settled unconfirmed"
    );
    assert_eq!(stages, ["clear", "log", "open"], "no accounts started");
    instance_fixture_clean(&support, &[SESSION_LOCK, STORE_FILE, AUTHORITY_FILE]);
}

/// Custody's lock outlives the stages' loans: while settlement's item delete is held, after both
/// legs closed, a contender is Busy, and it locks once the delete finishes. The settings come
/// from custody's folder too.
#[tokio::test]
#[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
async fn custody_holds_its_lock_through_the_item_delete_after_the_stages_drop() {
    let support = instance_fixture("lent-release");
    let product = support.join(DATA_DIR);
    let custody = SessionCustody::bootstrap_at(&support).expect("custody");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(product.join(CONFIG_FILE))
        .and_then(|mut file| file.write_all(b"assistant_name = \"Loanbot\"\n"))
        .expect("fixture settings");
    let scratch = Scratch::new("lent-release");
    let item = Item::default();
    let (deleting, release) = item.hold_delete();
    let shell = fixture();
    let (pair, ends) = inherited();
    let ((ran, stages), (name, entered, closed, busy)) = bounded(async {
        tokio::join!(
            run_on_fixtures(
                &scratch,
                pair,
                &shell,
                by(),
                item.clone(),
                custody,
                Script::default(),
            ),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                let name = greeter
                    .control_until(|frame| matches!(frame, ControlToShell::Scenes { .. }))
                    .await
                    .into_iter()
                    .find_map(|frame| match frame {
                        ControlToShell::Settings { view, .. } => {
                            Some(view.assistant_name.as_str().to_owned())
                        }
                        _ => None,
                    });
                greeter.send_control(&ControlToBrain::Quitting).await;
                let entered =
                    tokio::task::spawn_blocking(move || deleting.recv_timeout(SHORT * 100))
                        .await
                        .expect("the wait ends");
                let closed = tokio::time::timeout(SHORT * 10, greeter.read_to_end())
                    .await
                    .is_ok();
                let busy = SessionCustody::bootstrap_at(&support).map(drop);
                release.send(()).expect("the delete waits");
                (name, entered, closed, busy)
            },
        )
    })
    .await;
    let after = SessionCustody::bootstrap_at(&support).map(drop);
    // Placement first, so a misplaced file fails here and stays as evidence.
    let leaves = [SESSION_LOCK, STORE_FILE, AUTHORITY_FILE, CONFIG_FILE];
    assert_eq!(entries(&product), sorted(&leaves));
    assert_edition_lock(&support);
    assert_eq!(ran, Ok(()));
    assert_eq!(stages, ["clear", "log", "open", "accounts", "containment"]);
    assert_eq!(
        name.as_deref(),
        Some("Loanbot"),
        "settings from custody's folder"
    );
    assert_eq!(entered, Ok(()), "settlement deletes the item");
    assert!(
        closed,
        "both legs closed, after the stages, before the item settled"
    );
    assert_eq!(
        busy,
        Err(CustodyError::Busy),
        "custody holds through the delete"
    );
    assert_eq!(after, Ok(()), "custody lets go once the item settles");
    assert!(item.get().is_none(), "settlement deleted the item");
    instance_fixture_clean(&support, &leaves);
}

/// A served turn under real custody with the production log: the brain's file is in custody's
/// `logs`, holds the fixed start line, and holds a marker planted in the prompt, the Support
/// folder's path and the model's streamed text nowhere, as text or as bytes. Runs alone in a
/// child, since it installs the process's logger.
// The isolated child it needs is the Mac's.
#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
async fn the_brain_log_names_no_prompt_path_or_token() {
    use kumochi_protocol::constants::{BRAIN_LOG, LOGS_DIR};

    use crate::test_support::{SENTINEL, assert_no_preview, ran_in_child};

    if ran_in_child(
        "platform::unix::pair::custody_tests::the_brain_log_names_no_prompt_path_or_token",
    ) {
        return;
    }
    let support = instance_fixture(&format!("log-{SENTINEL}"));
    let product = support.join(DATA_DIR);
    let custody = SessionCustody::bootstrap_at(&support).expect("custody");
    let scratch = Scratch::new("brain-log");
    let item = Item::default();
    let shell = fixture();
    let (pair, ends) = inherited();
    let script = Script {
        // The model's streamed text carries the marker too.
        fixture: "0 text zqxsentinellabel-token",
        admitted_log: true,
        ..Script::default()
    };
    let ((ran, stages), served) = bounded(async {
        tokio::join!(
            run_on_fixtures(&scratch, pair, &shell, by(), item.clone(), custody, script),
            async {
                let mut greeter = parent(ends, &item).await;
                let submit = DataToBrain::TextSubmit {
                    turn: 1,
                    thread: None,
                    screen: ScreenChoice::None,
                    text: format!("{SENTINEL}-prompt").into(),
                };
                greeter.hellos().await;
                greeter.metrics().await;
                greeter.send_data(&submit).await;
                // The run is done only once the fixture's marked text went through reply handling.
                let served = greeter
                    .control_until(|frame| {
                        matches!(
                            frame,
                            ControlToShell::RunState {
                                run: RunId(1),
                                phase: Phase::Done | Phase::Failed | Phase::Interrupted,
                                ..
                            }
                        )
                    })
                    .await;
                greeter.quit().await;
                served
            },
        )
    })
    .await;
    let logs = product.join(LOGS_DIR);
    let files = entries(&logs);
    let text = files
        .iter()
        .map(|name| std::fs::read(logs.join(name)).expect("read the log"))
        .collect::<Vec<_>>()
        .concat();
    for name in &files {
        std::fs::remove_file(logs.join(name)).expect("remove the log");
    }
    std::fs::remove_dir(&logs).expect("remove the logs folder");
    let leaves = [SESSION_LOCK, STORE_FILE, AUTHORITY_FILE, CONFIG_FILE];
    assert_eq!(entries(&product), sorted(&leaves));
    instance_fixture_clean(&support, &leaves);
    assert_eq!(ran, Ok(()), "served {served:?}");
    assert!(
        matches!(
            served.last(),
            Some(ControlToShell::RunState {
                phase: Phase::Done,
                ..
            })
        ),
        "{served:?}"
    );
    assert_eq!(stages, ["clear", "log", "open", "accounts", "containment"]);
    assert!(
        matches!(files.as_slice(), [name] if name.starts_with(&format!("{BRAIN_LOG}."))),
        "{files:?}"
    );
    let shown = String::from_utf8_lossy(&text);
    assert!(shown.contains(": brain started build="), "{shown}");
    assert_no_preview(&shown, SENTINEL);
}
