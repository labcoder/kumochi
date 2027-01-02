# Typing panel and window

[NativeShell shell guide](shell-nsh.md#shell-guide)

## The typing panel

The click-through overlay draws the panel's glass, Kumo and his trail. A separate, transparent,
frameless `Panel` owned by the overlay draws the Chat transcript and composer at their final size.
A click inside the exposed peek, a double tap, the tray icon, or **Open Kumochi**
asks for the keyboard. The bar, hover, voice and status changes cannot make that request.
The native editor uses the theme's body font, line height, and text and hint colours. Equal
padding above and below the line keeps the editor centred in its minimum 44-point hit area.
Chat and an open task share a static AI notice below the composer, regardless of the model.
It isn't part of the transcript or a live announcement. It leaves the room to the draft and
conversation in a short host and gives way to offline and recovery guidance. The room that
sizes the transcript and draft is measured above the caption.
The icon toggles; the menu command only opens. Dismissing an activated tray request does not
restore focus to the taskbar.

If the current drawing pose is not proved clear of the proposed glass, the pump reserves the glass
rectangle before it asks the dock to admit the panel. A drawing sample and the site it was submitted
for share a pose stamp: even a work-area change that keeps the same logical stage invalidates it.
Shell-core's `stage::admission` waits for a complete positive presentation since ink last moved:
a scene, step or place that came, went or changed (`Presenter::moves`). A fade or another motion
that stays in the card renews the pose, which the dismiss picker matches exactly, but not this
proof. Only resting cards are compared with the glass, so nothing proves it clear while a motion can
carry ink outside its card (`Presenter::ink_travels`): a position, scale or rotation track, or a
slide, fly or pop entrance. Chat then waits for a frame from after the motion, or the limit. Submission
and dropped, partial or stale answers do not release it. Both native docks check the permit's
opening and geometry before granting glass or input. If a dock moved, it rejects the
offer once; the pump waits for fresh proof or the original deadline. If Hide or dock loss reaches
the pump first, the rejection settles that ticket without waiting for a native hide. At 100 ms
the opening proceeds even without proof. Hide, loss of the dock, quit, or a revoked shortcut cancel
the held opening. A known empty or disjoint pose needs no paint wait. The receipt proves a successful
surface present, not when the window system first composed the panel and drawing together on-screen.

A 60-point header sits over the glass: Kumo's place (the overlay draws him there), the Chat,
Tasks and Settings tabs as one nsh-base `Tabs` switch, and Kumo's state word, which says nothing
while he is ready. A silent hold shows “No speech detected” in both headers. The smallest
window can cut it short; the peek and screen readers keep “No speech detected. Try again.”
Above default text a full-height dock (`short_for_text` is false) reserves
eight em for the state, even when empty, taking the second row with the button if needed.
A short dock keeps the room for the box and its notices. Beyond that the state gives way first: it is cut to one line with an
ellipsis, down to nothing if need be, while the host's button keeps its width. The panel's is an
icon wherever it shows (`AS_WINDOW`, a window with an arrow out of it, through `compact_icon`),
with the quiet look of Dismiss one…'s icon beside it: a screen reader and its tooltip say Open as
window. The pop-out's Back to the dock keeps its words.
A button that no longer fits beside the tabs takes the word with it to
a second row, and the header grows to hold it; Kumo's place and the tabs stay in the first. The
pop-out's words do so only above default text, so a first waiting task never adds a row there. The
panel's icon does so at any text size, which at default text takes a panel under about 377 points
wide; up to about 400, a first waiting task moves it down. A dock under 240 points tall times the
text size (`TALL`) keeps one row. Above default text the
Tasks count keeps its place while it is nothing, so a count never moves the button between rows,
and a count past 99 reads 99+.
`presence::navigation::Navigation` holds the tab and Settings section;
every opening starts on Chat with the cursor in the field. The tabs take no input, and Ctrl+,
does nothing, until the opening is activated. Input admission ends when the opening starts to
close. Arrowing onto a tab selects it and keeps focus on the tabs; a click, or Enter or Space
on the selected tab, moves focus to the Chat field, the Tasks tab, or the current Settings
section. Ctrl+, focuses that section even when Settings is already selected. A Settings
destination may name a row instead of a section: the row implies its section, and arriving at it
scrolls it into view and focuses its control. Escape from
the header, Settings controls or the field goes through the shell-core Escape decision; IME
composition and an open overlay take their own Escape first. Only `Dismiss` reaches presence
to close the panel and apply the opening's foreground-restore policy.
Only the selected body is laid out, so Tab, hit testing and a screen reader find one body;
the hidden field keeps its text. The Tasks tab carries a count of the tasks that need you
([Tasks](shell-tasks.md#tasks)). Above the default text size the tab always keeps the widest count's room, so a
count that comes or goes moves nothing; with no count that room is split around the word, which stays
in the tab's middle. The Settings tab marks connection attention, including when
another tab or Settings section is selected; its accessible name carries the same information.

The panel and pop-out render the same section views.
Each host can save Appearance through the profile settings authority. A panel save carries
both the current activated panel's ticket and the generation whose settings were shown.
Delete… confirms where it was pressed, in the panel or the pop-out, with the same Cancel-first
dialog ([Delete everything](shell-lifecycle.md#delete-everything)).
Settings updates reach every mounted view without moving the foreground.

The panel (`panel.rs`, with `panel/header.rs` and `panel/fit.rs`) is shared code. It reaches the
system only through `platform::Panels`, on the UI thread: the dock's confirmed geometry and
whether the dock is mid-turn, the opening's frame, its input shape, whether its field lays out
inside it, the one foreground claim, the field check, where the foreground went, the hide and
whether the panel is shown.

Both halves serve each opening through one machine, `panel/serving.rs`, with its own conformance
tests. It owns which opening is served and its one claim (ready, claiming, tried, confirmed):
- a new opening waits while the last one claims or still holds what it took;
- the claim runs once, and a refusal stays;
- the field confirms once while the hold still holds;
- a hide waits while the dock is busy or a claim or give-back is in progress, and gives back what
  the claim took only when it restores.

Each half keeps its own UI-thread slot and does its OS work in the machine's closures:
- The Windows half (`platform/windows/typing.rs`) supplies the activation and read-back, the
  foreground to give back, the region, the foreground's owner and the tray menu's continuity.
- The Mac half (`platform/macos/typing.rs`, [The Mac](shell-lifecycle.md#the-mac)) supplies making the
  panel key and reading it back.

Where no backend runs, the frame answers that no dock is placed, so every opening ends
`TypingEvent::Refused`.

### Open as window

`surface_view::Mount` gives the panel and pop-out the same Chat, Tasks and Settings bodies and
separate focus targets. The hosts still own native placement and admission. Each host's box is its
own custody editor; the arriving view's box is read-only until custody hands it the slot and its
words (custody.md, "The view's duties"). The box that hands over keeps an editable field, whatever
its host's admission, until it enters again, and its last leave still takes a key already on its
way after that: each is late words for the slot it left, which custody takes only while the slot
stands where that leave left it, so they join the taker's draft, merged onto what it typed since,
and never reach another conversation's (custody.md, "Late words"). The active view
supplies the tab and Settings section when it hands over, and Chat focuses the destination composer.
A click on Open as window or Back to the dock leaves the keyboard where it was: on Windows a press
focuses the button it lands on unless a `focusable(false)` view holds it, so the button sits in one,
and letters typed as the box moves hosts reach the box, not the button. Tab still stops on it.
The incoming host restores the shared reading place in its own native list viewport. The admitted
host takes a stamp that decides only which host is admitted; which box writes the words is
custody's, so an older editor can't overwrite them after a handover.

Open as window asks `presence::wanted::Surfaces` for a window generation. The native owner
reports `Shown` and shows the contents once the new window is visible; the reducer then hides the
old panel. The pop-out takes the keyboard only once admitted. It activates the app only while it is
the host: it is declared non-activating, a parked window comes back with `show`, and `admit` makes
it activating and focuses it as a new or reused window becomes the host, before it reports `Shown`,
while the dock is still in front; a hide makes it non-activating again. Until then keys stay with
the dock's box, which still writes the draft and hands it over with them. A restore the OS or the
shortcut makes asks for no focus; a tray or peek reopen of a window that is still the host, shown
or minimized, focuses it at once, since its box still writes. On Windows a tray pick opens it in
front: the menu's owner keeps the foreground the tray's click gave it until the window takes it,
or for at most its own five seconds. The pump returns it at once if there is no window ask; the
Popout returns it at dispatch if it refuses that menu's ask without opening or showing a window. A
pick whose window is never admitted hides at its deadline without returning it, so the owner's
five seconds end it (a shortcut). Later window reports do not return a menu handoff. Focus still never gates
`Shown`: Windows can refuse it, for example with an elevated app in front, and the requested tab's
field focus then waits for the first real focus. A Chat landing's message box takes it in the turn
that focus is reported, as the panel's does in the turn it confirms the keyboard: `focus_box`'s
frame is only for a box held while its field is made again, and a key typed in that frame reached
a window with no field to hear it (OSC-2175). It isn't taken earlier, in the batch that asks for
the keyboard: on Windows all of the app's windows share one text focus, so that would take it from
the dock's box while a character is still on its way there. A tray open that reuses a shown
window selects its
tab at once. On a previously parked host, matching focus proof lands the field; a matching
visible-only sample lets a later focused State land it instead. Before the sample, State can still
report minimize and restore but cannot spend or cancel the field request. After proof, a later
minimize cancels a field still waiting for focus. Missing or late proof at five seconds drops only
the field request. Navigation in the admitted header supersedes a pending field request even if
the user returns to the same tab.
Back to the dock asks for a panel on the current tab and keeps the window until
the panel reports `Activated`. A refused panel leaves the window open. Close hides the pop-out
without quitting; close confirms the native window is hidden, not just minimized. Minimize leaves
the dock at rest, and the shortcut, peek or tray open restores the existing window on the requested
tab. A shortcut restore rechecks the paired session and binding at the native focus boundary.
Only confirmed native focus grants its tab request; a refusal leaves later manual focus alone.
An OS restore keeps its current tab and shows its contents even without foreground focus.

The pop-out (`popout.rs`) owns the shared lifetime. `platform::Panels::popout_hidden` confirms
a hide, and `popout_restore` confirms a shortcut restore that is shown and in front. On Windows
both read the window that `WINDOW_MARKER` binds. On the Mac the hide readback excludes the host,
dock and typing panel, then weakly pins the exact window in the marker when neither visible nor
minimized. The Mac makes the app active and the window key in turns of its own, so its shortcut
restore asks once, then reads the window until it is out of the Dock with the keyboard or `ANSWER` is
up. Where no backend runs, both answer `false`. A restore that's never confirmed grants no tab.

A withdrawal reserves the pop-out slot for its generation. Repeats for that generation do nothing,
and a different opening is refused under its own generation, without clearing the old withdrawal.
A confirmed hide parks the same window and mounted content for reuse by a fresh generation.
Reusing it sends a read-only command to its mounted marker after `Show`; `Focus` follows admission. Both native bindings
check the marker's exact parent and send a serial-matched reply on the same event queue as window
reports. A visible, non-minimized reply admits that opening once, even if `WindowState` stayed
equal; neither a cached state nor an earlier report (including one delivered late) can admit it.
Visibility doesn't imply foreground or a key window. A separately observed focus can land the
selected field; a repeat while opening replaces the sample, not the deadline. A read of a still
hidden host permits one delayed recheck without another Focus. A minimized host, missing proof at
five seconds, or a reply at or after the deadline takes the existing withdrawal path. Quit or
removal disqualifies outstanding replies. This is a visibility sample, not proof of paint,
activation, or settled AppKit presentation.

If the hide is unconfirmed, the app requests Core close and ends the logical intent separately,
keeping the withdrawal hold. Core removal is not native teardown: the slot stays reserved until
app teardown, with no automatic replacement. Pending, parked, hiding and retiring windows
aren't offered by `Popout::switchable` for the Mac's switcher, Dock or Reopen.

The normal opaque window starts with a 920 × 720-point content area and a 520 × 480-point
minimum. Under 720 points (`shell-core::tasks::wide`) it uses the panel's margins, 136-point Settings
sidebar and the panel's Tasks; the wide layout uses 28-point Chat margins, a 190-point sidebar and
Tasks in columns (see Tasks in a wide window). NativeShell remembers the placement
under `popout`, keeps a reachable title strip in place and otherwise centers it on the primary
work area.

Settings holds text up to 225% at every width of the dock and the window. Above 100%, the
section list's scroll is as wide as its longest name, so a name never breaks inside a word; a
row's control goes under its label once the label would get less than 160 points
(`ui::setting`); a button's label wraps where the button would be wider
than its place (`ui::button::growing`); the pictured choices take another line; and the model
picker's rows grow, its two lists each scrolling. At 100% only two of these rules can show: a
pictured choice is never narrower than its label, so the choices take another line in the
narrowest panel, and the picker keeps inside the window, as it does at every size.
`panel/large_text_tests.rs` mounts every section and the open picker at each size, 100% included,
and both of Privacy's questions at 125, 175 and 225%, and fails on text or a control that is
shortened, overlaps, or is cut by anything around it.

Every button in words grows with its text, in one place (`height` in `ui/button.rs`): it is never
shorter than its label's line, and in a window at least 14 body lines tall it has 4 points of room
around that line. So a compact button is 28 points tall up to 125% text, then 32 at 150% and 46 at
225%. In a shorter window (under 420 points at 150%, 630 at 225%) it is 28 and 42, and the words
between the buttons get the room. What keeps room for one, such as Latest's slot, Copy's row and the place for Dismiss one…,
reads `compact_height` and grows with it. An icon button stays 28 points square.

Built-in line glyphs paint on `ui::glyph`'s canvases. The compact header icons and the
18-point show/hide glyph inside the Anthropic key's 34-point toggle stroke path data, not
SVG images: the Mac enables NativeShell's image decoder only for the shipped tray icon.
Windows leaves it off. Settings and Welcome share
the same toggle. Its input, accessible label and interaction are independent of the glyph.

Beside a button, words follow one rule at every text size. A sentence is never cut: it wraps, and
its buttons go under it when they leave it less than a few words' room (`ui::text::before_buttons`;
in a chat row, when the sentence and its button don't fit on one line). A name is cut with "…" and
keeps its whole self for a screen reader, and its buttons keep their size: Next and the message
box's model chip take one line (`ui::button::cut_to_fit`), an open task's name two. The talk keys in
an empty box are cut too, once they would leave the chip less than its smallest width (`CHIP_MIN`).

**After a relaunch.** A window left open comes back where the system brings an app's windows
back, and there's no Kumochi setting for it. The pump keeps whether the window is open
(`Next::KeepWindow`, from `Surfaces::window` after each step: shown or minimized counts, asked
doesn't), and the root writes it to NativeShell's storage beside the placement, under
`kumochi/window-open`. The press of the window's close clears it (`WindowEvent::Close`), before
the hide is proved, so a quit right behind it can't keep it; so does Back to the dock. A quit
takes the surfaces without a step, so its close leaves it set. While an erase is asked or owed
nothing is kept or read: NativeShell's storage loads its whole map on first use and writes it all
back, so it would put back what the erase swept. Where the system never brings windows back
(`Panels::POPOUT_CAN_REOPEN`: false on Windows, its default for an app that registers no restart,
and on the dormant platforms), the record is neither kept nor read (`Reopen::Never`).

At the next start one owner, `Shell::reopen_window`, checked after every native event and every
settings view, decides. Once this start's profile is open (`Shell::profile_open`: its link is up,
which on the Mac means it took the instance lock at the brain's READY, an ordinary settings view
came, and no erase is under way) and no quit is, it asks the root once (`Next::ReadKeptWindow`).
No window opens before then, whoever asks (the tray, the panel's handoff, the reopen):
`Shell::held` refuses `Event::OpenWindow` and `Event::OpenSettings` until the profile is open,
since an opening window loads the profile's placement from NativeShell's storage, so a launch
refused the instance never touches it. The record's own owner, `Peek::keep`, also keeps nothing
before the read, so this run's state never reads as the last run's. The root spends the record
and, on the blocking pool, asks `Panels::popout_reopens`. The Mac reads System Settings' "Close
windows when quitting an application" (`NSQuitAlwaysKeepsWindows`, the toggle's inverse): the
toggle on, the default, says no; off says yes. A relaunch by "Reopen windows when logging back in" follows the same setting for
now (a `shortcut:` in `platform/macos.rs`). A yes comes back as `NativeEvent::ReopenWindow`, and
the window opens on Chat, once, as a tray pick of Open as window would, when the dock's placement
is confirmed (its receipt; the Mac sends the geometry first) and Welcome is done. A window action
or a panel the user opens before then, or a quit, ends it; one taken before the read still spends
the record. The normal frame retains native minimize, maximize and close; the empty header
space drags it too. The window is opaque whatever the Backdrop setting, which is the dock's.
On Windows, `title_bar::follow_system` gives each window with a system title bar the system's default
material behind it as it opens, the wallpaper tint other apps' title bars have on Windows 11 22H2 and
later: NativeShell turns it off and has no option for it (`Host::opened`).
Its header draws its own Kumo (`kumo::view::header_face`, through `surface_view::Mount::kumo`):
the peek's facts, shaded at a header's pace (`Focus::Ambient`: Balanced's calm pace of every second
refresh or fewer, near 30 frames a second, every refresh under Uncapped, as frame-rate.md says, and no blink at rest, so a
settled header wakes nothing), and plain where shaders don't draw.

## Connections

The Settings hosts and Welcome read four rows (ChatGPT plan, Via Claude Code, Anthropic API key and
GitHub) from the portable `Connections` section; Welcome draws only the first three. The shell
pump supplies ordered account updates and opens a visit while a host shows Connections. A saved
but unlisted GitHub account gets one repository listing request while a Settings host shows the
GitHub row: Welcome starts none, and the last Settings host leaving drops an unsent intent even
while Welcome stays visible. Loading a different Settings section doesn't list repositories.
Claude Code's Check is **Look again** (`FindClaudeCode`), offered wherever its owner allows it
except on `CleanupPending`, where `FindClaudeCode` belongs to the Disconnect control. While Claude
Code can't be used, the row says why under its status (`Line::Claude`, in
`Strings::claude_status`'s words). An unfinished Disconnect says to choose Disconnect again, in the
same words Chat uses. Being only signed out is no reason of its own, and a request
that couldn't be sent has its notice instead.

A Connections visit is also a revocable identity. Leaving the section, replacing its visit or
retiring its host invalidates native work for that visit, even while another host keeps the model
open. The panel revokes at the end of its opening, before the physical window fades or hides.

**Inline API key.** `Projection::read` projects the portable owner's saved revision,
attempt, admission and recovery status. One row is shared by Welcome Connect
and both Settings hosts. Only the editor and eye retire when removal consent opens; an ordinary
status update does not rebuild the editor. Eight placeholder dots mean a saved revision is known.
They're never derived from the key. The accessible hint says **Key saved**. Only an authoritative
Ready can add **Verified**. Both platforms announce changes to an existing text, not its
creation. One zero-height polite text stays mounted with the row and changes to the current
status or refusal, then **Verified** after a successful check or save, not on initial display. A recheck
can show dots with a check in progress, an unconfirmed check or a refusal reason instead. A new
draft, pending replacement, uncertain save, removal or entry error hides the dots. The eye is a named
toggle only for a draft, with no animation of the text. Its wrapper preserves pointer focus.

The field is the system's password field (`secret_input`): `masked`, marked as a password for
autofill, asking for no correction and no capitals, and limited to 2,048 characters. Hidden, a
screen reader hears a password and no value. Shown, it's an ordinary text field that the system
still treats as a password, and a screen reader can read it, as in other apps. Typing, Paste,
undo and the edit menu are the system's. Each change replaces the row's `Draft`
([accounts](accounts.md#anthropic-api-key)); nothing of it goes into a signal, a log or a prop sent
back to the platform. The field hears changes and Submit only. It asks for no key events, which
carry the characters they insert, a paste's among them, and for no composition events, which
carry the text being composed.

On the Mac, NativeShell applies the correction setting to multiline editors only. In the shown
single-line field the system's text replacement and smart dashes may therefore still change what
is typed, though not what is pasted. That is read from the source, not seen in a window.

A field that held a key is never emptied in place: Submit, Escape and a lost loan mount a new
native field, so the old one's text and undo history go with it. After a Submit the new field
takes the keyboard only if the old one had it, so Enter keeps the focus and a pressed Submit keeps
its own. After Escape it doesn't: Escape leaves the field, as it leaves any NativeShell field.

Show ends when the keyboard is on neither the field nor its eye, when the window loses the
keyboard, hides or is minimized, at Submit, and when the draft is emptied. The check waits a turn
after the keyboard leaves, because Tab passes between the two and the Mac swaps its native field
to show or hide the text. Leaving the page or opening removal consent unmounts the editor. The
eye cannot show while the window lacks the keyboard.

The field starts read-only. The pump must admit the exact host, visit and projected session
grant (`Input::BindKey`). A refusal is silent, so the row asks again when the field takes the
keyboard, with one request in flight. Welcome keeps its Connections visit when minimized, but its
editor follows the visibility of that window: restore mounts an empty read-only field that needs
its own admission. Settings hosts may keep the same editor. Losing the link revokes that grant;
reconnecting creates a new, empty native node even if the user stayed on the same page.

Submit and a focused plain Return make the field read-only and request the
[one frame loan](accounts.md#saved-keys-and-verification). The press freezes the draft: an edit
still queued behind it is ignored. The wait belongs to the row, not to the field that heard
Return, so replacing the field can't strand the loan. When the loan arrives, the draft's
bytes move into its frame untrimmed and the draft is wiped; a draft longer than the frame goes
back as too long and is refused as a wrong format. A loan whose visit or check ended on the way
goes back unfilled. A private one-shot channel returns that same frame; the ordinary input queue
carries only a wake. A dropped return or expired loan cannot start a check, and a loan that
doesn't come within 30 seconds clears the draft and asks the person to try again.
The pump schedules the owner's deadline and routes Escape to the submitting host. Escape in the
field is a key binding of the window (`field_escape`), mounted only while the field has the
keyboard and holds a draft or the row is busy, so an empty field leaves Escape to the window. It
cancels a check in progress, and otherwise clears the draft. Pressed after Submit and before the
loan arrives, it clears the draft at once and the loan goes back unfilled, which ends that check
unsent. The window learns of the binding a turn after the field takes the keyboard or gets its
first character; an Escape within that turn only leaves the field. Quitting or covering that
visit also cancels it.
A refusal stays until the person types a new draft, submits again or leaves, or a later status
supersedes it. Opening and cancelling Disconnect keep it; checking, removal or losing admission
replace it. Removal and retry come from the model's `Removal`, not the heading or notice. Both
hide saved dots and block entry until settled. Welcome points to Settings for the retry.
Only losing the panel to another app leaves a retry notice for the next visit, and only
before Commit. The notice is spent once; Disconnect and Delete everything discard it.
A focused Submit stays in the tab order, unavailable until another draft. A later refusal never
asks for focus. An accepted Commit makes the
old image recipient unknown until the new authority is confirmed. No staging fallback exists.

**ChatGPT's recovery.** The row's Check is the one recovery the account owner allows, under the name
its sentence uses: **Check again** (`CheckSavedSignIn`), **Load models** (`LoadModels`), or `Retry`,
which reads **Retry** after a temporary failure and **Try again** while another copy of the app holds
the account. Retry never starts a sign-in or a sign-out, but it isn't read-only: it can finish saving
a sign-in the person already approved. It names no state on the wire, so a **Try again** that arrives
after the account turned out to have a refused sign-out retries that sign-out.

The Disconnect control is named for its request too, and the question it asks says what the answer
does: **Disconnect** signs out, **Forget saved sign-in** (`ForgetSavedSignIn`) removes what's left of
an incomplete one, and **Retry** finishes an unfinished sign-out. Welcome withholds this control, so
its row says that Retry is in Settings → Connections.

**Sign-in controls.** The ChatGPT row offers **Continue with ChatGPT**, **Cancel** and **Open again**
while signing in, **Sign in again** and **Enable**; the Claude row offers **Connect…** (the local
notice review, nothing sent), then **Sign in…**, and **Cancel** while signing in. Each
is an `ActionKind::SignIn` or `CancelSignIn` whose label the view chose. `Connections::rows`
draws a control only where the account owner allows its op; at press time
`Connections::sign_in` picks the op from the view alone and dispatches through
`Accounts::send` or `ClaudeAccounts::send`, which are the only gate. The ChatGPT row's heading
and lines come from `Accounts::status`, so its errors, Backlog copy and send failure read as they
do everywhere else. There is no code to show: the brain opens the browser, and Claude Code signs
in through its own window.

Only Welcome cancels a sign-in when it's dismissed (Finish later, Esc or closing it), and only one
it asked for. `Connections` keeps one `SignInMark` per provider for Welcome; a press from Settings
settles it, so the attempt is the app's. Settings never cancels on hide: the panel hides as soon as
the browser or Claude Code's window takes the foreground (`wanted.rs`, `PanelReport::Left`), so
the panel's life isn't the sign-in's, and closing the pop-out doesn't cancel either. A sign-in ends
by Cancel, completion, failure or the brain's deadline, and the row offers Cancel again on the next
visit. Leaving Welcome's Connect step for any page other than through a dismissal hands its
sign-ins over. A dismissal while the pair is closed owes the cancel: it goes at the next
connection's first waiting view, or is dropped by one that shows none. The brain's attempt fence
drops a cancelled listener's result, so no late timeout lands. A sign-in error offering a new
sign-in settles Welcome's ChatGPT mark. macOS has no Claude Code lane, so its row never offers
Connect there.

```mermaid
sequenceDiagram
  participant V as row (Welcome or Settings)
  participant C as Connections
  participant A as Accounts / ClaudeAccounts
  participant B as brain
  V->>C: Press(SignIn, surface)
  C->>A: send(op) [allows?]
  A->>B: AccountOp::SignIn / ConnectClaudeCode
  B-->>C: SigningIn view (Welcome's mark shown)
  alt Welcome dismissed
    C->>A: cancel_sign_in (ungated, once)
  else Welcome left Connect, or Settings pressed
    Note over C: mark handed over: nothing cancels
  end
```

**GitHub.** The row offers **Connect** (`GitHubOp::Connect`), **Cancel** (`CancelConnect`) while
the device flow runs, **Sign in again** on `NeedsSignIn`, **Refresh** (`RefreshRepos`, **Check
again** on `NotVerified`) and **Disconnect**. Connect and Sign in again are offered only when the
build has a registered client ID (`GitHubAdmission`); otherwise the row explains that instead.
`sign_in` checks the kind first, so a GitHub Disconnect still needs its confirmation, and sends
GitHub's ops through `GitHubConnections::send` with no Welcome mark. The heading is
`GitHubConnections::status`, and the notice is, first match wins, the missing client ID, the
owner's error text, a refused send, or an expired code. An unlisted, empty or incomplete listing
gets its own line while no op waits. A refusal on GitHub's page reaches the shell as
`SignInFailed` and reads as the generic GitHub failure. While a code is live the row offers
**Copy code** beside Cancel, with the code and **Open GitHub verification** (`open_url` on
GitHub's fixed device page) below. Settings reveals these controls together after layout without
moving keyboard focus. At expiry they disappear and Cancel stays. `Connections::repo_choices`
offers a complete, non-empty listing as **Default repository**, bound to the view it was read
from, and disabled while an op waits; `choose_repository` sends one `SetDefaultRepo` for a choice
from that same view, and nothing for one from a replaced view or from Welcome. A refusal keeps the
previous default. Welcome skips the GitHub row (title, heading, notice) and its details.

No hide cancels a device flow: the code is entered in the browser, whose foreground hides the
panel. Reopening Connections shows the same code while it lives. An attempt ends by
Cancel, completion (the brain's durable Connected), the code's expiry, a refusal or failure, or
the pair ending, since the brain applies the disconnect fence to an interactive Connect.

```mermaid
sequenceDiagram
  participant V as Connections view
  participant C as Connections + GitHubConnections
  participant B as brain
  participant G as GitHub (browser)
  V->>C: Press(SignIn "Connect")
  C->>B: GitHubOp::Connect [allows? admitted?]
  B-->>C: Requesting, then AwaitingUser{code, expires_in_s}
  V->>G: Open GitHub verification
  Note over V: the panel hides as the browser takes focus: nothing is cancelled
  alt authorized
    B-->>C: Connected{repos, default}
  else Cancel
    V->>C: Press(CancelSignIn) -> B: CancelConnect
  else refused, expired or the pair ended
    B-->>C: GitHubError, SignedOut: Connect again
  end
  V->>C: ChooseRepository(visit, choices, repo) -> B: SetDefaultRepo(repo)
```

Each press belongs to its window and section visit and carries the displayed row's action.
Disconnect requires a Cancel-first confirmation, asked through `ui::question`. ChatGPT explains
session cleanup and possible app registration removal. The key and Claude Code explain what stays
at Anthropic; GitHub keeps the general question. Leaving the view, replacing the row action or
retiring the link invalidates the confirmation instead of applying it to a newer account state.
Copy resolves the current GitHub code at press time, checks its observed deadline, and only then
asks the Windows clipboard to write the code. The shell starts that deadline when the link receives
the remaining lifetime, so a delay in the Settings event queue does not extend it. The deadline
also removes the code and its Copy button from the view. Connections never reads the clipboard or
copies automatically.
The vendored Windows text writer supplies its own window to Win32's clipboard API: opening with
no window leaves `EmptyClipboard` with no owner to accept `SetClipboardData`. It also prepares the
replacement text before clearing the clipboard.

A secondary press on the shell's own notification icon is not a departure from Chat. Explorer
can take foreground before it requests the context menu, so the adapter distinguishes that press
from a switch to another app. When Chat owns the menu, Escape dismisses the menu and leaves
the field in front. A click into another app still closes the panel.

Nor is a front Windows gives away itself. When the file window downloads an online-only file, Windows
shows the download in a window of Kumochi's process that nothing owns, and puts another app in front as
that window goes. On Windows Server 2025 that was about a second after a finished download's answer,
and with the file window still open after a stopped or failed one. So the Windows adapter remembers
Kumochi's window in front while a dialog blocks the panel (`Continuity::dialog`). If it has gone when
the watch first sees another app in front, the panel, or the dialog still open over it, tries once to
take the front back; a refusal is a departure. While that window shows, another app in front is the
user's switch and closes the panel, so a download that never ends can't hold it. Known limit: a switch
in the 80 ms between two looks in which that window also goes reads as Windows' own.

`presence::wanted::Surfaces` issues one opening ticket and distinguishes a request, a confirmed
show and a confirmed activation. The native panel starts no work until a dock is placed.
Native requests and their replies carry that ticket. Callbacks from the mounted field belong
to the window lifetime; discarding the window retires its callbacks.

```mermaid
sequenceDiagram
    participant S as Surfaces
    participant D as Overlay and proxy
    participant P as Typing panel
    S->>D: Request the panel target and current input mask together
    P->>D: Admit this live opening
    D-->>P: Confirmed physical panel rectangle for this opening
    P-->>S: Shown (rounded region installed)
    par Native input ownership
        S->>D: Release the proxy mask
    and Keyboard activation
        P->>P: Request foreground and focus Chat
    end
    P-->>S: Activated or Refused
```

The reducer publishes the opening ticket and the proxy's wanted input mask as one decision.
Only the still-live opening can take the dock for Chat; an obsolete receipt cannot paint it.
Closing an active Chat therefore goes directly from panel to bar, not through a hidden picture
while waiting for the bar's mask. Fullscreen still requests a hidden picture. The glass grows
from the peek (from the pill on a direct open), while Kumo moves to the header. The same 150 ms
curves drive Chat growth and withdrawal. Every retarget starts a new path from the last drawn
picture, so reopening during withdrawal does not snap. A fresh display or scale ends the old motion.

On the Mac, AppKit mounts the panel and makes it key on the main thread. Full motion holds the
last picture until the frame after that opening's controls are admitted, so setup doesn't spend
the growth curve. This delays neither focus nor typing. A close, loss of placement or reduced
motion doesn't wait for admission, and a late answer can't release another opening. Windows
starts growth at placement as before.

The field installs the shape of the placement the dock confirms when that step runs, and takes the
foreground only while that placement is still current. One owner per opening (`panel/fit.rs`)
keeps the newest confirmed placement, the one whose region is installed, and the single shaping
step allowed out. A placement confirmed before the frame answer is where the panel opens; a step
that finds a newer placement shapes again instead of refusing; the opening is activated at most
once, within the arrival's deadline. A field that already holds the foreground goes mouse-passive
and is reshaped within its own deadline, and takes the pointer only once the newest placement's
region is installed. Only losing the placement, or an unfinished arrival's deadline, ends the
opening.
Animation does not resize the panel window and typing does not wait for the motion to finish.
Each field frame clips to its sampled rounded outline in panel-local coordinates. The overlay
and the field window present independently; a shared sample does not synchronize their scanout.
The editor stays mounted at its final position behind that clip, including when motion reverses.

The panel's native marker identifies its HWND by parent, lifetime and process. The panel stays
mouse-passive until its explicit foreground request succeeds. If the field then fails to confirm
focus, the panel returns the foreground it acquired before retiring, unless the user has already
switched away. A reopen waits for the previous opening to retire its foreground claim, including
a return deferred by a dock placement. Failure to place, shape or activate it ends the opening.
A refusal discards a partial first window but hides a reused
window without destroying its mounted field. Its callbacks then identify the field, not the
opening: an Escape is reported for an opening only once its panel was shown and while it is not
refused. The shell begins a reopen without a UI round trip, so an Escape the UI sent before it served
the reopen can be handled after the reopen began, but no later than the turn after its frame answer,
before the shape answer that shows the panel. Focus confirms only an opening waiting for its own
field focus. A hidden box stays entered, so a
composition the blur commits after a close still reaches its editor. A press from a host that
shows no visit goes nowhere (`ChatMount::composing`). Unsent words reach the pump only as a box's parked words
or a press, held in memory with a `Debug` that prints lengths; they are never logged or stored.

## Keyboard and accessibility

Choosing Open Kumochi in the tray menu opens Chat. Only while the dock's keys are heard
(`shortcut::heard_chord`) does the peek also advertise double-tapping the shortcut, independently
of its first-line hint; otherwise its hint names the menu.
The overlay and hit proxy are not keyboard surfaces. The peek exposes names and hints for its
pointer actions without advertising a keyboard stop or a separate Invoke action. Its hints name the
tray menu through `$tray`, which `Strings` fills in for every message from shell-core's
`platform::TRAY_MENU`: the notification area menu on Windows, the app's menu in the menu bar on
macOS. The native menu
offers the same Open and Retry actions with localized names, as well as Position and Quit. Retry
still requires its live offer. The tray callback receiver does not own the popup: either the
confirmed Chat handoff or a separate temporary menu window takes foreground for the menu.

The header is first in the panel's focus tree; only the active body follows it. Chat has
the draft field, Tasks adds no stop, and Settings has the section sidebar and its controls.
The selected tab keeps its `accent` pill and `foreground` label when focus moves into the body;
the others use `muted_on_card`. An outer ring marks keyboard focus on the tab itself.
The editor's focused outline uses the theme's primary color, two logical pixels wide with a
two-pixel gap. Escape outside composition may restore the previous window only if the panel
still has the foreground and the previous HWND still belongs to its original process. A confirmed
departure to another app closes without restoring. An activation change within Kumochi (any
window of its own process, such as the quit question or the pop-out) or an input-method
interaction is not by itself evidence of departure. Escape considers owned runs,
not passive task status; this shell does not start or cancel tasks.
