# Onboarding

The brain decides whether onboarding is owed and remembers which steps were completed (see
[settings](settings.md)); the shell keeps nothing durable.

## Welcome

An accepted ordinary `SettingsView` with `onboarded: false` opens the 440 × 620-point Welcome window
on the first incomplete page: Language, Greeting, Your name, Connect, Permissions (when the host
has a usable grant row), Voice, Shortcut, then Ready.
Language says which language is in use, [the system's](shell-nsh.md#the-app), and offers no choice. Both name fields use the validated settings save.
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
A profile already saved at Voice, Shortcut or Ready stays there.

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
uses only voice can see it during Welcome without opening Chat. While nothing is connected that could
answer (`Detail::needs_model`, the fact Chat's **I need a model to think with** card shows), the help
asks for a model instead of inviting a conversation.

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
ordinary success notice. See [the NativeShell host](shell-lifecycle.md#delete-everything).

## Leaving Welcome

- **One ordered plan.** `Welcome::leave` (shell-core's `onboarding.rs`) gives the steps the shell runs, in
  order. `Exit::Dismiss` (**Finish later**, Esc or Close) saves a name still being edited and drops its
  draft, cancels Welcome's own sign-ins, puts Welcome off for this run and closes the window.
  `Exit::Close` drops the draft, hands the sign-ins over, closes and then lands. So a name is saved
  before anything is cancelled.
- **Esc in a name field.** The first Esc cancels an unsaved edit and Welcome stays open (`Edit::Settings`
  in `shell/escape.rs`). With nothing to cancel, or while the name is saving, Esc dismisses.
- **Sign-ins.** Dismissing Welcome cancels only a sign-in Welcome asked for that hasn't ended. Going on
  from Connect hands it to the rest of the app instead ([Connections](shell-typing.md#connections)).
- **After a restart.** Welcome doesn't take over a sign-in it finds waiting. Closing it leaves that
  sign-in running until it completes or ends by itself, within five minutes.
- **Names.** No name is read from the machine, and none is logged.

## Hold to talk

Welcome takes no hold and opens no typing panel. The shortcut's key-down still warms the microphone
gate and quiets the speaker. Once the hold is recognized the pump refuses it before the hold owner
hears of it. That ends its gate, lets the speaker go on and gives the hold's Esc back, and no
microphone starts. Pressing the shortcut on Welcome's Shortcut page is practice
([input](input.md#shortcut-capture-practice-and-binding)).
