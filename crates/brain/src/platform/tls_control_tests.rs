use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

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
async fn a_closed_cut_or_cancelled_download_ends_the_wait_and_refuses_polls() {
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
    tokio::time::timeout(Duration::from_secs(5), control.until_cancelled())
        .await
        .unwrap();

    let (cancel, download) = watch::channel(false);
    let control = connect_scope(by, Some(&download), async { Control::current() })
        .await
        .unwrap();
    assert!(!control.cancelled());
    let waiting = control.until_cancelled();
    cancel.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap();
    assert!(control.cancelled());
    assert_eq!(
        control.with(|| Ok(1)).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
}
