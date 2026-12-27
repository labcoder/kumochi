use std::path::Path;

use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient, ThreadId};

use super::super::{Fit, Refusal, SealError, Unread, sealed_for_tests, sealed_of};
use super::*;
use crate::custody::Custody;

const TASK: SlotKey = SlotKey::Task(ThreadId(3));

fn model(slug: &str) -> Recipient {
    Recipient::Known(ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new(slug).expect("a slug"),
    })
}

/// The box shows `slot`, whose model is `to`.
fn at(slot: SlotKey, to: Recipient) -> Context {
    Context {
        pair: Some(1),
        account: 0,
        key: SavedKey::Unknown,
        shown: Some(slot),
        to,
    }
}

fn now() -> Context {
    at(SlotKey::Kumo, model("a"))
}

#[cfg(target_os = "macos")]
#[test]
fn the_jpeg_sealed_from_a_single_read_is_exactly_the_one_sent() {
    use std::time::Instant;

    use kumochi_attach_seal::worker::{read_reply_in, serve, write_request};
    use kumochi_protocol::message::{DataToBrain, Incarnation, ScreenChoice};

    use crate::attach::{SEAL_TIME, intake, worker::excluded};
    use crate::link::{LinkHandle, Session};
    use crate::worker::Stop;

    let dir = crate::scratch::dir("picked-gif");
    let path = dir.canonicalize().unwrap().join("picture.gif");
    let gif =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
    std::fs::write(&path, gif).unwrap();
    let mut images = Attachments::default();
    let slot = SlotKey::Kumo;
    let id = images.pick(slot, None, &now()).unwrap();
    let ask = images.picked(id, Picked::File(&path), &now()).unwrap();
    let stop = Stop {
        deadline: Instant::now() + SEAL_TIME,
        cancel: ask.cancel,
    };
    let input = intake::load(&path, &stop).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(&*input, gif);

    let mut request = Vec::new();
    write_request(&mut request, ask.fit, &input).unwrap();
    let mut reply = Vec::new();
    serve(&mut request.as_slice(), &mut reply).unwrap();
    let sealed = read_reply_in(&mut reply.as_slice(), ask.fit, excluded)
        .unwrap()
        .unwrap();
    let jpeg = sealed.jpeg().to_vec();
    assert!(jpeg.starts_with(&[0xff, 0xd8]));
    images.sealed(id, Ok(sealed));

    let (link, wire) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let submit = |to| DataToBrain::TextSubmit {
        turn: 7,
        screen: ScreenChoice::Attached(to),
        thread: None,
        text: "look".into(),
    };
    images
        .send(slot, &now(), |to, image| {
            link.send_attached(&session, submit(to), vec![image])
                .map_err(|(why, mut back)| (why, back.pop().unwrap()))
        })
        .unwrap()
        .unwrap();
    let sent: Vec<_> = std::iter::from_fn(|| wire.try_recv().ok()).collect();
    let [
        DataToBrain::ImageBegin { turn: 7, lens },
        DataToBrain::ImageChunk { turn: 7, bytes },
        last,
    ] = sent.as_slice()
    else {
        panic!("one small JPEG and its submit");
    };
    assert_eq!(lens, &[u32::try_from(jpeg.len()).unwrap()]);
    assert_eq!(bytes.0.as_slice(), jpeg);
    let Recipient::Known(to) = now().to else {
        unreachable!();
    };
    assert_eq!(*last, submit(to));
    assert!(images.shown(slot).is_none());
}

/// Mutation: images are offered whatever the system can cap.
#[test]
fn images_are_offered_only_where_the_sealing_worker_can_be_capped() {
    assert_eq!(
        Attachments::default().offered(),
        crate::platform::CAPS_WORKERS
    );
}

/// Picks a file for `now`'s conversation, whose image is being prepared.
fn picked(a: &mut Attachments, now: &Context) -> AttachId {
    let slot = now.shown.expect("a box");
    let over = a.shown(slot).map(|(id, _)| id);
    let id = a.pick(slot, over, now).expect("a file window");
    let file = Picked::File(Path::new("/home/me/secret-plans/chart.png"));
    assert_eq!(
        a.picked(id, file, now).map(|ask| ask.fit),
        Some(Fit::Default)
    );
    id
}

fn ready(a: &mut Attachments, now: &Context) -> AttachId {
    let id = picked(a, now);
    a.sealed(id, Ok(sealed_for_tests()));
    id
}

fn blocked(a: &Attachments, slot: SlotKey) -> Option<Blocked> {
    match a.shown(slot) {
        Some((_, Shown::Blocked(why))) => Some(why),
        _ => None,
    }
}

const GONE: Press = Press::Kept(Text::AttachChoose);
const WAITS: Press = Press::Kept(Text::AttachNotReady);
const CHOOSING: Press = Press::Kept(Text::AttachPicking);

/// An image that would take the held bytes past the cap is refused, one that just fits isn't, and
/// no conversation loses the image it holds. Mutations: allow one byte more; drop the oldest.
#[test]
fn an_image_past_the_held_cap_is_refused_and_none_is_dropped() {
    const LARGEST: usize = 2 * 1024 * 1024;
    let slot = |n| SlotKey::Task(ThreadId(n));
    let sealed = |len: usize| sealed_of(&vec![0; len]);
    let hold = |a: &mut Attachments, n, len| {
        let id = picked(a, &at(slot(n), model("a")));
        a.sealed(id, Ok(sealed(len)));
    };
    let mut a = Attachments::default();
    for n in 1..=23 {
        hold(&mut a, n, LARGEST);
    }
    hold(&mut a, 24, LARGEST - 3);
    hold(&mut a, 25, 4);
    assert_eq!(blocked(&a, slot(25)), Some(Blocked::Full));
    assert_eq!(Blocked::Full.text(), Text::AttachFailed);
    hold(&mut a, 25, 3);
    for n in 1..=25 {
        let press = a.press(slot(n), &at(slot(n), model("a")));
        assert_eq!(press, Press::Attached, "{n}");
    }
    assert!(a.remove(slot(1), a.shown(slot(1)).expect("held").0));
    hold(&mut a, 26, LARGEST);
    assert_eq!(blocked(&a, slot(26)), None, "room came back");
}

/// Mutation: let a press go plain while the image is prepared or was refused.
#[test]
fn only_a_ready_image_goes_and_only_no_image_goes_plain() {
    let mut a = Attachments::default();
    assert_eq!(a.press(SlotKey::Kumo, &now()), Press::Plain);
    let id = picked(&mut a, &now());
    assert_eq!(a.press(SlotKey::Kumo, &now()), WAITS);
    assert!(!goes(&mut a, &now()));
    a.sealed(id, Ok(sealed_for_tests()));
    assert_eq!(a.press(SlotKey::Kumo, &now()), Press::Attached);
    assert_eq!(a.press(TASK, &now()), Press::Plain, "another conversation");
    let sent = a.send(SlotKey::Kumo, &now(), |to, image| {
        Ok::<_, ((), _)>((Recipient::Known(to), image.jpeg().len()))
    });
    assert_eq!(sent, Some(Ok((model("a"), 3))));
    assert_eq!(a.shown(SlotKey::Kumo), None, "the shell keeps no copy");

    let id = picked(&mut a, &now());
    a.sealed(id, Err(SealError::Lost));
    assert_eq!(a.press(SlotKey::Kumo, &now()), GONE);
}

/// Whether a write of Kumo's image is offered it.
fn goes(a: &mut Attachments, now: &Context) -> bool {
    a.send(SlotKey::Kumo, now, |_, _| Ok::<_, ((), _)>(()))
        .is_some()
}

/// Mutations: drop the image a write gives back; give it a new id.
#[test]
fn an_image_its_write_gives_back_stays_as_it_was() {
    let mut a = Attachments::default();
    ready(&mut a, &now());
    let id = a.shown(SlotKey::Kumo).map(|(id, _)| id);
    let refused = a.send(SlotKey::Kumo, &now(), |_, image| {
        Err::<(), _>(("busy", image))
    });
    assert_eq!(refused, Some(Err("busy")));
    let Some((again, Shown::Ready(name))) = a.shown(SlotKey::Kumo) else {
        panic!("it stays ready");
    };
    assert_eq!((Some(again), name.as_str()), (id, "chart.png"));
    assert!(goes(&mut a, &now()));
}

/// Mutations: compare the connection kind only; leave the pair or the account out of the binding.
#[test]
fn a_new_pair_account_or_model_wipes_the_image_and_keeps_the_words_waiting() {
    let away = |change: fn(&mut Context)| {
        let mut now = now();
        change(&mut now);
        now
    };
    for (now_is, why) in [
        (away(|now| now.pair = Some(2)), Removed::Reconnected),
        (away(|now| now.pair = None), Removed::Reconnected),
        (away(|now| now.account = 1), Removed::Changed),
        (away(|now| now.to = model("b")), Removed::Changed),
        (away(|now| now.to = Recipient::Missing), Removed::Changed),
        (away(|now| now.to = Recipient::TextOnly), Removed::Changed),
    ] {
        for prepared in [true, false] {
            let mut a = Attachments::default();
            let id = picked(&mut a, &now());
            if prepared {
                a.sealed(id, Ok(sealed_for_tests()));
                assert_eq!(a.press(SlotKey::Kumo, &now_is), GONE, "before any settle");
                assert!(!goes(&mut a, &now_is));
            }
            assert_eq!(a.settle(&now_is, |_| true), [SlotKey::Kumo]);
            assert_eq!(blocked(&a, SlotKey::Kumo), Some(Blocked::Removed(why)));
            a.sealed(id, Ok(sealed_for_tests()));
            assert_eq!(a.press(SlotKey::Kumo, &now()), GONE, "it never comes back");
            assert_eq!(a.settle(&now_is, |_| true), [], "wiped once");
        }
    }
}

/// An account change wipes every conversation's image, shown or not. Mutation: check only the
/// shown one's account.
#[test]
fn an_account_change_wipes_the_images_no_box_shows() {
    let mut a = Attachments::default();
    ready(&mut a, &now());
    ready(&mut a, &at(TASK, model("b")));
    let changed = Context {
        account: 1,
        ..now()
    };
    assert_eq!(a.settle(&changed, |_| true), [SlotKey::Kumo, TASK]);
}

/// A key check that finds the same key, or hasn't said, keeps every image; one that finds another or
/// none wipes the ones that key was for, shown or not. Mutations: wipe while the key is unknown;
/// leave the key out of the binding; wipe another connection's too.
#[test]
fn only_another_key_wipes_the_images_picked_for_one() {
    let sonnet = Recipient::Known(ScreenRecipient {
        connection: ConnectionKind::AnthropicKey,
        slug: ModelSlug::new("sonnet").expect("a slug"),
    });
    let named = |key, slot, to: &Recipient| Context {
        key,
        ..at(slot, to.clone())
    };
    let first = SavedKey::At(1);
    for (key, wiped) in [
        (first, false),
        (SavedKey::Unknown, false),
        (SavedKey::At(2), true),
        (SavedKey::Missing, true),
    ] {
        let mut a = Attachments::default();
        ready(&mut a, &named(first, TASK, &sonnet));
        ready(&mut a, &named(first, SlotKey::Kumo, &model("a")));
        let now = named(key, SlotKey::Kumo, &model("a"));
        let expected: &[SlotKey] = if wiped { &[TASK] } else { &[] };
        assert_eq!(a.settle(&now, |_| true), expected, "{key:?}");
        assert_eq!(a.press(SlotKey::Kumo, &now), Press::Attached);
    }
}

/// Mutations: treat an unknown model as unchanged; treat it as a change.
#[test]
fn an_unknown_model_holds_the_image_until_it_is_known_again() {
    let mut a = Attachments::default();
    ready(&mut a, &now());
    let unknown = at(SlotKey::Kumo, Recipient::Unknown);
    assert_eq!(a.settle(&unknown, |_| true), []);
    assert_eq!(a.press(SlotKey::Kumo, &unknown), WAITS);
    assert!(!goes(&mut a, &unknown));
    assert_eq!(a.press(SlotKey::Kumo, &now()), Press::Attached);

    // Another conversation's model says nothing of this one's.
    let elsewhere = at(TASK, model("b"));
    assert_eq!(a.settle(&elsewhere, |_| true), []);
    assert_eq!(a.press(SlotKey::Kumo, &elsewhere), WAITS);
    assert_eq!(a.press(SlotKey::Kumo, &now()), Press::Attached);
}

/// Mutations: ignore the id a button carries, or a late seal's.
#[test]
fn an_action_or_result_for_an_older_image_changes_nothing() {
    let mut a = Attachments::default();
    let old = picked(&mut a, &now());
    assert!(a.remove(SlotKey::Kumo, old));
    let new = picked(&mut a, &now());
    a.sealed(old, Ok(sealed_for_tests()));
    assert_eq!(
        a.press(SlotKey::Kumo, &now()),
        WAITS,
        "the new one isn't ready"
    );
    assert!(!a.remove(SlotKey::Kumo, old));
    assert!(!a.remove(TASK, new), "another conversation's");
    assert_eq!(a.pick(SlotKey::Kumo, Some(old), &now()), None);
    assert_eq!(a.pick(SlotKey::Kumo, None, &now()), None);
    assert!(a.remove(SlotKey::Kumo, new));
    a.sealed(new, Ok(sealed_for_tests()));
    assert_eq!(a.press(SlotKey::Kumo, &now()), Press::Plain);
}

#[test]
fn a_file_window_changes_nothing_until_it_gives_a_file() {
    let mut a = Attachments::default();
    let held = ready(&mut a, &now());
    let id = a.pick(SlotKey::Kumo, Some(held), &now()).expect("a window");
    assert_eq!(
        a.pick(SlotKey::Kumo, Some(held), &now()),
        None,
        "one window at a time"
    );
    assert_eq!(a.press(SlotKey::Kumo, &now()), CHOOSING);
    let task = at(TASK, model("a"));
    assert_eq!(a.press(TASK, &task), Press::Plain, "another's words go");
    assert_eq!(
        a.picked(id, Picked::Cancelled, &now()).map(|ask| ask.fit),
        None
    );
    assert_eq!(a.press(SlotKey::Kumo, &now()), Press::Attached);

    let id = a.pick(SlotKey::Kumo, Some(held), &now()).expect("a window");
    assert_eq!(
        a.picked(id, Picked::Failed, &now()).map(|ask| ask.fit),
        None
    );
    assert_eq!(blocked(&a, SlotKey::Kumo), Some(Blocked::Window));
    for to in [Recipient::Unknown, Recipient::Missing, Recipient::TextOnly] {
        let mut a = Attachments::default();
        assert_eq!(a.pick(SlotKey::Kumo, None, &at(SlotKey::Kumo, to)), None);
    }
}

/// A change seen while the window was open counts even if the model is unknown or back by its answer;
/// an unknown model alone doesn't. Mutations: read a file picked for a model that changed under the
/// window; forget a change once it's past; take an unknown model for a change.
#[test]
fn a_file_picked_for_a_model_or_conversation_that_went_is_not_read() {
    let file = Picked::File(Path::new("chart.png"));
    let (unknown, back) = (at(SlotKey::Kumo, Recipient::Unknown), now());
    let changed = [
        at(SlotKey::Kumo, model("b")),
        Context {
            account: 1,
            ..now()
        },
    ];
    for (between, answered) in changed.iter().flat_map(|c| [(c, &unknown), (c, &back)]) {
        let mut a = Attachments::default();
        let id = a.pick(SlotKey::Kumo, None, &now()).expect("a window");
        assert_eq!(a.settle(between, |_| true), []);
        assert_eq!(a.settle(answered, |_| true), []);
        assert!(a.picking(), "the window stays until its answer");
        assert_eq!(a.picked(id, file, answered).map(|ask| ask.fit), None);
        let gone = Some(Blocked::Removed(Removed::Changed));
        assert_eq!(blocked(&a, SlotKey::Kumo), gone);
    }
    let mut a = Attachments::default();
    let id = a.pick(SlotKey::Kumo, None, &now()).expect("a window");
    assert_eq!(a.settle(&unknown, |_| true), []);
    let fit = a.picked(id, file, &now()).map(|ask| ask.fit);
    assert_eq!(fit, Some(Fit::Default));

    let mut a = Attachments::default();
    let id = a.pick(SlotKey::Kumo, None, &now()).expect("a window");
    assert_eq!(
        a.picked(id, file, &at(SlotKey::Kumo, model("b")))
            .map(|ask| ask.fit),
        None
    );
    assert_eq!(
        blocked(&a, SlotKey::Kumo),
        Some(Blocked::Removed(Removed::Changed))
    );

    let mut a = Attachments::default();
    let id = a.pick(SlotKey::Kumo, None, &now()).expect("a window");
    assert_eq!(a.settle(&now(), |_| false), []);
    assert_eq!(a.picked(id, file, &now()).map(|ask| ask.fit), None);
    assert_eq!(a.shown(SlotKey::Kumo), None);
}

/// Mutations: skip `moved`; keep an entry whose conversation is gone.
#[test]
fn an_image_follows_its_draft_to_its_task_and_ends_with_it() {
    let new = Custody::default().new_draft();
    let mut a = Attachments::default();
    ready(&mut a, &at(new, model("a")));
    let id = a.pick(new, a.shown(new).map(|(id, _)| id), &at(new, model("a")));
    a.moved(new, TASK);
    assert_eq!(a.press(new, &at(new, model("a"))), Press::Plain);
    assert!(matches!(a.shown(TASK), Some((_, Shown::Ready(_)))));
    assert_eq!(
        a.press(TASK, &at(TASK, model("a"))),
        CHOOSING,
        "its window too"
    );
    let file = Picked::File(Path::new("other.png"));
    let fit = a
        .picked(id.expect("a window"), file, &at(TASK, model("a")))
        .map(|ask| ask.fit);
    assert_eq!(fit, Some(Fit::Default));
    assert_eq!(a.press(TASK, &at(TASK, model("a"))), WAITS, "it moved too");
    a.moved(TASK, new);
    assert!(a.shown(new).is_some());
    assert_eq!(a.settle(&at(new, model("a")), |_| false), []);
    assert_eq!(a.shown(new), None);
}

#[test]
fn words_that_came_back_wait_for_a_choice_unless_a_newer_image_is_held() {
    let mut a = Attachments::default();
    a.came_back(SlotKey::Kumo);
    assert_eq!(a.press(SlotKey::Kumo, &now()), GONE);
    let (id, _) = a.shown(SlotKey::Kumo).expect("a line");
    assert!(a.remove(SlotKey::Kumo, id), "Continue without it");
    assert_eq!(a.press(SlotKey::Kumo, &now()), Press::Plain);
    ready(&mut a, &now());
    a.came_back(SlotKey::Kumo);
    assert_eq!(a.press(SlotKey::Kumo, &now()), Press::Attached);
}

#[test]
fn claude_code_gets_its_own_fit() {
    let to = Recipient::Known(ScreenRecipient {
        connection: ConnectionKind::ClaudeCode,
        slug: ModelSlug::new("a").expect("a slug"),
    });
    let now = at(SlotKey::Kumo, to);
    let mut a = Attachments::default();
    let id = a.pick(SlotKey::Kumo, None, &now).expect("a window");
    let file = Picked::File(Path::new("chart.png"));
    assert_eq!(
        a.picked(id, file, &now).map(|ask| ask.fit),
        Some(Fit::ClaudeCode)
    );
}

#[test]
fn every_refusal_says_what_would_help() {
    use Refusal::*;
    let refused = |why| Blocked::Refused(why).text();
    assert_eq!(
        [
            InputTooLarge,
            UnsupportedFormat,
            Dimensions,
            Decode,
            Encode,
            OutputTooLarge
        ]
        .map(|why| refused(SealError::Refused(why))),
        [
            Text::AttachTooLarge,
            Text::AttachNotAnImage,
            Text::AttachTooManyPixels,
            Text::AttachDamaged,
            Text::AttachFailed,
            Text::AttachFailed,
        ]
    );
    assert_eq!(
        [
            Unread::Missing,
            Unread::NotHere,
            Unread::NotAFile,
            Unread::Linked,
            Unread::InUse,
            Unread::Denied,
            Unread::Changed,
            Unread::Failed,
        ]
        .map(|why| refused(SealError::Unreadable(why))),
        [
            Text::AttachMissing,
            Text::AttachNotHere,
            Text::AttachNotAnImage,
            Text::AttachFailed,
            Text::AttachInUse,
            Text::AttachDenied,
            Text::AttachFailed,
            Text::AttachFailed,
        ]
    );
    assert_eq!(
        [
            SealError::Busy,
            SealError::Unavailable,
            SealError::Lost,
            SealError::TimedOut,
            SealError::Cancelled
        ]
        .map(refused),
        [
            Text::AttachBusy,
            Text::AttachFailed,
            Text::AttachFailed,
            Text::AttachFailed,
            Text::AttachFailed
        ]
    );
    assert_eq!(Blocked::Window.text(), Text::AttachFailed);
}

#[test]
fn a_label_drops_the_folder_and_characters_that_disguise_a_name() {
    let label = |path: &str| FileLabel::of(Path::new(path)).as_str().to_owned();
    assert_eq!(label("/home/me/plans/chart one.png"), "chart one.png");
    assert_eq!(
        label("a\u{202e}gnp.exe\n\u{2066}b\u{200f}.png"),
        "agnp.exeb.png"
    );
    assert_eq!(label("/"), "");
}

#[test]
fn no_debug_prints_a_name_a_path_or_an_images_bytes() {
    let mut a = Attachments::default();
    let id = picked(&mut a, &now());
    let preparing = format!("{a:?} {:?}", a.shown(SlotKey::Kumo));
    a.sealed(id, Ok(sealed_for_tests()));
    let ready = format!("{a:?} {:?}", a.shown(SlotKey::Kumo));
    for shown in [preparing, ready] {
        for secret in ["chart", "secret", "99, 104, 97", "255, 216"] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
    }
}

/// Whatever takes an image that is still being sealed cancels its seal; one that finished isn't.
/// Mutation: hold the cancel without ending it.
#[test]
fn an_image_that_goes_while_it_is_sealed_cancels_its_seal() {
    let sealing = |a: &mut Attachments| {
        let id = a.pick(SlotKey::Kumo, None, &now()).expect("a window");
        let file = Picked::File(Path::new("chart.png"));
        let ask = a.picked(id, file, &now()).expect("a file to seal");
        (id, ask.cancel)
    };
    let signed_out = Context {
        account: 1,
        ..now()
    };
    let takes: [fn(&mut Attachments, AttachId, &Context); 4] = [
        |a, id, _| assert!(a.remove(SlotKey::Kumo, id)),
        |a, _, signed_out| assert_eq!(a.settle(signed_out, |_| true), [SlotKey::Kumo]),
        |a, _, _| assert_eq!(a.settle(&now(), |_| false), []),
        |a, _, _| drop(std::mem::take(a)),
    ];
    for (n, take) in takes.into_iter().enumerate() {
        let mut a = Attachments::default();
        let (id, cancel) = sealing(&mut a);
        assert_eq!(a.settle(&now(), |_| true), []);
        assert!(
            !cancel.cancelled(),
            "{n}: it goes on while the image stands"
        );
        take(&mut a, id, &signed_out);
        assert!(cancel.cancelled(), "{n}");
    }
}

/// Mutations: say yes with no pair, or while one is prepared, here or in another conversation.
#[test]
fn a_picture_can_be_picked_only_for_a_known_model_that_takes_one() {
    let mut a = Attachments::default();
    assert_eq!(a.pickable(&now()), Ok(()));
    let offline = Context {
        pair: None,
        ..at(SlotKey::Kumo, Recipient::Unknown)
    };
    assert_eq!(a.pickable(&offline), Err(NoPick::Offline));
    for (to, why) in [
        (Recipient::Unknown, NoPick::ModelUnknown),
        (Recipient::Missing, NoPick::NoModel),
        (Recipient::TextOnly, NoPick::TextOnly),
    ] {
        assert_eq!(a.pickable(&at(SlotKey::Kumo, to)), Err(why));
    }
    let id = picked(&mut a, &now());
    assert_eq!(a.pickable(&now()), Err(NoPick::Preparing));
    assert_eq!(a.pick(SlotKey::Kumo, Some(id), &now()), None);
    let task = at(TASK, model("a"));
    assert_eq!(a.pickable(&task), Err(NoPick::Preparing), "one in the app");
    assert_eq!(a.pick(TASK, None, &task), None);
    a.sealed(id, Ok(sealed_for_tests()));
    assert_eq!(a.pickable(&now()), Ok(()));
    assert_eq!(a.pickable(&task), Ok(()));
    let id = picked(&mut a, &now());
    assert_eq!(a.pickable(&task), Err(NoPick::Preparing));
    assert!(a.remove(SlotKey::Kumo, id));
    assert_eq!(a.pickable(&task), Ok(()));
}
