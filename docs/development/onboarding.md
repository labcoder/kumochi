# Onboarding

The brain decides whether onboarding is owed and remembers which steps were completed (see
[settings](settings.md)); the shell keeps nothing durable. GPUI opens the welcome under the
dock, then asks for the user's name, an account connection and the shortcut.

## NativeShell: Welcome

An accepted ordinary `SettingsView` with `onboarded: false` opens the 440 × 620-point Welcome window
on the first incomplete page: Language, Greeting, Your name, Connect, Permissions (when the host
has a usable grant row), Voice, Shortcut, then Ready.
English is the only language choice. Both name fields use the validated settings save.
Continue waits for a pending name save and leaves a refused edit on its page. Connect uses
the Settings rows, with no Disconnect
authority and no new sign-in flow. Shortcut shares the focused editor and practice control;
its screen notice does not enable capture in a build that cannot send it. Voice uses the
Settings Voice rows in Welcome mode: the choices, microphone and sample stay, but no model
Install, Retry or Remove is offered, so Welcome never starts a download or deletes a model; Load
model and Cancel voice setup remain. The shell refuses Install, Retry and Remove from the Welcome host as well
(`SettingsHost::offers`), whatever the page sends. Welcome keeps one window across its pages, so
every way off Voice (`Shell::show`) stops the sample, ends Welcome's microphone check and retires
the device observation or privacy launch that page started; a later visit can't inherit it. The
check ([voice.md](voice.md#welcomes-microphone-check)) opens only on a press of **Check
microphone**, and Kumo above the Voice page listens with it, its light following the level.

### Welcome at large text sizes

Each page puts its heading and content in one scroll body. Navigation stays outside it and
wraps when the buttons do not fit on one row. At ordinary sizes the heading, content and
footer open in their original positions; the heading can now scroll away with the body.
When space is tight, gaps between sections shrink before the non-name bodies lose the room
for a heading line and keyboard focus clearance. At larger text sizes, long Connect and
microphone action labels wrap, and Voice places microphone controls below their labels
instead of widening the body.

Greeting and Your name reserve room for the measured editor and its focus outline; the outline
gutter and NativeShell's focus margin round outward to whole device pixels. The body reveals
the editor on entry so it can mount and take its usual initial focus. A reflow reveals it only
if it still holds focus and its padded box no longer fits in view. Scrolling alone never pulls
the page back to the editor. If an edit rewraps Greeting's personalized heading during a native
keyboard reveal, the pending destination can still leave the editor's edge clipped; the app
does not chase that destination.

### Welcome motion

Language keeps the existing introduction order: Kumo first appears in “Hi, I’m Kumo.”
Greeting has the largest cloud: its 176 × 96-point slot at the default size gives the
painted cloud about 140 points of width, roughly 37% of the content. At 416 points tall or
less, the slot stays at 116 × 64 points so the art does not add scrolling near the compact
layout. Large text uses that same compact slot
so Kumo takes no more vertical space at minimum size or with large text than before. The
plain guide grows from 96 to 112 points wide within the existing 64-point row.

| Change | Motion | Reduced motion |
| --- | --- | --- |
| A page with Kumo arrives (including Back or resume) | Only the cloud settles from 90% to full size in 240 ms, ease-out, once per keyed page visit. On Voice the first shaded frame or the first plain fallback starts the cue; replacing the fallback does not replay it. | Full size when the art appears; switching on reduced motion finishes an in-flight settle. |
| Kumo guides the next action | After settling, Greeting holds a downward glance toward the name field, and the smaller plain guide looks toward the name field or down and right toward the primary footer button. Only the eyes move for the glance, holding for about 720 ms. Every third idle blink is followed by another glance. | No glance or arch. |
| Greeting and the small plain guide are idle | Kumo rises up to three points and eases back in short bursts. The eyes blink for 160 ms, at varied intervals of three to six seconds. One timer waits for the next cue; native animation bindings move the art without running the component each frame. The float requests 24 frames per second on backends that honor a rate hint. | No float or blink. |
| The microphone check starts or stops | The existing Kumo presenter shows Listening or Ready. Listening follows the check’s level; Ready has no repeating idle blink here. | Still Listening or Ready pose, without level animation. |
| The brain accepts a finish Ready asked for | Ready's Kumo drifts 28 points toward the dock's saved place on each axis, shrinks to 60% and fades out in 240 ms, ease-in. The page and the window stay where they are. | Kumo fades in place over 120 ms. |
| **Take a short tour** opens its tips below what shows of Ready | The page scrolls to the button and its tips with the scroller's own 300 ms ease-out, started by that press only. A second press hides the tips and tells the page to stay where it last reported being, without animation: that cancels a scroll still under way where it is, no second glide starts, and the scroller clamps only a place the shorter page no longer has. Not yet observed on a real window. | The page jumps there. |
| Controls, progress dots, copy, popups, other scrolling and window lifetime | Existing feedback, selection, content, layout, placement and dismissal; no new animation. There is no drag or throw. | Unchanged. |

Both sizes of plain Welcome art hold their opening pose until NativeShell reports that
their own Welcome window is shown and not minimized; focus is not required. If the window
is already shown, a new visit starts immediately. Hiding or minimizing settles any arrival
in progress, cancels the idle timer and stops animation. Restoring the same visit starts a
fresh idle wait, not a new arrival. Non-desktop and terminal mounts without a window report
still arrive on mount.

[Permissions](permissions.md#the-rows) shows the available grants and their current state without
asking on arrival. Continue doesn't require any grant. Windows keeps microphone privacy in Voice
and has no separate Permissions page. `WelcomePages` drives forward, back, resume and the dots:
a saved Permissions marker goes to Voice if the page is absent. `OnboardingStep::Permissions` is
appended at wire position 8 (Voice remains 7); `progress()` orders it between Connect and Voice.
A profile already saved at Voice, Shortcut or Ready stays there. GPUI has neither Permissions
nor Voice and resumes those markers or Ready at its Shortcut step.

Continue records progress through the brain's ordered settings queue; Back does not rewind
the saved marker. A refused progress save may show the same step on the next launch. Finish
later, Escape and window Close defer this process only, without marking onboarding finished.
Only Ready sends Finish. Its footer waits for the save, reports refusals, and ends onboarding
only on an accepted `onboarded: true` view. Closing the window cannot cancel an already sent save.
An existing installation with `onboarded: true` bypasses it.

### Finishing: Kumo goes home

Ready's **Finish** sends `FinishOnboarding`. The pump remembers that this window asked
(`FinishOffer::Asked`) and keeps that across a link drop, so a finish the brain took before the
drop still lands.

```mermaid
sequenceDiagram
    participant R as Ready (Welcome window)
    participant P as pump
    participant B as brain
    participant D as dock overlay
    R->>P: Finish
    P->>B: FinishOnboarding
    B-->>P: SettingsView, onboarded
    P->>R: leaving, toward the dock (buttons off)
    Note over R: Kumo drifts, shrinks and fades, 240 ms
    P->>P: one wake, 280 ms after the view
    P->>R: close
    P->>D: open the peek, as a tap on the bar does
```

No native window moves, resizes or fades for this. Kumo leaves on bindings of his own slot in the
Welcome window (`motion::welcome_departure`, wrapped around the art by `kumo::view::leaving_face`),
and arrives by the peek's ordinary opening in the dock's overlay. The direction is
`Position::toward` of the dock's saved place: up for the default top centre, in place for Center.
It is right for a Welcome window near the middle of the dock's display and approximate elsewhere.

The pump alone decides when the window closes. `sync_welcome` turns the accepted view into
`FinishOffer::Leaving { until }` and asks for one wake; the pump takes no input from the page meanwhile.
At the wake `land_welcome` closes the window and tells the surfaces `PeekEvent::BarTapped`, so
the landing follows the bar tap's rules: a placed dock, nothing over a fullscreen app, six
seconds, never shortening another hold. Close or Esc during the leave lands at once. A hidden or
minimized Welcome starts no animation and closes at the same wake. An `onboarded: true` view
this window didn't ask for (another page, or no press) still closes quietly with no peek.

### The short tour

Ready's existing help ends with the same AI notice as the typed composer, so a person who
uses only voice can see it during Welcome without opening Chat.

**Take a short tour**, under Ready's help line, shows `TOUR`'s three tips (`tour-home`,
`tour-more`, `tour-shortcut`) on the page itself, and a second press hides them. Finish is the
way past it. The tips live in Welcome rather than on the dock because the dock takes no keyboard
focus and its card has a fixed height: on the page they wrap at any text size and stay for as
long as they are wanted. For screen readers the button reports expanded or collapsed, and the
tips are one text, a line each, mounted empty in a polite live region of no height and filled on
the press. The Windows and macOS backends announce a text that changes in a live region, not one
that is newly mounted, and Windows asks a reader to keep only the most recent of several polite
changes, so three texts changing together could lose all but the last.
Focus stays on the button. The press that opens the tips also scrolls the page to them: at large
text they open below what shows. It reveals the button and its tips together (`reveal`,
nearest), with the gap above the button so its focus ring isn't clipped. The page moves as
little as shows them all; where they are taller together than what shows, the button sits at the
top with as much of the tips as fits below it, and the announcement carries the rest. The scroll
glides, or jumps when the user asked for less motion. Hiding the tips tells the page to stay
where it last said it was (`on_scroll`), without a glide. A scroll command is the only thing
that ends the scroller's glide, so one still under way stops there, and doesn't run on to an
offset the shorter page no longer has. A reader's own place is kept; the scroller clamps only a
place past the shorter page's end. Nothing but those two presses scrolls the page; a relayout
while the tips show doesn't. The choice is the page's own state: the pump isn't told, nothing is
timed or saved, and leaving Ready forgets it.
A fuller tutorial would replace the three tips behind the same button.

While Welcome owns the window, the peek, typing and Settings don't open over it. The dock can
open the peek and Chat again after deferral. A stopped link still offers tray Retry but cannot
open the failure peek over Welcome. The window keeps its page through an ordinary reconnect;
an old window or connection can't act on it.
After erase, an ordinary Complete received before the settings snapshot appears inline on
Language, including known other-profile entries left
untouched. The receipt isn't stored on disk; leaving Language spends it for this shell, so
Back or reconnect can't bring it back. Maintenance itself never mounts Welcome or displays an
ordinary success notice. See [the NativeShell host](shell-nsh.md#delete-everything).

## Who owns what

- The brain owns the `onboarded` flag, `onboarding_from` (the first step not yet completed) and
  both names in `config.toml`.
- `shell-core/settings.rs` owns the name drafts, their validation and saves, as for Settings, and
  `Settings::finish_onboarding`, which puts `FinishOnboarding` in the same ordered answer queue
  (`Slot::Onboarding`), so the brain's one answer completes it and no other change. A completed
  step is recorded with `CompleteOnboardingStep` in its own slot (`Slot::OnboardingStep`), which
  never counts as the finish, so a record queued just before it can't refuse it.
- `shell-core/onboarding.rs` is the plain state: the step, the field whose save it waits for (the
  account step has none), whether a finish is queued, and whether the last one couldn't be sent
  (`finish_unsent`, cleared by a queued finish or the next online Continue). It also decides how
  the window goes (`leave`, below) and that only leaving the account step hands sign-ins over. It
  holds no text, so it has nothing to log.
- `shell/sign_in_mark.rs` is a sign-in one surface asked for, until it ends: `Settled`,
  `Open { generation, shown }` or `CancelOwed`. `Presence` keeps one per connection for the
  window (`onboarding_chatgpt`, `onboarding_claude`) and one for Settings; `presence/sign_ins.rs`
  moves them on each view and error, and sends the cancels.
- `presence/onboarding/accounts.rs` draws the account step from Settings' own sections
  (`account_section`, `claude_section`) without Sign out or Disconnect, and routes their buttons
  through the marks. Both provider rows come before the notices, with the actions beside each
  heading and status. The scrollbar stays visible when details overflow, and the footer stays put.
- `presence/onboarding.rs` owns the window (`Presence.onboarding`), the launch decision, and
  whether it may still open this run (`Presence.onboarding_run`, put off by Finish later).

## Flow

```mermaid
flowchart TD
    S{"First SettingsView"} -- "onboarded is true" --> D["Dock only, as on any day"]
    S -- "onboarded is false" --> R{"onboarding_from"}
    R -- "welcome" --> W["1 Welcome: Hi, I'm (name input)"]
    R -- "your_name" --> U["2 Your name (optional)"]
    R -- "accounts" --> A["3 Accounts: ChatGPT and Claude Code sections"]
    R -- "shortcut" --> K["4 Shortcut: double-tap (keys) to chat"]
    W -- "Enter or Continue: unchanged, or saved; records Welcome" --> U
    W -- "invalid, or refused (Continue again goes on)" --> W
    U -- "Enter or Continue: blank, unchanged, or saved; records Your name" --> A
    U -- "invalid, or refused (Continue again goes on)" --> U
    A -- "Not now or Continue; records Accounts; hands its sign-ins over" --> K
    K -- "Finish" --> F["FinishOnboarding queued, landing on the peek"]
    K -- "double-tap" --> FT["FinishOnboarding queued, landing in typing"]
    F & FT -- "refused or not sent" --> K
    F -- "answered: onboarded is true" --> P["Window closes, the peek opens"]
    FT -- "answered: onboarded is true" --> T["Window closes, the typing box opens"]
    X["`Hidden for this run, no finish sent; sign-ins started on the account step
    and not yet handed over are cancelled`"]
    W & U & A & K -- "Finish later, Esc or window close" --> X
```

## Rules

- **A launch resumes at `onboarding_from`,** mapped to a step this build shows. A step is
  recorded as the window moves on from it; the brain keeps only the furthest, and
  `FinishOnboarding` removes the key. A record that's refused or can't be sent shows nothing:
  at worst that step shows again next launch.
- **Continue reads the field, not `save`'s answer.** `save` returns false for an unchanged
  value, a save in flight and an unsent one alike. So a field still saving waits for its answer
  (blur may have started the save), a validation or offline error stays, and anything else goes
  on, including the brain's error left after a refusal once the draft is back at the saved name.
  A profile whose `config.toml` refuses every write isn't trapped. With no settings view,
  Continue does nothing.
- **The brain closes the window.** A click only queues the finish; the window closes when a view
  with `onboarded: true` arrives, and only a finish this window asked for opens the peek or the
  typing box.
- **Nothing blocks.** Every action is a non-blocking send and every result a `LinkEvent`. On a
  disconnect the step stays, the input and Continue are disabled (Finish later isn't, since it
  sends nothing), and a save or finish in flight is forgotten so it can be pressed again.
- **Closing halfway** (Finish later, Esc, the native close) saves a valid name still being edited,
  as closing Settings does, drops one that can't be sent, and sends no finish. Onboarding is then
  put off for the run (`ThisRun::PutOff`), as it is when the window fails to open.
- **The way out is one ordered plan.** `Onboarding::leave` returns the steps the shell runs in
  order. `Exit::Dismiss`: save and drop an edited name, cancel this window's sign-ins, put off,
  close. `Exit::Close(landing)`: drop the step's draft, hand the sign-ins over, close, then land.
  So a name is saved before the sign-ins are cancelled, and the hand-over comes before anything
  opens. Closing removes the native window first and only then lets go of it and unpauses holds,
  as hiding the typing box does: a close that fails keeps both, and a later one can try again.
- **Nothing shows over it.** While the window shows, the peek stays closed (`panels::Owner::Onboarding`),
  a double-tap opens nothing before the shortcut step, and the taskbar button and a dock press
  bring the window to the front.
  It joins capture exclusion (`exclusion::Slot::Onboarding`), since it shows names.
- **The account step** shows until Not now or Continue completes it; connecting alone doesn't, so
  a window closed after connecting resumes there when onboarding is still owed. Its one button
  reads Not now (ghost) until a model connection is usable (a complete `ChatGPT` account, or
  Claude Code `Ready`), then Continue. Focus goes to the window's root, so Enter starts nothing.
  Once a `ChatGPT` sign-in this window asked for completes, the plan line shows beside the button.
- **The shortcut step** reads Double-tap (keys) to chat with (assistant), with `shortcut-keys` as
  a keycap, and has one ordinary button, Finish. Its real action is the gesture: a double-tap
  (`Onboarding::double_tap`, from `Effect::OpenInput`) queues `FinishOnboarding` landing in
  typing, and Finish queues it landing on the peek. Either goes once until it's answered or
  refused. The step records nothing: only the finish ends it. Enter does nothing there.
- **A dismissal cancels this window's sign-ins.** A mark opens only on an op the window actually
  queued (Sign in or Enable for `ChatGPT`, Sign in… via Claude Code). Until the brain shows the wait,
  no view on the asking connection settles it, refused or complete: a Claude Code frame may carry
  only the Anthropic half, sent before the brain read Connect, and a deferred Sign in again is
  answered by the unchanged complete account. It settles once the wait it showed ends, on a newer
  connection's view that isn't waiting, on a `ChatGPT` sign-in error that offers a new one, or at
  the hand-over; the cost is one cancel the brain ignores after a refused attempt. While the
  window shows, Settings and chat can't start a sign-in (see above), so an open mark meets no
  other surface's sign-in except through adoption. Finish later, Esc and the native
  close take each open mark once and send its cancel through `cancel_sign_in`, past `allows`,
  because the brain may start the sign-in late and ignores a cancel when nothing is signing in.
  A cancel that can't be sent stays owed across a link drop: it goes at the next waiting view.
  It's dropped by a first view with no wait, by a `ChatGPT` sign-in error, or by any op the user
  sends that connection from any surface: Settings, chat or onboarding. Open again keeps a shown
  wait shown, since the brain replaces the attempt without a new view. Continue and Not now hand
  a waiting sign-in over to the rest of the app instead, as an unasked finish does, and the
  hand-over lasts the window's life: from the shortcut step on, the window owns no sign-in, so
  nothing is cancelled and nothing is adopted, at open or after a link drop
  (`onboarding_owns_sign_ins`). Before that step, after a shell restart, the window adopts a
  sign-in it finds waiting, as it opens (`set_onboarding`) or on a connection's first view. That
  is wrong in one accepted case: after Finish later, a sign-in started from Settings or chat that
  is still waiting when the shell crashes is adopted by the relaunched window, and dismissing it
  cancels it.
- **Focus comes back after a section button goes.** The sections replace their buttons when the
  view changes, so a focused one takes the window's key context, and Esc, with it. The window
  restores focus the way Settings does (`settings::restore_lost_focus`).
- **Esc** is bound in the window's own key context and goes through `Presence::escape` as
  `Panel::OnboardingEdit` (restore the saved name) or `Panel::Onboarding` (Finish later); see
  [input](input.md#esc).
- No name is read from the machine, and none is logged: log lines are fixed text with a step kind.
- **Kumo under the welcome** is a still image, not the peek's `KumoView`: no animator, frame loop,
  hit test or pull. When the window opens, the background executor bakes the body at the peek's
  64 px for the window's scale and shades `FrameState::IDLE` once (`kumo_view::still`); the view
  keeps the one `RenderImage`. Its 64 px box is laid out from the start, so the welcome doesn't
  move when the image lands. Nothing is shaded or allocated per frame, and the image leaves GPUI's
  atlas with the window's renderer when the window closes.

## Hold to talk

Holds are paused while the window shows. Opening it sets `voice.paused`, an `Rc<Cell<bool>>`
that `deliver` in `presence/gesture.rs` reads on every key event and deadline, and closing it
clears the flag. `Fence::reduce` drops a hold that meets the pause, whichever event reaches the
threshold: no warm-up `KeyDown`, no armed microphone gate, nothing sent to the brain and no
notice. A hold that began while paused stays dropped after the window closes, and the next one
goes through. A hold already recognised when the window opens (a reconnect can reopen it) ends
through `cancel_voice`, with input cleared. One not yet recording ends at once with the cancelled
notice. One already recording shows the stopping notice until its microphone has stopped and
joined, then ends.
