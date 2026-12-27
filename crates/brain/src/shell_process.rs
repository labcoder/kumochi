//! The connected shell's process and the parent-loss machine every platform shares: the one
//! commit claim ordered against a loss publication, the verdict, and the fence. The platform
//! supplies only the native owner (`platform::ShellOwner`) that reports them.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use tokio::sync::watch;

pub(crate) use crate::platform::Unconfirmed;
use crate::platform::{self, ShellOwner};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Watching,
    #[cfg_attr(
        not(any(
            test,
            all(debug_assertions, feature = "test-support"),
            target_os = "macos"
        )),
        expect(dead_code, reason = "only Darwin's parent watch sees its parent exit")
    )]
    Exited,
    Unconfirmed(Unconfirmed),
}

impl Verdict {
    pub(crate) async fn wait(receiver: &mut watch::Receiver<Self>) -> Self {
        receiver
            .wait_for(|verdict| *verdict != Self::Watching)
            .await
            .map_or(Self::Unconfirmed(Unconfirmed::Watch), |verdict| *verdict)
    }

    /// The verdict a watch's receiver holds now: a watch closed while still watching is
    /// unconfirmed.
    #[cfg_attr(
        not(any(test, target_os = "macos")),
        expect(dead_code, reason = "only Darwin and the tests watch a parent")
    )]
    pub(crate) fn read(receiver: &watch::Receiver<Self>) -> Self {
        let closed = receiver.has_changed().is_err();
        match *receiver.borrow() {
            Self::Watching if closed => Self::Unconfirmed(Unconfirmed::Watch),
            verdict => verdict,
        }
    }

    /// Whether this verdict shows the process ended: an unconfirmed loss is an error, never an
    /// exit.
    #[cfg_attr(
        not(any(test, target_os = "macos")),
        expect(dead_code, reason = "only Darwin and the tests watch a parent")
    )]
    pub(crate) fn exited(self) -> io::Result<bool> {
        match self {
            Self::Watching => Ok(false),
            Self::Exited => Ok(true),
            Self::Unconfirmed(reason) => Err(io::Error::other(reason)),
        }
    }

    /// [`Verdict::wait`] on a shell's loss receiver; never resolves for a shell without one.
    pub(crate) async fn lost(loss: &mut Option<watch::Receiver<Self>>) -> Self {
        match loss {
            Some(loss) => Self::wait(loss).await,
            None => std::future::pending().await,
        }
    }
}

const OPEN: u8 = 0;
const CLAIMED: u8 = 1;
const LOST: u8 = 2;

/// Orders the first parent-loss publication against the one commit claim.
pub(crate) struct CommitGate(AtomicU8);

#[cfg_attr(
    not(any(
        test,
        all(debug_assertions, feature = "test-support"),
        target_os = "macos"
    )),
    expect(dead_code, reason = "only Darwin arms a parent watch")
)]
impl CommitGate {
    pub(crate) const fn new() -> Self {
        Self(AtomicU8::new(OPEN))
    }

    /// Called before the watch publishes. True when the loss came before any claim.
    pub(crate) fn lose(&self) -> bool {
        self.swap(LOST)
    }

    fn claim(&self) -> bool {
        self.swap(CLAIMED)
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn lost(&self) -> bool {
        self.0.load(Ordering::Acquire) == LOST
    }

    fn swap(&self, to: u8) -> bool {
        self.0
            .compare_exchange(OPEN, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// Held by parent-bound startup after it won the commit claim.
pub(crate) struct Committed(());

#[derive(Clone)]
pub(crate) struct ShellProcess {
    pid: u32,
    owner: Arc<Owner>,
}

enum Owner {
    Native(ShellOwner),
    #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
    Fixture(Arc<AtomicU8>, CommitGate),
    #[cfg(test)]
    Watched(watch::Receiver<Verdict>, CommitGate),
}

impl std::fmt::Debug for ShellProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ShellProcess(..)")
    }
}

impl ShellProcess {
    /// A fixture's state for a process that exited with code 0; 1 is any other exit.
    #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
    pub(crate) const CLEAN: u8 = 3;
    /// A fixture's state for a process that exited asking for a fresh shell.
    #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
    pub(crate) const RESTART: u8 = 4;

    /// The shell process `pid`, as its platform owner reports it.
    pub(crate) fn native(pid: u32, owner: ShellOwner) -> Self {
        Self {
            pid,
            owner: Arc::new(Owner::Native(owner)),
        }
    }

    pub(crate) fn key_opener(&self) -> Option<platform::key_opener::KeyOpener> {
        match self.owner.as_ref() {
            Owner::Native(owner) => platform::key_opener::KeyOpener::admit(owner),
            #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
            _ => None,
        }
    }

    /// Watches this process's original parent as the shell.
    ///
    /// # Errors
    /// The watch couldn't be armed or the parent confirmed; only Darwin arms one.
    pub(crate) fn arm_parent() -> Result<Self, Unconfirmed> {
        let (pid, owner) = platform::arm_parent()?;
        Ok(Self::native(pid, owner))
    }

    /// The one commit claim: Some at most once, and never after a loss was latched.
    pub(crate) fn claim_commit(&self) -> Option<Committed> {
        match *self.owner {
            Owner::Native(ref owner) => owner
                .gate()
                .is_some_and(CommitGate::claim)
                .then_some(Committed(())),
            #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
            Owner::Fixture(_, ref gate) => gate.claim().then_some(Committed(())),
            #[cfg(test)]
            Owner::Watched(_, ref gate) => gate.claim().then_some(Committed(())),
        }
    }

    /// The current verdict, read without waiting: Err once a terminal verdict or a closed watch
    /// is visible. Without a parent watch nothing is confirmed.
    pub(crate) fn fence(&self) -> Result<(), Verdict> {
        match self.snapshot() {
            Verdict::Watching => Ok(()),
            terminal => Err(terminal),
        }
    }

    fn snapshot(&self) -> Verdict {
        match *self.owner {
            Owner::Native(ref owner) => owner.snapshot(),
            #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
            Owner::Fixture(ref state, _) => match state.load(Ordering::Acquire) {
                0 => Verdict::Watching,
                1 | Self::CLEAN => Verdict::Exited,
                _ => Verdict::Unconfirmed(Unconfirmed::Watch),
            },
            #[cfg(test)]
            Owner::Watched(ref verdict, _) => Verdict::read(verdict),
        }
    }

    pub(crate) fn loss(&self) -> Option<watch::Receiver<Verdict>> {
        match *self.owner {
            Owner::Native(ref owner) => owner.loss(),
            #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
            Owner::Fixture(..) => None,
            #[cfg(test)]
            Owner::Watched(ref verdict, _) => Some(verdict.clone()),
        }
    }

    pub(crate) fn register(&self) -> platform::Registration<'static> {
        platform::register_shell(self.pid)
    }

    pub(crate) fn exited(&self) -> io::Result<bool> {
        match *self.owner {
            Owner::Native(ref owner) => owner.exited(),
            #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
            Owner::Fixture(ref state, _) => match state.load(Ordering::Acquire) {
                0 => Ok(false),
                1 | Self::CLEAN | Self::RESTART => Ok(true),
                _ => Err(io::ErrorKind::Other.into()),
            },
            #[cfg(test)]
            Owner::Watched(..) => self.snapshot().exited(),
        }
    }

    /// The code the process exited with, read from its handle: 0 when the shell ended on purpose,
    /// [`SHELL_EXIT_RESTART`](kumochi_protocol::constants::SHELL_EXIT_RESTART) when it asked for a
    /// fresh one. None while it runs or when the code can't be read.
    pub(crate) fn exit_code(&self) -> Option<u32> {
        match *self.owner {
            Owner::Native(ref owner) => owner.exit_code(),
            #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
            Owner::Fixture(ref state, _) => match state.load(Ordering::Acquire) {
                Self::CLEAN => Some(0),
                Self::RESTART => Some(kumochi_protocol::constants::SHELL_EXIT_RESTART.into()),
                1 => Some(1),
                _ => None,
            },
            #[cfg(test)]
            Owner::Watched(..) => None,
        }
    }

    pub(crate) fn same_live_process(&self, other: &Self) -> io::Result<bool> {
        Ok(self.pid == other.pid && !other.exited()? && !self.exited()?)
    }

    #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
    pub(crate) fn fixture(pid: u32, state: Arc<AtomicU8>) -> Self {
        Self {
            pid,
            owner: Arc::new(Owner::Fixture(state, CommitGate::new())),
        }
    }

    /// A fixture whose verdict a test publishes or closes through the returned sender, the way
    /// the parent watch does.
    #[cfg(test)]
    pub(crate) fn watched(pid: u32) -> (Self, watch::Sender<Verdict>) {
        let (send, verdict) = watch::channel(Verdict::Watching);
        let owner = Arc::new(Owner::Watched(verdict, CommitGate::new()));
        (Self { pid, owner }, send)
    }

    /// Publishes a fixture verdict the way the watch thread does: the loss latch, then the value.
    /// True when the loss came before any claim.
    #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
    pub(crate) fn publish(&self, verdict: u8) -> bool {
        match *self.owner {
            Owner::Fixture(ref state, ref gate) => {
                let first = gate.lose();
                state.store(verdict, Ordering::Release);
                first
            }
            Owner::Native(_) => panic!("only a fixture publishes on demand"),
            #[cfg(test)]
            Owner::Watched(..) => panic!("only a fixture publishes on demand"),
        }
    }

    /// Publishes `verdict` to a [`ShellProcess::watched`] shell as the parent watch does: latches
    /// the gate first, then wakes every waiter. True when this latched it.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn publish_watched(&self, send: &watch::Sender<Verdict>, verdict: Verdict) -> bool {
        let first = match *self.owner {
            Owner::Watched(_, ref gate) => gate.lose(),
            Owner::Native(_) | Owner::Fixture(..) => {
                panic!("only a watched fixture publishes a verdict")
            }
        };
        send.send_replace(verdict);
        first
    }
}

#[cfg(test)]
mod tests {
    use super::{ShellProcess, Unconfirmed, Verdict, watch};
    use std::sync::atomic::AtomicU8;
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    #[test]
    fn exactly_one_of_a_racing_claim_and_loss_wins_and_neither_repeats() {
        let (mut claims, mut losses) = (0, 0);
        for _ in 0..1_000 {
            let shell = ShellProcess::fixture(7, Arc::new(AtomicU8::new(0)));
            let barrier = Barrier::new(2);
            let (claimed, lost) = std::thread::scope(|scope| {
                let claim = scope.spawn(|| {
                    barrier.wait();
                    shell.claim_commit().is_some()
                });
                barrier.wait();
                let lost = shell.publish(1);
                (claim.join().expect("the claim thread"), lost)
            });
            assert_ne!(claimed, lost, "exactly one side wins");
            assert!(
                shell.claim_commit().is_none(),
                "a claim is never repeated or late"
            );
            assert!(!shell.publish(1), "the order is decided once");
            claims += usize::from(claimed);
            losses += usize::from(lost);
        }
        assert_eq!(claims + losses, 1_000);
    }

    #[test]
    fn a_fence_admits_only_while_watching_and_keeps_its_refusal() {
        let shell = ShellProcess::fixture(7, Arc::new(AtomicU8::new(0)));
        assert!(shell.claim_commit().is_some());
        assert_eq!(shell.fence(), Ok(()));
        assert_eq!(shell.fence(), Ok(()), "a passed fence consumes nothing");
        shell.publish(1);
        assert!(shell.claim_commit().is_none());
        for _ in 0..2 {
            assert_eq!(shell.fence(), Err(Verdict::Exited), "a refusal stays");
        }
        let unconfirmed = ShellProcess::fixture(8, Arc::new(AtomicU8::new(2)));
        assert!(unconfirmed.claim_commit().is_some());
        assert_eq!(
            unconfirmed.fence(),
            Err(Verdict::Unconfirmed(Unconfirmed::Watch))
        );
    }

    #[test]
    fn only_an_ended_process_has_an_exit_code() {
        let state = |value| ShellProcess::fixture(7, Arc::new(AtomicU8::new(value)));
        assert_eq!(state(ShellProcess::CLEAN).exited().ok(), Some(true));
        assert_eq!(state(ShellProcess::RESTART).exited().ok(), Some(true));
        for (value, code) in [
            (0, None),
            (1, Some(1)),
            (2, None),
            (ShellProcess::CLEAN, Some(0)),
            (ShellProcess::RESTART, Some(76)),
        ] {
            assert_eq!(state(value).exit_code(), code, "state {value}");
        }
    }

    #[test]
    fn a_loss_before_the_claim_refuses_it_for_the_rest_of_the_process() {
        let shell = ShellProcess::fixture(7, Arc::new(AtomicU8::new(0)));
        shell.publish(1);
        for _ in 0..2 {
            assert!(shell.claim_commit().is_none());
        }
        assert_eq!(shell.fence(), Err(Verdict::Exited));
    }

    #[tokio::test]
    async fn late_receiver_sees_the_retained_terminal_value() {
        let (send, initial) = watch::channel(Verdict::Watching);
        drop(initial);
        assert_eq!(send.send_replace(Verdict::Exited), Verdict::Watching);
        let mut late = send.subscribe();
        drop(send);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), Verdict::wait(&mut late)).await,
            Ok(Verdict::Exited)
        );
    }

    #[tokio::test]
    async fn subscribing_during_publication_never_misses_the_verdict() {
        let (send, initial) = watch::channel(Verdict::Watching);
        drop(initial);
        let barrier = Barrier::new(2);
        let mut receiver = std::thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                assert_eq!(send.send_replace(Verdict::Exited), Verdict::Watching);
            });
            barrier.wait();
            send.subscribe()
        });
        drop(send);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), Verdict::wait(&mut receiver)).await,
            Ok(Verdict::Exited)
        );
    }

    #[test]
    fn a_read_keeps_a_published_verdict_and_a_closed_watch_is_unconfirmed() {
        let (send, receiver) = watch::channel(Verdict::Watching);
        assert_eq!(Verdict::read(&receiver), Verdict::Watching);
        assert_eq!(Verdict::read(&receiver).exited().ok(), Some(false));
        let (exited, published) = watch::channel(Verdict::Watching);
        exited.send_replace(Verdict::Exited);
        drop((send, exited));
        let closed = Verdict::read(&receiver);
        assert_eq!(closed, Verdict::Unconfirmed(Unconfirmed::Watch));
        assert!(
            closed.exited().is_err(),
            "an unconfirmed loss is never an exit"
        );
        assert_eq!(Verdict::read(&published), Verdict::Exited);
        assert_eq!(Verdict::read(&published).exited().ok(), Some(true));
    }

    #[tokio::test]
    async fn closed_while_watching_is_unconfirmed_and_a_fixture_has_no_watch() {
        let (send, mut receiver) = watch::channel(Verdict::Watching);
        drop(send);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), Verdict::wait(&mut receiver)).await,
            Ok(Verdict::Unconfirmed(Unconfirmed::Watch))
        );
        let detached = ShellProcess::fixture(23, Arc::new(AtomicU8::new(0)));
        assert!(detached.loss().is_none(), "a fixture has no parent watch");
    }
}
