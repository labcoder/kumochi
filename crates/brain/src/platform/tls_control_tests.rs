use std::future::poll_fn;
use std::io;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{oneshot, watch};
use tokio::time::{Instant, timeout};

use super::{ConnectCut, Control, connect_owned_scope, connect_scope, connect_with_cut};

const CAP: Duration = Duration::from_secs(3600);

fn kind<T>(result: io::Result<T>) -> Option<io::ErrorKind> {
    result.err().map(|error| error.kind())
}

#[tokio::test]
async fn nested_scopes_keep_the_earliest_deadline_and_refuse_without_one() {
    assert_eq!(
        kind(Control::current()),
        Some(io::ErrorKind::PermissionDenied)
    );
    let early = Instant::now() + Duration::from_secs(5);
    let late = early + Duration::from_secs(5);
    for (outer, inner) in [(late, early), (early, late)] {
        let deadline = connect_scope(outer, None, async {
            connect_scope(inner, None, async { Control::current() }).await
        })
        .await
        .map(|control| control.deadline(CAP));
        assert_eq!(deadline.ok(), Some(early.into_std()));
    }
    let stop = Arc::new(ConnectCut::default());
    let unbounded = connect_owned_scope(None, &stop, async { Control::current() }).await;
    assert_eq!(kind(unbounded), Some(io::ErrorKind::PermissionDenied));
}

#[tokio::test]
async fn scopes_that_disagree_on_the_cancel_or_repeat_a_cut_refuse_the_control() {
    let by = Instant::now() + Duration::from_secs(5);
    let (_first, first) = watch::channel(false);
    let (_second, second) = watch::channel(false);
    let nested = |outer: watch::Receiver<bool>, inner: watch::Receiver<bool>| async move {
        connect_scope(by, Some(&outer), async {
            connect_scope(by, Some(&inner), async { Control::current() }).await
        })
        .await
    };
    let disagree = nested(first.clone(), second).await;
    assert_eq!(kind(disagree), Some(io::ErrorKind::PermissionDenied));
    let same = nested(first.clone(), first).await;
    assert_eq!(kind(same), None);

    let stop = Arc::new(ConnectCut::default());
    let repeated = connect_owned_scope(Some(by), &stop, async {
        connect_owned_scope(Some(by), &stop, async { Control::current() }).await
    })
    .await;
    assert_eq!(kind(repeated), Some(io::ErrorKind::PermissionDenied));
}

#[tokio::test]
async fn a_repeated_or_fourth_cut_refuses_the_connect() {
    let by = Instant::now() + Duration::from_secs(5);
    let cuts: [Arc<ConnectCut>; 4] = Default::default();
    let ran = connect_with_cut(Arc::clone(&cuts[0]), async { Ok(7) }).await;
    assert_eq!(ran.unwrap(), 7);

    let repeated = connect_owned_scope(Some(by), &cuts[0], async {
        connect_with_cut(Arc::clone(&cuts[0]), async { Ok(()) }).await
    })
    .await;
    assert_eq!(repeated.unwrap_err().kind(), io::ErrorKind::Interrupted);

    let third = connect_owned_scope(Some(by), &cuts[0], async {
        connect_with_cut(Arc::clone(&cuts[1]), async {
            connect_with_cut(Arc::clone(&cuts[2]), async { Ok(3) }).await
        })
        .await
    })
    .await;
    assert_eq!(third.unwrap(), 3);

    let fourth = connect_owned_scope(Some(by), &cuts[0], async {
        connect_with_cut(Arc::clone(&cuts[1]), async {
            connect_with_cut(Arc::clone(&cuts[2]), async {
                connect_with_cut(Arc::clone(&cuts[3]), async { Ok(4) }).await
            })
            .await
        })
        .await
    })
    .await;
    assert_eq!(fourth.unwrap_err().kind(), io::ErrorKind::Interrupted);
}

#[tokio::test]
async fn a_closed_cut_refuses_polls_and_ends_the_wait_at_once() {
    let by = Instant::now() + Duration::from_secs(5);
    let stop = Arc::new(ConnectCut::default());
    let control = Control::fixture(by.into_std(), Arc::clone(&stop));
    assert_eq!(control.deadline(CAP), by.into_std());
    assert!(!control.cancelled());
    assert_eq!(control.with(|| Ok(1)).unwrap(), 1);
    stop.close();
    assert!(control.cancelled());
    assert_eq!(
        control.with(|| Ok(1)).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    timeout(Duration::from_secs(5), control.until_cancelled())
        .await
        .unwrap();
}

#[tokio::test]
async fn closing_a_cut_wakes_a_pending_wait() {
    let by = Instant::now() + Duration::from_secs(5);
    let stop = Arc::new(ConnectCut::default());
    let control = Control::fixture(by.into_std(), Arc::clone(&stop));
    let control = woken_by(control, || stop.close()).await;
    assert_eq!(
        control.with(|| Ok(1)).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
}

#[tokio::test]
async fn cancelling_the_download_wakes_a_pending_wait() {
    let by = Instant::now() + Duration::from_secs(5);
    let (cancel, download) = watch::channel(false);
    let control = connect_scope(by, Some(&download), async { Control::current() })
        .await
        .unwrap();
    let control = woken_by(control, || cancel.send(true).unwrap()).await;
    assert_eq!(
        control.with(|| Ok(1)).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
}

/// Cancels only once a task's wait has returned Pending, then bounds the join.
async fn woken_by(control: Control, cancel: impl FnOnce()) -> Control {
    assert!(!control.cancelled());
    let (registered, pending) = oneshot::channel();
    let mut registered = Some(registered);
    let task = tokio::spawn(async move {
        {
            let mut waiting = pin!(control.until_cancelled());
            poll_fn(|cx| {
                let result = waiting.as_mut().poll(cx);
                if result.is_pending()
                    && let Some(registered) = registered.take()
                {
                    registered.send(()).unwrap();
                }
                result
            })
            .await;
        }
        control
    });
    pending.await.unwrap();
    cancel();
    let control = timeout(Duration::from_secs(5), task)
        .await
        .expect("cancelling wakes the pending wait")
        .unwrap();
    assert!(control.cancelled());
    control
}
