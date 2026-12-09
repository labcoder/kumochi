use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::{EscapeAsk, EscapeLease, Front};

/// The fake system: each registration attempt's target, the registrations held now, and whether
/// it refuses.
#[derive(Default)]
struct System {
    tries: RefCell<Vec<u8>>,
    held: Cell<usize>,
    refuses: Cell<bool>,
    told: RefCell<Vec<bool>>,
}

impl System {
    fn tries(&self) -> Vec<u8> {
        self.tries.borrow().clone()
    }

    /// The refusals told since the last look.
    fn told(&self) -> Vec<bool> {
        self.told.take()
    }
}

struct Registered(Rc<System>);

impl Drop for Registered {
    fn drop(&mut self) {
        self.0.held.set(self.0.held.get() - 1);
    }
}

type Lease = EscapeLease<u8, Registered, &'static str>;

fn lease() -> (Rc<System>, Rc<Lease>) {
    let system = Rc::new(System::default());
    let (seen, told) = (Rc::clone(&system), Rc::clone(&system));
    let lease = EscapeLease::new(
        move |target| {
            seen.tries.borrow_mut().push(target);
            if seen.refuses.get() {
                return Err("refused");
            }
            seen.held.set(seen.held.get() + 1);
            Ok(Registered(Rc::clone(&seen)))
        },
        move |refused| told.told.borrow_mut().push(refused),
    );
    (system, lease)
}

#[test]
fn the_drawing_s_refusal_is_told_once_per_change_and_a_drag_s_never() {
    let (system, lease) = lease();
    system.refuses.set(true);
    lease.arm(1);
    assert!(lease.drag(2).is_none());
    assert_eq!(system.told(), [false; 0], "a refused drag alone isn't told");
    lease.draw(EscapeAsk::Hold);
    assert_eq!(system.told(), [true]);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(system.told(), [false; 0], "still refused, so nothing new");
    system.refuses.set(false);
    lease.draw(EscapeAsk::Release);
    assert_eq!(system.told(), [false]);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(
        (system.held.get(), system.told()),
        (1, vec![]),
        "a held Esc was never refused"
    );
    system.refuses.set(true);
    lease.draw(EscapeAsk::Release);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(system.told(), [true]);
    system.refuses.set(false);
    let drag = lease.drag(2).expect("Esc for the drag");
    assert_eq!(
        system.told(),
        [false],
        "the drag's registration holds the drawing's Esc too"
    );
    drop(drag);
    system.refuses.set(true);
    lease.draw(EscapeAsk::Release);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(system.told(), [true]);
    lease.disarm();
    assert_eq!(
        system.told(),
        [false],
        "the target going gives the refusal back with its Esc"
    );
}

#[test]
fn a_drawing_and_a_drag_share_one_registration() {
    let (system, lease) = lease();
    lease.draw(EscapeAsk::Hold);
    assert_eq!(
        system.tries(),
        [0_u8; 0],
        "nothing registers before the lease is armed"
    );
    lease.arm(1);
    assert_eq!((system.tries(), system.held.get()), (vec![1], 1));
    let drag = lease.drag(2).expect("a drag shares the drawing's Esc");
    assert!(lease.drag(2).is_none(), "one drag at a time");
    lease.draw(EscapeAsk::Release);
    assert_eq!(
        (system.tries(), system.held.get()),
        (vec![1], 1),
        "with the drawing cleared, the drag still holds the one registration"
    );
    drop(drag);
    assert_eq!(system.held.get(), 0, "with neither, Esc is given back");
    assert_eq!(system.tries(), [1]);
}

#[test]
fn a_drag_alone_holds_esc_until_it_drops() {
    let (system, lease) = lease();
    lease.arm(1);
    assert_eq!(
        system.tries(),
        [0_u8; 0],
        "an armed lease with no holder registers nothing"
    );
    let drag = lease.drag(2).expect("Esc for the drag");
    assert_eq!((system.tries(), system.held.get()), (vec![1], 1));
    drop(drag);
    assert_eq!(system.held.get(), 0);
    let again = lease.drag(2).expect("a later drag takes it again");
    assert_eq!((system.tries(), system.held.get()), (vec![1, 1], 1));
    drop(again);
}

#[test]
fn an_unarmed_lease_s_drag_registers_on_the_drag_s_own_target() {
    let (system, lease) = lease();
    let drag = lease.drag(7).expect("the drag arms the lease");
    assert_eq!((system.tries(), system.held.get()), (vec![7], 1));
    drop(drag);
    assert_eq!(system.held.get(), 0);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(
        (system.tries(), system.held.get()),
        (vec![7, 7], 1),
        "the drag's target stays armed for a later drawing"
    );
}

#[test]
fn a_refused_drag_gets_none_and_a_just_refused_drawing_waits_for_its_next_change() {
    let (system, lease) = lease();
    system.refuses.set(true);
    lease.arm(1);
    lease.draw(EscapeAsk::Hold);
    assert_eq!((system.tries(), system.held.get()), (vec![1], 0));
    assert!(lease.drag(2).is_none(), "a refused drag holds nothing");
    assert_eq!(
        system.tries(),
        [1, 1],
        "the drag tries once, and the drawing refused with it isn't tried again"
    );
    system.refuses.set(false);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(
        (system.tries(), system.held.get()),
        (vec![1, 1, 1], 1),
        "the drawing's next change tries again"
    );
}

#[test]
fn a_refused_drag_with_no_drawing_leaves_nothing_registered() {
    let (system, lease) = lease();
    system.refuses.set(true);
    lease.arm(1);
    assert!(lease.drag(2).is_none());
    assert_eq!((system.tries(), system.held.get()), (vec![1], 0));
    system.refuses.set(false);
    let drag = lease.drag(2).expect("a later drag tries again");
    assert_eq!((system.tries(), system.held.get()), (vec![1, 1], 1));
    drop(drag);
}

#[test]
fn disarming_gives_esc_back_and_only_a_drag_arms_it_again() {
    let (system, lease) = lease();
    lease.arm(1);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(system.held.get(), 1);
    lease.disarm();
    assert_eq!(system.held.get(), 0, "the target is going");
    lease.draw(EscapeAsk::Hold);
    assert_eq!(
        (system.tries(), system.held.get()),
        (vec![1], 0),
        "a drawing alone can't register without a target"
    );
    let drag = lease.drag(3).expect("a drag arms on its own target");
    assert_eq!((system.tries(), system.held.get()), (vec![1, 3], 1));
    lease.disarm();
    assert_eq!(system.held.get(), 0, "the target goes under the drag too");
    drop(drag);
    assert_eq!(
        system.held.get(),
        0,
        "and the drag's end gives nothing back twice"
    );
    let drag = lease.drag(3).expect("a drag arms on its own target");
    assert_eq!(system.held.get(), 1);
    drop(drag);
    assert_eq!(
        system.held.get(),
        1,
        "the drawing keeps Esc on the drag's target"
    );
    lease.arm(4);
    lease.disarm();
    lease.arm(5);
    assert_eq!(
        (system.tries(), system.held.get()),
        (vec![1, 3, 3, 5], 1),
        "re-arming with a holder in registers at once"
    );
}

#[test]
fn a_kumochi_window_in_front_takes_plain_esc_from_the_drawing() {
    let (system, lease) = lease();
    lease.arm(1);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(system.held.get(), 1);
    lease.front(Front::Ours);
    assert_eq!(system.held.get(), 0, "ours in front gets the key itself");
    lease.front(Front::Ours);
    lease.draw(EscapeAsk::Hold);
    assert_eq!(
        (system.held.get(), system.tries()),
        (0, vec![1]),
        "no try while ours is in front"
    );
    lease.front(Front::Other);
    assert_eq!(
        (system.held.get(), system.tries()),
        (1, vec![1, 1]),
        "another app in front holds it again"
    );
    lease.front(Front::Other);
    assert_eq!(system.tries(), [1, 1], "only a change registers");
    assert_eq!(system.told(), [false; 0]);
}

#[test]
fn a_drag_holds_plain_esc_whichever_window_is_in_front() {
    let (system, lease) = lease();
    lease.arm(1);
    lease.front(Front::Ours);
    let drag = lease.drag(2).expect("Esc for the drag");
    assert_eq!(system.held.get(), 1);
    lease.draw(EscapeAsk::Hold);
    drop(drag);
    assert_eq!(
        system.held.get(),
        0,
        "the drawing yields to ours in front once the drag drops"
    );
    lease.front(Front::Other);
    assert_eq!(system.held.get(), 1);
}

#[test]
fn a_refused_hold_on_leaving_kumochi_is_told_once_and_not_retried_until_the_next_change() {
    let (system, lease) = lease();
    lease.arm(1);
    lease.front(Front::Ours);
    lease.draw(EscapeAsk::Hold);
    system.refuses.set(true);
    lease.front(Front::Other);
    assert_eq!((system.tries(), system.told()), (vec![1], vec![true]));
    lease.front(Front::Other);
    assert_eq!(
        (system.tries(), system.told()),
        (vec![1], vec![]),
        "the same front tries nothing"
    );
    lease.front(Front::Ours);
    assert_eq!(system.told(), [false], "ours in front doesn't need it");
    system.refuses.set(false);
    lease.front(Front::Other);
    assert_eq!(
        (system.held.get(), system.tries(), system.told()),
        (1, vec![1, 1], vec![])
    );
}

#[test]
fn a_press_queued_behind_a_drag_s_give_back_never_counts_until_esc_is_held_again() {
    let (system, lease) = lease();
    lease.arm(1);
    assert!(lease.press_counts(), "nothing has given Esc back");
    lease.draw(EscapeAsk::Hold);
    lease.front(Front::Ours);
    assert_eq!(system.held.get(), 0);
    assert!(
        lease.press_counts(),
        "a drawing's give-back keeps its queued press"
    );
    let drag = lease.drag(1).expect("Esc for the drag");
    drop(drag);
    assert_eq!(system.held.get(), 0);
    assert!(!lease.press_counts(), "the drag that held it has ended");
    lease.front(Front::Other);
    assert!(lease.press_counts(), "held again");
    lease.front(Front::Ours);
    assert!(lease.press_counts(), "the drawing gave it back last");
    lease.front(Front::Other);
    let drag = lease.drag(1).expect("Esc for a drag over the drawing");
    drop(drag);
    assert_eq!(system.held.get(), 1, "the drawing still holds it");
    assert!(lease.press_counts());
}
