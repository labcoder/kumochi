# Settings

The brain owns the user's settings and keeps them in `config.toml`, in the `Kumochi` folder
in the roaming application data root (`Kumochi Dev` for debug builds, so a dev build never
touches an install).
The shell shows them and asks for changes; it never reads the file.

The optional `[voice] microphone` is the profile's last confirmed capture-endpoint ID.
Each start opens it while it is connected
([microphone.md](microphone.md#which-microphone-a-start-opens)).
An absent key follows the system default; removing the override leaves other Voice
preferences intact. Endpoint inventory, permission state and playback are not saved.

On Windows, `platform::config_dir` asks the shared resolver for the roaming root. A release
build reads `APPDATA` and requires an absolute path, just as the local data folder requires an
absolute `LOCALAPPDATA`; missing, empty or relative roots never fall back to the working
directory, and only mean settings can't be saved. Gate and debug builds take
`KUMOCHI_GATE_APPDATA` with its local half, or the Known Folder, and admit `config.toml` before
the brain reads it (see [architecture](architecture.md)).

On macOS both config and data use `<Application Support>/<product>`, where the shared lookup
asks Darwin for the current user's Application Support folder. It never falls back to `HOME`,
opens or creates the directory, or establishes that it's writable.
It is not an App Sandbox container locator.

On macOS, `platform::{read_settings, write_settings}` go through `kumochi-storage`, which treats
the settings folder's parent as the Support anchor and holds the whole chain from `/`. The
product folder must be this user's, mode 0700, with no ACL, and `config.toml` this user's,
mode 0600, with one link and no ACL. Neither is ever re-secured. Both are checked again, ACL
included, after a read, before a save's rename and before a save is reported, and the whole
chain by name. Only `ENOENT` for the product folder or the file under an admitted anchor
reads as no settings; a missing anchor refuses. A save creates the product folder at 0700 when
it's missing, unlinks any leftover `config.toml.tmp` unread, writes the new text to that
reserved name with `O_EXCL` at 0600, flushes it, and syncs the anchor. It then checks the old
file, the staged copy and the folder again, and both names, renames, and flushes the folder
and the file. Both the ordinary startup's onboarding save and queued saves in a running Mac
brain use the product directory already held by the session instead of reopening the path.
They refuse stale custody rather than unlinking a staged file or publishing new settings in a
replacement folder.

A save ends three ways. It's saved; it's unchanged, because nothing was published or a rename
error left the old file and the staged copy provably where they were; or it's unconfirmed,
because a barrier, a rename error or the final recheck left the outcome unproved. An unconfirmed
save shows its change with screen holds and the screen's picture off, answers
`SettingsRefused`, and refuses every later change until a restart reads the file again.
Windows and Linux never report one.

Linux and macOS unit tests use the same settings writer with an explicit scratch directory. Run
the macOS tests only in a private, sandbox-confined, single-writer scratch root. The adapter
renames a synced sibling, then syncs the existing directory entry. macOS uses plain directory
`fsync` followed by a full sync of the retained file; Rust's `File::sync_all` requests a full
sync, not plain `fsync`, on Darwin. A rename I/O error or a failed post-rename barrier stops
the test process rather than acknowledging either success or an unchanged file. A reader
already holding the old file can still read it after the name points to the new file.
This is a fixture path, not a production write adapter.

## Working quit warning

`config.toml` stores `warn_on_working_quit` as a top-level boolean. It defaults to `true` for
new profiles, older files without the key, and unreadable or mistyped values. The shell owns
the confirmation. Once the user confirms Quit with the opt-out selected, the shell can send
`SetWarnOnWorkingQuit(false)`. NativeShell's General switch sends the same operation to
turn the warning on or off. It reads the confirmed preference and disables when the Settings
host lacks an admitted generation or the preference is unknown. While saving it stays focusable
but won't send again. Its polite status keeps the same text node mounted, taking no space
while idle, so the first saving or refusal message is a text change. The brain uses the
same ordered save and reply as other settings. An accepted dialog opt-out clears the
warning's save error even if the dialog was canceled; only an answer for a still-authorized
quit ticket can quit. A refused or unconfirmed save does not change the warning in the running
profile; a restart reads the file again.

General's **Cancel Quit** and the dialog's Cancel end the same pending decision. If the pump
accepts Cancel first, a later opt-out answer can still update the preference but cannot quit.
If the pump already accepted Quit, Cancel cannot undo it.

`SetWarnOnWorkingQuit` appends tag 22. `SettingsView` appends the boolean after microphone choice,
including in `SpokenRepliesDefaulted`; these snapshots are only exchanged between matched
builds. The tap still keeps only the settings messages' names and lengths, so a settings
change adds no payload to a recording; the recording's KTAP version follows the protocol's.

## Help instructions

`config.toml` stores one optional top-level `help_instructions` string: the person's own words
on how the assistant should help them, from Settings → General's **How Kumo should help** box.
The label names the assistant from the current settings view (the default name in the constants
file when none is read yet), so a rename shows there too, and the wording comes from the locale.

`HelpInstructions` (protocol) bounds it at `MAX_HELP_CHARS`, 2000 characters [guess]: a page is
long enough for a language, a tone and a few rules, and short enough to ride every round of a
request without crowding the conversation's bound. Several lines are allowed: CRLF and CR become
line breaks, and every other control character besides line breaks and tabs is refused. The native field refuses more at the bound and the row
shows a live count, so the limit is visible before a save. An empty box saves as no
instructions: the key is removed, and requests carry nothing. `SetHelpInstructions` appends
tag 23, and its optional text follows `warn_on_working_quit` in `SettingsView`. An older brain
ends the connection on the unknown tag rather than misreading it, and the matched-build
handshake already refuses a mixed pair.

NativeShell checks `Settings::help_error` to distinguish invalid or unsent instructions from a
brain refusal. Only an unsent draft is retried when current settings arrive.

The brain reads it with the names when a run starts, and `context::build` appends it to the
instructions of every conversation request, as the person's own block, framed under the app's
rules and closed before any rule the app appends after it. Every engine carries it because each
one sends the same built `ModelRequest`. Title and summary jobs build their own prompts, so they
don't carry it. It never reaches a log: its `Debug` prints a length, and `config.toml` values are
never logged.

## Stored shortcut

`config.toml` can store one optional `[shortcut]` table with a `modifiers` bit mask and an
optional `function` number (1–24). Bits 0–7 are left/right Ctrl, left/right Alt, left/right
Shift and left/right Win; the right Alt bit is refused, including for AltGr. No scan codes or
input history are stored. The chord is two to four distinct sided keys: at least two
modifier families, or one function key and one to three modifiers including Ctrl, left Alt
or Win. The set counts each modifier family once. It rules out printable keys, Escape,
ambiguous keys and multiple trigger keys by representation. The validator refuses Ctrl+Shift
in any sided form or superset, with or without a function key: projecting it onto Escape would
conflict with Task Manager. This also rules out the Ctrl+left Alt+Shift+Win alias. It separately
refuses Shift+Win+F23, left Alt+F4 and Win+Ctrl+F4, including their sided variants and supersets.

The settings snapshot distinguishes an override that passed storage validation, a missing
override and an invalid field. A stored custom chord is the live one only once the shell's keys
have checked it ([input.md](input.md#shortcut-capture-practice-and-binding)).
Missing or reset means the platform's default. An invalid field falls back to that default, as does
a function key this platform's keyboards can't send (F21 to F24 on the Mac), without
rewriting the field; unrelated saves preserve it and other unknown settings. A wholly unreadable
file keeps the existing read-only defaults. A paired `SetShortcut` save or reset uses the
existing atomic write and ordered answer. NativeShell's shortcut editor sends it. Nothing projects
the chord's modifiers onto an Escape registration.

## Shell editor

Accounts also composes Claude Code through `presence/settings/claude.rs`. The plain
`claude_accounts.rs` reducer owns only session-fenced snapshots, pending commands and whether
the Connect guidance is expanded. A new connection must supply its snapshot before commands
are enabled; a stale generation cannot change the row. An enqueue never changes the displayed
connection state. A failed send stays visible until an explicit successful retry.

The first Connect action expands the managed-policy notice and manual sign-in guidance without
sending an operation. Only the second action sends Connect. Discovery's authoritative `Finding`
state removes that action until a settled SignedOut snapshot arrives. Disconnect uses the shared
Cancel-first confirmation and rechecks the session and allowed operation when confirmed.
No login URL, code or credential contents reach the shell. See [Claude Code](claude-code.md).

The status panel's **Settings…** opens a retained window, the tasks panel's size and anchored
with the same work-area clamping. Kit's tabs expose **General**, **Accounts**, **Voice** and **Privacy**.
`shell-core/settings.rs` owns the plain drafts, validation, per-field saving and errors.
`shell-core/settings/saves.rs` routes a save through the current link and returns redraw and
follow-up decisions; the host executes the native effects, such as revoking screen consent before
a save or following the microphone choice after a successful enqueue. `presence/settings/window.rs`
owns the window; `presence/settings/mod.rs` owns the shared view frame, retained Kit inputs and
subscriptions. `general.rs` and `accounts.rs` compose their tabs from Core's choice rows and account
status lines without another settings entity. Name-save status sits on the label row, so
waiting for an answer does not move either input or the rows below. The UI thread never waits.
The Hold to talk checkbox calls Presence before updating its local notice. This leaves the
Settings view free for Presence to refresh Stop synchronously when cancelling a live hold.
The plain model also retains the brain notice across reconnects and fences incoming settings
by connection generation before changing any draft, save slot or saved view.
Taskbar reselects return a no-op, distinct from a refused send, so the host doesn't show a
failure or clear an existing notice when no change was requested.
A current link refusal also returns a dock rollback as soon as the optimistic choice changes,
so native placement doesn't wait for a settings snapshot that can be lost on disconnect.

**Model** (`shell-core/settings/model.rs`): Presence hands each `DataToShell::Models` catalog to
the settings model, which keeps one per connection and drops them on disconnect.
`set_image_models` keeps the image answer that came with a catalog, and `takes_images` says
whether a choice's model takes an image: `None`, unknown, when that connection's newest catalog
doesn't say, and after a disconnect. An attached image goes only to a model that does
([custody](custody.md#an-attached-image)). Core presents
the offered catalogs in a fixed order (ChatGPT, Anthropic API key, Claude Code) and preserves each
catalog's model ranking. It checks the newest queued or saved choice by connection and slug, so
moving rows or showing the same slug on two connections doesn't change what's checked. General
also keeps keyboard focus on the same connection and slug as rows move within a link generation.
If that radio disappears or the link reconnects, focus returns to the Settings frame instead
of the row that took its place. General draws one radio per choice and asks Core to send
`SetDefaultModel` with the newest choice's wanted effort on the same connection, else `Low`.
NativeShell's model picker sends a whole choice, its level included, with `send_model_choice`.
The brain resolves the actual request effort at admission; this layer doesn't rewrite
the saved choice to match the catalog.

**Picker** (`shell-core/picker.rs`): the model and thinking picker, the one popover both the
message box's chip and Settings › Models open. `Picker` holds one open popover's search, what it
has picked and where the keys are; its host draws `rows` (the catalogs in the order above,
filtered by name or slug) and `levels`, and sends each `Outcome`'s choice. NativeShell pairs the
popover background with its semantic foreground for choice labels and ticks in both appearances.
Hover and keyboard highlight change the fill, not the ink. The levels are always
the picked model's, never the highlighted one's, so they can't change under a pointer on its way
to them, and a search that hides the picked model leaves them alone. A model click picks it and
stays open, keeping the level when the model lists it, else the nearest below (`effective_effort`;
the catalog carries no per-model default); a level click, a double-click or Enter picks and
closes; Esc closes, keeping what was picked. `chip` uses the [same rule as admission](runs.md#availability)
to show the effective level, Provider default for an omitted key effort, or no level on a local
model. It says Pick another when the catalog can't supply the model or a required level.

Enter or blur validates with the protocol's name types and queues the change. An unchanged
normalized name sends no operation, including inline renames. While saving, that field is readonly and says Saving…;
the other field remains usable. A refused save restores its authoritative value and keeps its
inline error until that field changes again. Cancelling an edit restores the last received
value without sending it. The user-name field maps blank input to `None`.

Every accepted field operation, including an inline assistant rename from Tasks, enters one
FIFO. Only `answer: true` consumes its head and clears that field's saving state. The preceding
settings error (`SettingsRefused`, `ConfigUnreadable` or `VoiceUnavailable`) belongs to that head; any other
`UserError` is a general brain notice and never fails a pending save. `answer: false` updates
saved values but never completes an operation. Errors remain after the refused answer. An answer to another field cannot erase
them. An unconfirmed renewal still reaches the account row, but cannot take the notice
from a refused save: its setting owns both the row warning and **Check settings**.
A successful retry of the field that produced the dock notice clears that notice and
its full typing-panel explanation; an unsolicited view or reconnect does not. The status panel shows
only **Check settings**, not recovery prose, until the dock's peek returns. The full explanation remains
beside the field and in the typing panel. A new turn also clears the retained typing/dock notice.
Transport errors clear on a view from the current connection, never on a stale view. An inline
rename refuses with saving, offline or retry feedback without adding an error to a Settings
field. Cancelling a field while its save is in flight leaves that draft and save intact.
Disconnect drops all in-flight slots; the replacement connection must first supply its view
before new saves are available. A late answer from another generation is ignored.

The **Max frame rate** radio group sends its choice at once and checks the newest queued choice
right away, before the brain answers. Its slot in the FIFO belongs to no field, so its answer
completes no field and its refusal marks none. Choosing the current value sends nothing.
NativeShell's row is a dropdown: it keeps a refusal's reason (`frame_rate_error`), a send the link
refused included, and says Saving… while any of its writes is out. See [frame rate](frame-rate.md).

The Voice tab adds SpeechInput's existing `SetSttUnload` preference to the same settings FIFO.
One idle-policy write may be pending; its requested radio stays selected with Saving… while
further choices are disabled. Only its ordered `answer: true` settles it. An unsolicited view
does not complete it; a refusal restores the authoritative choice and remains visible until
a successful retry of that setting. A failed enqueue never changes the saved value. Disconnect
clears pending policy and voice status, and generation checks reject late snapshots.

**Speak answers aloud** uses the same FIFO with `SetTalkBack`. It saves on toggle, including
when leaving Settings, and a refused write restores the saved value. Like the other voice
preferences, it can be set before a model is installed and does not install one. Legacy
receives the saved answer on the same connection. On a queued pair the toggle is refused
while a turn is reserved, a hold is unsettled, or a reply is still active. The user can try
again when idle; there is no deferred save. A successful offer closes new turn and capture
admission until the ordered answer. A changed answer for that save ends the pair and
reconnects without counting as a connection loss; Settings reads the next pair's saved value.
Hiding or removing the exact active reply's thread ends its control side, but the pair still
waits for the reply's data end and any speaking quiet receipt before allowing a change.
When successful Spoken Replies setup supplies the default (On for an unset preference),
a queued pair opened Off gets the tagged `SpokenRepliesDefaulted` snapshot instead of an
ordinary Settings change. The shell waits until no voice setup is pending, verifying,
downloading or loading. An Install answer precedes the first voice report, so only a voice
report can end that wait. Failure and cancellation count as finished too. Until then the
Voice tab gives no restart advice. Off or a disconnect clears the deferred default.
On a link that can reconnect, the shell then offers On once through the link switch the
**Speak answers aloud** checkbox uses, skipping its already-on check. An idle pair takes it, and its answer reconnects
the pair in the saved mode, so the next reply speaks without a restart. A busy pair refuses it
without an error and nothing retries: it speaks no new replies until its next ordinary
connection, while the setting shows what was saved and the Voice tab asks for a restart.
A capped link skips the offer and keeps that advice rather than replacing its budget. An
accepted save closes turn and hold admission until its answer, as any Talk-back save does.
That snapshot doesn't answer any queued preference write. An explicit Off still saves normally
and clears the difference without re-registering.
The registered mode still governs hold release. An explicit On racing the default only
reconnects if its own write succeeds; an On snapshot after a refusal reflects the default.
If the pair drops with an Off save pending, its replacement waits for that save before
advertising a playback mode. If the opening deadline expires first, the pair never registers.

The control reader forwards the whole `VoiceView` to the settings model with its connection
generation. Each part's status comes only from that snapshot, not its saved preference. The
backend still owns idle timing and physical-release ordering; this UI adds no timer,
microphone or hold behavior.

`VoiceHost` separately names the model owners available in this build. `voice_section` offers
no operation or restart advice for an unsupported part, even if it receives a model snapshot.
It keeps the saved preferences intact. A supported part awaiting its first snapshot still has
unknown status. Microphone support is independent: no observer is neither a permission denial
nor a report that there are no devices.

The two rows use the same setup control. NotInstalled offers Install and recoverable Failed
states offer Retry; both send `InstallVoice` for that row's part, which can verify or fetch files.
Only unloaded SpeechInput offers Load, which sends `LoadSpeechInput` and cannot fetch.
Verifying, Downloading and Loading offer the existing global `CancelVoiceInstall`.
Fluent help and the button's accessible name explain that it covers all pending voice setup,
keeps installed files and cannot stop some loading or finishing work, including startup.
There is no model selection, removal or automatic setup on this page.
If a model owner could not start for this process, the row calls for a restart instead of
offering a retry that cannot run. A load failure with a working owner remains retryable.

The row captures the accepted Voice generation with the specific part and action. Before
enqueue, the model checks the current Session against that generation and requires an
authoritative Settings view, unchanged action eligibility and no pending
request for that part or global Cancel. An old Load cannot become a download-capable Retry, and
an old same-action callback cannot target a replacement connection. Disconnect clears voice
status and pending requests; none is replayed. The shared settings FIFO keeps refusal/send
feedback on the initiating row, separate from authoritative model failure keys. Unsolicited
or stale settings cannot settle a request, and unrelated successes cannot clear its refusal.
A pending Cancel disables setup for both parts, not preference writes. An ordered answer
settles only its request slot and never changes model state or proves release. After an
accepted cancel, the part can remain Loading or become Ready. Only generation-fenced Voice
snapshots update the displayed model state.
Global setup Cancel touches the local hold only if the current input snapshot also shows
setup in progress and the request was queued. A stale or output-only Cancel doesn't
interrupt an unrelated hold.

Settings keeps a named tab selection for recovery openers, keyboard navigation, and the selected
content. Only the Kit tab bar takes a numeric selection and reports a clicked index.
Scoped Ctrl+Tab and Ctrl+Shift+Tab actions cycle the four tabs through `select_tab`, wrapping
in either direction and returning focus to the Settings frame, whose border shows that focus.
The pinned Kit tabs are not keyboard focus targets. Tab and Shift+Tab reach the selected tab's
controls in normal order; Space activates a focused radio. Switching tabs retains drafts and
uses the existing finish-edit/focus path, without changing Escape dispatch.
If an authoritative update removes the focused control, a retained focus-lost subscription
uses GPUI's surviving-ancestor target, falling back to the Settings frame. Ordinary focus moves
and Voice updates do not request focus; asynchronous removal preserves the Settings key context.
Speech model actions run through Presence before returning focus to the Settings frame.
ChatGPT Sign Out consumes the originating confirmation before asking Presence to act.
Neither action holds the Settings view during cancellation, so Presence can refresh Stop.
The confirmation always warns that sign-out may remove the local app registration and that
signing in again registers it anew if removed. The brain can learn that the plan is unavailable
before Settings sees the updated snapshot, so the warning does not depend on the displayed plan.

The Voice tab reveals the focused group within its scroll viewport, including when tabbing
back from Stop. The Spoken Replies action keeps focus while its request is pending; if the
next snapshot removes the button, the group's focus context survives.
The Voice tab explains that playback also needs an audio output; model status alone doesn't
show whether a reply can play.

Settings stays visible when deactivated. With Settings focused, Esc stops work, then clears a
drawing, then cancels the active field edit; another Esc dismisses. The close button also
dismisses it. The status panel is hidden while Settings is open; close Settings to reach Retry
there (Retry is also in the dock's native menu). General has Quit on the same guarded shutdown
path as the tray. Opening the typing panel or Tasks, or choosing a tray position, uses the same
dismissal path: save an active edit as a blur would, hide the window, and use the
existing platform presence functions to restore the previous foreground when still owned.
Reopening Settings from chat recovery selects the action's tab without resetting a pending
edit. The ordered answer settles it as usual, including restoring the saved name and showing
the error on refusal.
Every one of those closes, a hold's start included, also cancels a `ChatGPT` or Claude Code
sign-in that Settings' own buttons started and that hasn't ended (`settings_chatgpt` and
`settings_claude`, with the marks and rules of [onboarding](onboarding.md#rules), but no
adoption after a restart).
A sign-in started from chat isn't Settings', so it's never cancelled here.
Local validation or send errors keep **Settings not saved** on the dock even after dismissal.
The retained draft and inline error remain available on reopening; correcting or cancelling
the edit clears the local indicator. General brain errors use **Needs attention**, not
**Check settings**.
No additional platform-specific code is needed. See [panels](panels.md#settings-panel) and
the [user guide](../user/settings.md).

## Dock position and taskbar preference

`DockPosition` travels in the settings snapshot and uses nine snake-case names in TOML.
The brain persists it through the same atomic save path as names. `show_in_taskbar` is a
saved boolean, false by default. General exposes its checkbox. The shell applies the effective
taskbar choice after an admitted pick, an accepted snapshot/answer, or a refused change.

General's three-by-three picker reads the model's effective dock choice. Its change uses the
same send path as the tray but placement without dismissal, keeping Settings attached to the
dock. The version/build row displays `protocol::BUILD_ID`; Kit's Clipboard control copies
that same value. Its click handler writes the configured value to the clipboard and shows a
check icon for two seconds. A headless interaction test reads the copied contents; native
keyboard behavior remains unverified.

Taskbar choices use the existing answer FIFO, with a distinct slot kind. The newest unfailed
pending choice wins until an answer supplies the saved value. The checkbox is unavailable
without an authoritative view. Failed admission leaves the selection unchanged and General
explains the failure; no taskbar intent is replayed after disconnect. A taskbar refusal keeps
its own reason for the connection and saved choice. Another row's refusal or retry doesn't
replace it, and a taskbar answer leaves that row's warning alone. A taskbar refusal replaces
an older general notice that belongs to no failed setting, without clearing the account row.
The dock's global status includes taskbar failures; Bar position reports only its own failed save.

On Windows, `platform/windows/taskbar.rs` owns a separate unowned zero-area window at the
primary monitor origin. It uses `WS_POPUP | WS_SYSMENU` and exactly
`WS_EX_APPWINDOW | WS_EX_NOACTIVATE`, a display-name constant and the shared stock icon.
`SW_SHOWNA` shows it without focus; turning the choice off destroys it. No existing window's
styles or dock proxy change. GPUI's Windows options do not expose this taskbar policy.
Active/restore/minimize messages open the existing status panel; Close requests the same
idempotent Quit as the tray. Move, Size and Maximize are consumed so they cannot bring the
window into view; all other system commands retain the OS's default handling, including
screen saver, monitor power and keyboard shortcuts. `TaskbarCreated` hides/shows the same HWND for
Explorer to rediscover. Native refusal leaves the desired preference intact and adds a
localized General/status notice, separate from backend save errors. Disconnect leaves the
last applied native state until a new authoritative snapshot arrives.

The mechanism follows Microsoft's documented APPWINDOW/NOACTIVATE rules, not calibrated
taskbar observations: UIA and MSAA both failed an ordinary-window positive control. Native
window lifecycle tests are ignored in ordinary gates and require an approved window turn.
Actual button visibility, click, Alt-Tab's blank preview, taskbar Close and Explorer restart
remain owner installed-build checks. The Mac's [Dock presence](shell-nsh.md#the-mac)
follows open normal windows, not this Windows preference.

A tray pick moves the dock immediately and joins the settings answer FIFO when admitted.
While disconnected or the control queue is full, the model retains only the newest unsent
pick. Every current-generation snapshot attempts to flush it. The effective position is the
unsent pick, then the newest queued dock choice, then the saved position; older answers
cannot pull the dock back from a newer choice. Disconnect retains an unanswered dock setter
for replay, which is safe because it is absolute. A replacement snapshot already containing
that replayed value suppresses the redundant write. An explicit same-value pick still writes,
so the user can replace an invalid stored value that loaded as the default.

A refused answer restores the saved position unless a newer intent remains, and never
replays that refused intent. A successful answer clears a refusal only for the same setting
kind, independent of its value. Settings answers stay pipe-ordered and generation-fenced.
Snapshot restoration uses placement without panel dismissal; tray choices retain the usual
dismissal behavior. The existing layout and native placement interfaces are unchanged.
After a placement lands, open surfaces follow the new anchor without changing visibility,
focus or size. A moved anchor ends any active screen selection because its input geometry is
no longer current. Under `--gate-observer`, snapshots leave the launch seed unchanged so
the observer's recorded target remains valid; persistence and replay still work normally.

## Accounts

`shell/accounts.rs` retains the authoritative AccountView inside Settings. It never invents
SigningIn or SigningOut, and queues no operations for reconnect. Accepted operations disable
account controls until the next current-session view; a failed send leaves the state intact
and explains the failure inline. Errors survive their first following view, even when that
view changed. A later different view, an accepted operation or disconnect clears the error.
The snapshot and errors are fenced by connection generation, not by a settings answer FIFO.

`presence/settings/accounts.rs` renders the snapshot with recovery taking precedence over plan
status. Busy can Retry to acquire the account after the other session exits. Local sign-out
cleanup and remote confirmation are independent: Running shows no remote warning; Refused
and NotDurable say “hasn't confirmed yet”; only SignedOut says “didn't confirm”.

Sign out opens a Kit confirmation through `confirmation.rs`, with Cancel explicitly focused
and generic Enter-to-confirm disabled. Acceptance rechecks the session and state before
sending SignOut. Cancel, Esc and Confirm release the dialog's ownership; a refused open never
takes it. Leaving SignedIn or disconnecting retires and closes the owned confirmation even if
focus has moved outside it. An outside focus target stays put; otherwise Kit restores focus, and
a removed trigger falls back to the Settings region. Switching tabs or hiding Settings also
retires the confirmation before closing it. Sign out can open again during a previous dialog's
exit: accessible Click actions stay with the button's own one-shot decision, so a stale action
can't click through to the replacement.
Manage usage uses the fixed protocol URL and GPUI open_url through a keyboard-capable Base
Link. No new platform adapter or credential access is added.

### Accounts presentation

Accounts separates its provider/identity header, status, recovery details and actions.
Sign out stays content-width in a separate actions row. Cleanup failures emphasize the
local saved-sign-in risk under “On this computer”; an unconfirmed remote outcome remains
secondary under “At OpenAI”. A stuck cleanup says “Sign-out needs attention”, not that it
is still progressing. Backlog errors have a short lead and separate recovery/expiry help;
new sign-in is disabled while that error is retained, without disabling Retry.

The shell's theme module installs persistent light/dark palette overrides after Kit init.
Light danger text uses the darker semantic danger palette; dark danger is unchanged. Links
retain a distinct blue palette across mode changes. Buttons draw from the shared Buttons v2
tokens instead ([buttons.md](buttons.md)).

### Offline Accounts captures

Debug builds accept `--accounts-fixture=<state> --quit-after-ms=<1..120000>` and optional
`--accounts-appearance=light|dark|large|constrained`. For example, run `target/debug/kumochi.exe
--accounts-fixture=refused-unconfirmed --accounts-appearance=light --quit-after-ms=5000`
after `cargo build -p kumochi-shell`, since only the old GPUI shell has it. Fixed states cover waiting/offline, signed-out/unconfirmed,
signing-in/busy, enabled/no-email/declined/unavailable, retry/sign-in-again, signing-out,
refused/refused-unconfirmed, not-durable/not-durable-unconfirmed, confirmation and backlog.
`general-error` opens General with a locally rejected empty assistant name, for checking
the semantic danger palette outside Accounts. The invalid draft never sends an operation.

The fixture branches before normal startup: no instance lock, capability/credential read,
brain/link, presence observer, Raw Input or global Escape registration. It opens the real
SettingsView over synthetic snapshots with no Presence owner. Account commands cannot send;
Manage usage is inert. State and appearance flags reject missing, mistyped or duplicate
values; the fixture requires a bounded quit deadline and quits automatically. The module,
snapshot factory and fixture-only view state are excluded from release builds, which refuse
the fixture flags. Valid Accounts fixtures bypass ordinary logging. If diagnostic flags are invalid
and the shell log can be opened, it records one fixed reason with no argument values before exiting.
These renders prove UI states, not real authentication or credential cleanup.
`constrained` keeps the normal 768×544 logical window while using 24 px base text, rather
than growing the window with the text. The existing Settings content region owns scrolling.

## Config keys

| Key | Type | Default |
|---|---|---|
| `assistant_name` | 1–24 characters | `Kumo` |
| `user_name` | 1–24 characters, or absent | absent (unset) |
| `onboarded` | boolean | absent: `true` for a profile in use at start, else `false`; a known fresh profile records `false` before ordinary use |
| `onboarding_from` | `welcome`, `language`, `greeting`, `your_name`, `accounts`, `permissions`, `voice`, `shortcut` or `ready` | absent or invalid: `welcome` |
| `max_frame_rate` | 30, 60, 72, 120 or 144, or absent | absent (Automatic) |
| `default_model` | a table: `connection` (`ChatGpt`, `ClaudeCode` or `AnthropicKey`; absent means `ChatGpt`), `model` (a model slug) and `effort` (`Low` to `Max`, any case), or absent | absent until a catalog is read, or until Claude Code is the only connection |
| `local_server` | a table: `endpoint` (`127.0.0.1:<port>` or `[::1]:<port>`), `model` (the id the server lists, up to 1,024 bytes) and `pictures` (a table: the `endpoint` and `model` the yes was given for; absent means no), or absent | absent |
| `dock_position` | `top_left`, `top_center`, `top_right`, `middle_left`, `center`, `middle_right`, `bottom_left`, `bottom_center`, `bottom_right`, or an along-edge table | `top_center` |
| `show_in_taskbar` | boolean | `false` |
| `auto_update` | boolean | `true`; anything else there, or a file that can't be read, counts as `false` ([updates](updates.md#the-check)) |
| `[update] serial`, `checked`, `newer` | written by the brain: the highest serial of an update answer this profile accepted, when one was last read in Unix seconds, and the version the last answer offered this computer, if any | absent |
| `[appearance] look` | `match_system`, `dusk` or `day` | `match_system` |
| `[appearance] backdrop` | `glass`, `blurred` or `solid` | `glass` |
| `[appearance] kumo_rate` | `balanced` or `uncapped` | `balanced` |
| `[appearance] dock_width` | `small`, `medium` or `large` | `medium` |
| `[voice] talk_back` | boolean | `false` |
| `[voice] stt_unload` | `kept`, `15m` or `1h` | `kept` |
| `[voice] spoken_language` | `en`, `es`, `fr` or `pt-BR`; Settings changes it from the next answer | `en` |
| `[voice] hold_to_talk` | boolean | `true` |
| `[voice] show_screen` | boolean | `true`, or `false` when `screen_holds` was refused |
| `help_instructions` | free text, 1–2000 characters, several lines | absent (none) |

**An along-edge dock position** is stored as `[dock_position.along]` with an `edge` string
(`top`, `bottom`, `left` or `right`) and an integer `permille` from 0 through 1000.
Invalid values read as `top_center` and stay on disk until explicitly replaced. An older build
also reads an along-edge entry as `top_center`. The nine named values don't need migration.

**Onboarding** is owed while `onboarded` reads `false`. With no `onboarded` key, a profile
already in use counts as onboarded: at start the account's first load is a signed-in ChatGPT
account, or the store has ever issued a run. The brain works this out once, before any shell is
served. A readable, unmarked profile with no run history and a signed-out account records
`onboarded = false` before use, so signing in or chatting after Finish later won't complete
onboarding on the next launch. Explicit or malformed keys aren't overwritten by this check.
If the write is refused, this launch still owes onboarding and includes the marker in
the next successful settings write. Without a successful write, another launch might not
remember it after use. An unconfirmed write freezes settings writes until restart.
`FinishOnboarding` writes `onboarded = true` and removes `onboarding_from`; `onboarded = false` asks for onboarding
again. `CompleteOnboardingStep` stores the step after the one completed in `onboarding_from`,
only when that is further than the stored one. Completing `accounts` records `permissions` on
both platforms, `permissions` records `voice`, `voice` records `shortcut` and `shortcut` records
`ready`, without finishing onboarding. A build without a Permissions page resumes at Voice.

**Voice settings** live in a `[voice]` table. `SetTalkBack`, `SetSttUnload` and `SetHoldToTalk` save
`talk_back`, `stt_unload` and `hold_to_talk` through the same queue and atomic save as every other change, and
`SettingsView` is their only wire home. A bad value, or a `voice` key that isn't a table, reads
as the default and stays on disk until the user sets that key. Setting one where `voice` isn't
a table replaces it with a table. Every other key in the table survives each write, including
`installed` and `removing`, which the voice installer owns. Both list parts by their folder
names, `speech-input` and `spoken-replies`. A part in both counts as removing. Start-up loads each
installed part, and an install adds its part to `installed` under epoch 0 once it has loaded (see
[voice](voice.md#the-installer)).

Missing `hold_to_talk` uses the named on-by-default choice; a present value of the wrong type
fails closed to off without rewriting the file. Its setter changes no other voice preference.

`show_screen` is whether a hold (never a typed message that asks for the screen, which carries its
own consent) may also show the model a picture of the screen, taken when the
hold is released. `SetShowScreen` saves it. A press the link can't take keeps the saved value and
shows the row's unavailable line, which a new press replaces and a disconnect clears. It has
its own key so that `screen_holds`, a choice about the window under the pointer, is never read
as consent to the whole screen. A file without `show_screen` reads as `DEFAULT_SHOW_SCREEN`, on,
with one exception: someone who refused the window's picture isn't switched to the whole screen
unasked, so a `screen_holds` that is stored off, or isn't a boolean and so reads as off, makes a
missing `show_screen` off too. A value of the wrong type reads as off, and so does a file that
can't be read. Only a stored `false`, under either key, counts as the user's own Off, which leaves typed
messages their offer; the others offer nothing. The Privacy tab's checkbox sends the op (`presence/settings/privacy.rs`);
`screen_holds` keeps its key, and no interface sets it any more. `ScreenHolds` speaks for `show_screen`
([ipc](ipc.md#screen-holds)). The brain checks it when a screen hold is recognized, released and run, and turning it
off withdraws every run's screen picture ([engines](engines.md)). `screen_holds` withdraws
nothing.

`removing` names a removal that hasn't finished. At start-up, before anything is served, the
brain deletes each listed part's folder under `%LOCALAPPDATA%\<product>\models` and then queues a
write that takes the part out of `removing`, under epoch 0 like the default model. Every
folder from the drive's root down to `models` stays open while the part is deleted, and the
deletion never follows a reparse point: a junction or link on the way, or a folder another
account could change, deletes nothing and leaves the part listed. Each entry is deleted with
POSIX semantics, so its name leaves the folder as Kumochi's handle closes, even while another
process such as a virus scan still has the file open. Without that, the file would stay listed
until the scan let go, and its folder couldn't be deleted. Only a volume that refuses POSIX
deletes gets the older kind. A folder that's already gone counts as deleted. A folder that can't be deleted stays listed, so the next
start tries again. An unknown name is never deleted, and stays in the list. A removal at run time
deletes the same way (see [voice](voice.md#remove)).

`InstallVoice` and `CancelVoiceInstall` are answered accepted when they reach the front of the
queue, with nothing written by the op itself (see [voice](voice.md#install-and-cancel)).
`RemoveVoice` is answered by its removal intent's write (see [voice](voice.md#remove)). All three
are refused when there's no models folder: each is staged in queue order like any change, then
refused with `Error(VoiceUnavailable)` and its one
`Settings` answer, with nothing written. The refusal comes after the config read, so while
`config.toml` is unreadable they're answered `ConfigUnreadable` like every other change.

`default_model` is the model a thread with no choice runs on. The brain's automatic repairs use
`SettingsOp::SetDefaultModel` under epoch 0, which no connection has, so a shell hears only the
settled `SettingsView` (see [accounts](accounts.md#model-catalog)). Explicit user changes remain
unconditional; queued epoch-0 repairs recompute against the latest committed choice and catalog
at the write boundary, so they cannot replace an acknowledged choice on another connection. A
repair with nothing left to write, or whose recompute lands on the other connection's half,
changes nothing, pending holds included.
The raw table reads as absent, valid or invalid intent. A table missing only `connection` means
ChatGPT. An unknown effort keeps the connection and model, displays Medium and wants Low at
execution without rewriting the table. ChatGPT still resolves that Low against the catalog.
A malformed table that names ChatGPT or no connection, or a value
that isn't a table, reads as absent with an `invalid setting` warning, so the next catalog read
repairs it. A table naming another connection that doesn't decode (an unknown or mistyped
connection, a missing or bad model or effort) is invalid intent: it has no display choice, and
catalog repair and unrelated settings writes leave it as it is. Until the file is fixed, on a thread
without its own saved choice a typed run ends with `ModelUnavailable` and Open Settings, or
`SignInNeeded` while signed out, as it does while `config.toml` is unreadable; a hold ends with
`ChoiceChanged` after recognition (`NoConnection` when no account is ready), and title and summary jobs stop quietly. An invalid
`default_model` is never rewritten; remove the key to reset it.

`local_server` is the model server on this computer the user saved. The brain checks it as it
starts, after each save, when asked again and when a turn comes to one that isn't ready, and never
while `LOCAL_CHAT` is off (see
[engines](engines.md#the-local-servers-check)). Nothing else names the server: choices and tasks
carry a name worked out from that endpoint and model, so changing either one, here or by hand, makes
it another server, and changing it back makes it the same one again.
`pictures` is the user's yes to sending screenshots to this server, whose model they say can read
them. It holds the `endpoint` and `model` it was given for and counts only while both equal the
table's own; putting an edited one back makes it count again. It's separate from `show_screen`, which
still decides whether the screen's picture is taken at all. A table whose endpoint or model is missing
or isn't readable names no server and stays on disk.

A local model is saved as `default_model` only while its server is ready and lists it; a choice saved
earlier stays while the server is away. With no saved default and ChatGPT signed out, the saved server's
model stands in as the default. `SettingsView` shows it as one, and the settings go out again when it
comes or goes, but nothing is written.

`SetLocalServer(Some(LocalServer { address, model, pictures }))` appends tag 24 and saves the table,
and `None` removes it. The address is a `LoopbackAddress`, so a message naming any other host, or a
port of zero, doesn't decode. After each attempt, even a refusal, the brain checks the server left
saved; a removed one is retired in the same step. While `LOCAL_CHAT` is off a save is refused as `LocalOff` and nothing is
written, though a removal still works. `CheckLocalServer` appends tag 25: it checks the saved server
again and writes nothing. `ListLocalModels(address)` appends tag 26: it reads what the server at that
address lists, to pick from, and writes nothing either ([engines](engines.md#the-local-servers-check)).
The shell's side is [below](#the-model-server-on-this-computer).

**Names** follow one rule, checked by `AssistantName` and `UserName` in `crates/protocol` on
both sides: trimmed, 1–24 Unicode scalar values, one line, with no control characters and no
U+2028 or U+2029. A name that breaks the rule fails to decode, so a shell sends only names it has
checked. An empty user name is `None`, never an empty name. A name's `Debug` prints a length, and
nothing logs a name, a value from the file, or the TOML parser's messages. Every `SettingsView`
also names `main_thread`, the store's main thread, whose row the shell labels with
`assistant_name`. The shell uses the latest received settings for that label, falling back to
`protocol::constants::DEFAULT_ASSISTANT_NAME` before any `SettingsView`, including in search
results and the input-target label. An inline rename of Kumo sends `SetAssistantName` and
keeps the previous displayed name until the next `SettingsView`; it never edits the empty
stored title. A settings update preserves the draft, keyboard focus, viewed task, input
target and selection revision, so saving a name never switches conversations.

## Changes

```mermaid
sequenceDiagram
  participant S as Shell
  participant C as Brain core
  participant W as Write (blocking pool)
  C-->>S: Settings(view, answer: false), before Scenes
  S->>C: Settings(SetAssistantName)
  C->>W: stage on a copy of the table, write config.toml.tmp, sync, replace
  S->>C: Stop (served while the write runs)
  W-->>C: written
  C->>C: the staged table and view become the settings
  C-->>S: Settings(view, answer: true)
  Note over C,S: a refused or failed change sends Error(key) just before its answer
```

- At most one write is in flight, off the core loop, so a slow disk never delays Stop or Pong.
  Changes that arrive meanwhile wait and are applied in order.
- Each change gets exactly one `Settings` with `answer: true` back, in order, while the
  connection that sent it lasts. A refused or failed change gets an `Error` first
  (`ConfigUnreadable` for a bad file, `VoiceUnavailable` for an installer op, otherwise
  `SettingsRefused`), then the unchanged view, so
  the shell's field goes back to what's saved. After an unconfirmed save, that view is the one
  it took, with the screen off. An `Error` only ever comes just before an
  `answer: true` view. A `Settings` with `answer: false` answers nothing: it's
  the connection's first frame, or the settled settings after a change another connection sent.

## Across connections and Quit

A change the brain has read is written even if its shell is gone: the queue keeps moving while
no shell is connected, and Quit and close write what's left before they end.

- **A later connection** gets the settings as saved so far, then, as each earlier connection's
  change is saved, the settled settings with `answer: false`. An earlier change's refusal is only
  logged: it sends no `Error` and no view, except that an unconfirmed save sends its view with
  `answer: false`. So a new shell's own changes are answered only by `answer: true`, and nothing from a
  gone shell can pass for one.
- **Quit** writes the queue within its one absolute deadline (2 s from the accepted Quit). A
  change still unconfirmed then is logged by count, with no value. The runtime then shuts down
  without waiting for a write stuck on a slow disk, so Quit still ends on time. That save is
  unconfirmed, not lost: the write may still finish before the process exits. Either way
  `config.toml` is the whole old file or the whole new one, because it's only ever replaced.
- **Close** (the shell gone for good, or from another build) gives the settings the same 2 s
  budget. Its waits for ended runs and for the store each keep their own 2 s, so closing as a
  whole can take longer.
- A change becomes the settings only once the file is replaced, so a failed write changes
  neither memory nor disk. An unconfirmed one (macOS only) is taken with the screen off, typed
  messages included, and every later change is refused until a restart. A leftover `config.toml.tmp` is never read; the next write overwrites
  it.
- Keys this build doesn't know survive every write, so a newer build's settings outlive a
  downgrade.

## Voice section

NativeShell uses the same wrapping action strip for Voice model actions and Connections.
Voice keeps ordinary single-action rows compact; multiple actions or enlarged text get a
full-width strip beneath the model status.

`shell-core::settings::Settings::voice_section` projects the saved choices and the current
brain's `VoiceView` into one framework-free section. Use voice saves the hold-to-talk choice,
Speak answers aloud saves talk-back, and Free memory when idle sets the speech-input unload
policy. All three retain the ordered Settings answer, pending and refusal behavior.

Hearing you and Talking back read their exact installed model-file sizes from the shared
catalog (670,478,772 and 65,051,089 bytes), and use the brain's checked byte counts while
downloading. The view passes the offered intent to `Save::Voice`; install and retry use
`InstallVoice` so the existing downloader can reuse verified files and resume a partial.
Cancel remains one **global** setup action; when several parts can offer it, the first row
gets the button. Remove uses `RemoveVoice` for an installed part whose worker can release
it, and for a storage failure so unfinished cleanup can be retried without reinstalling.
Neither waits on the shell thread, and the row never infers completion from a request answer. Until
that answer comes, the pressed model's line says what it's doing, such as "Removing…"; a Cancel shows
on every model with a setup to cancel.

A lost brain link clears the live state and sends no settings command. With the link up, a
host-reported loss of Internet suppresses install and retry but not inspecting progress,
cancelling, loading installed speech input, or removing an installed part. If reachability
is unknown, an explicit install can still try and report the brain's actual failure. The
host can use OS reachability; it never probes a remote endpoint for this section.

**Voice language** and **Talking back in other languages** show only where `VoiceView.multilingual` is
present, which is where [Supertonic](voice.md#spanish-french-and-brazilian-portuguese) can run: on
Windows x64 with `kumochi-brain/windows-speech`, and on an arm64 Mac with macOS 14 or later in a
debug Dev build or Release's bundle, with the signed speech libraries. Windows builds without the engine also mark speech
input unavailable instead of offering to install it. The language saves `SetSpokenLanguage`.
While the chosen language's voice isn't installed, its
help says answers stay as text. Kumo's voice, Play and the restart note follow the voice of the saved
language, or the English one while the saved language's voice isn't offered.

**Graphics card voice** shows only where `VoiceView.gpu` is present: on Windows x64 with a big
enough card, or with files of [the GPU voice](voice.md#the-gpu-voice-worker) left to remove. It speaks
only beside the voice of the saved language, so Install and Retry need that one installed and a card that can run it. Without both
the row stays only while there's a setup to cancel or files to remove, and says "Can't run on this
graphics card" if the card is the reason. A reply in a language without its own voice stays text. Its size counts its libraries. A full card reads "Installed · waiting for graphics memory",
and a failure "Installed · not in use", since answers go on in the other voice. While it's ready,
Kumo's voice names it. If setup reports `VoiceRuntimeMissing`, this row offers Microsoft's
Visual C++ guide and **Retry setup**. Other voice rows have no such prerequisite check.

The host supplies observations for microphone devices, permission and sample availability.
Use stable device IDs, not list positions, and pass an action through a fresh section at
dispatch. Only a blocked microphone offers `OpenMicrophonePrivacy`; the Windows host
handles it with `ms-settings:privacy-microphone`, the Mac with System Settings' Microphone pane
(`privacy::open_microphone` in shell-core), each after reading access afresh. Both hosts fill the
row through shell-nsh's `platform/microphones.rs`, which maps a non-prompting access read and the
device list onto one `Observation`: only a denial blocks, only an allowed read verifies access,
and a list that fails is unknown, never absent. On both systems the row leaves out a device whose
ID saving would refuse or change, and one it can't read; if that leaves none, it's unknown. A permission never asked for (the Mac's
undetermined) lists the devices and says Kumochi hasn't asked for microphone access yet and that
Settings → Privacy allows it; only
a failed check says access couldn't be checked. On the Mac, a permission macOS can't read (before
macOS 14, or an undocumented value) is unsupported, not blocked. The dispatcher runs this work only
where `Aids::MICROPHONES` is on, and each backend names its Blocked button (`MICROPHONE_SETTINGS`).
Welcome's Check microphone needs a listed microphone, a system whose capture runs
(`MicOwner::CAPTURES`) and, on the Mac, access already allowed. Choosing a microphone is a local host action. Play requests a sample from the host only when the saved language's voice is
ready and playback is available, independently of Speak answers aloud. These typed host
actions do not prompt, enumerate devices, open Settings or play audio in `shell-core`.
The NativeShell mount owns those adapters, including keeping device work and playback off
the UI thread.

## The model server on this computer

`shell_core::settings::local` holds what Settings › Models says of the user's own model server.
NativeShell's `settings_view/local.rs` draws `Settings::local_section()` and sends each press as
`Save::Local(LocalPress)`, only while `LOCAL_CHAT` is on.

```mermaid
stateDiagram-v2
    [*] --> Address: none saved
    Address --> Looking: first visit or Find
    Looking --> Address: nothing answered, with the reason
    Looking --> Picking: the list arrived
    Picking --> Downloading: Download on a confirmed Ollama
    Downloading --> Looking: Finished
    Downloading --> Picking: Cancel or failure
    Picking --> Saved: Pick or Use for Chat
    Saved --> Saved: Pick, Pictures, Check
    Saved --> Address: Remove
```

- **Finding saves nothing.** On the first visible visit with no server or edit, `Discover` fills
  in Ollama's address and sends `ListLocalModels` once. No scan or poll. `Find` still accepts any
  loopback address. Only `Pick` and **Use for Chat** choose a server.
- **One download at a time.** The section offers only [missing files that fit](engines.md#downloads-through-ollama).
  On older Ollama versions the update note is about downloads; listed models keep their usual Chat status.
  While a job runs, the address and model can't change. Closing the page doesn't cancel it.
  A fresh list after success makes the model selectable. With no Chat choice or other catalog,
  **Use for Chat** saves that exact model with screenshots off. The ordinary implied default applies.
  After that default is ready, a later server check doesn't bring back the first-use button.
- **A list counts only for the address it was read at.** One that arrives after the user typed another
  address, or for a server no longer saved, isn't shown. The brain answers `ListLocalModels` before
  it sends that list, and from then on never sends an older one. So a list that arrives while a
  request is unanswered is an older request's, even at the same address, and is dropped.
- **Only a listed model is picked,** at the address its row was read at, and never one that runs on
  Ollama's servers.
- **One save at a time, to the end.** The answer to `SetLocalServer` comes before the `LocalServer`
  that tells what it left, so a taken save stays in progress until that arrives. A refused one ends at once.
- **Finding keeps the focus.** Enter leaves it in the address, and Find models isn't disabled while a
  list is read, since the system takes the focus from a disabled control. A second press asks nothing, and
  neither does one while a server is being saved, whose list it would replace.
- **One read of an address at a time.** A list read has its own place in the queue of settings
  answers, so a refused read ends the wait and never marks a setting as not saved.
- **Ask only where a screenshot can go.** `LocalSection::pictures` shows the switch for a
  confirmed model on a display-capture host, or for any saved yes so it can be turned off. A
  recheck keeps the same pair’s switch and keyboard focus, but can’t accept a new yes until confirmed.
- **Pictures belong to one model.** `Pick` always saves `pictures: false`, and `Pictures` names the
  server and model the user saw, so it's dropped once another is saved. A new yes checks
  the same capability as the switch, including any text-only or remote list entry.
- **The saved model always has a row,** even when its server is away or no longer lists it.
- **The models that fit this computer come first** (`LocalSection::suggested`), strongest first, and
  the strongest is marked as recommended. The shell calls `fitting` ([the local
  tiers](engines.md#the-local-tiers)) with the memory that came with the list, so nothing is suggested
  before a list is read. Nothing is picked for the user. A suggestion the server doesn't list shows, but
  can't be picked.
- **A suggested model above what the memory holds can't be picked.** One already saved stays in use and
  says it's too big: the memory check never changes a saved choice. Memory that couldn't be read
  suggests the lightest and rules nothing out. The server's other models aren't measured, so they stay
  open to pick.
- **A pick moves no row.** When a server lists one suggested model under two names, the suggestion
  takes the same one whichever is in use.
- **A model keeps its radio, and so the keyboard focus.** NativeShell knows a row by its server and
  model, not by its words, in one list of the suggested models and the others: it stays mounted while
  its notes change and as it moves to the suggestions when the list first arrives. One that can no
  longer be picked while it has the focus stays a stop until the focus leaves, and one that moves in the
  list while it has the focus is scrolled back into view (`ui::radio::row`).
- **What was never tried is said.** `LocalTier::tried` knows that both graphics-card models ran only on
  a 24 GiB card and that none ran on a Mac.
- **Ready means a turn can be sent.** The server's check doesn't ask where a model runs, so a saved
  model whose list says it runs on Ollama's servers says that instead.
- **No answer moves what's under it.** The address's row keeps room for every status it can show
  (`FINDING`, `SAVED` and `REASONS`). `saving_notes` says "Not saved" for any other, so a new reason a
  check can give is added there.
- A dropped connection forgets the server and its list but keeps the typed address.
- `Debug` prints no address, id or name, since an id can be a path with the user's name in it.
  `LocalModelId::shown` gives the name to show: the id, or a path's file name.

## NativeShell appearance

NativeShell saves Theme, Backdrop, the panel width, Kumo's style and Kumo's frame rate independently
and renders only confirmed saves. The brain keeps the panel width as a choice, and the shell turns it into points
([presence](presence.md#dock-shapes)) and places the dock again once it is confirmed, open or closed. That waits while
the bar or Kumo is held, a drop waits for its replay, or an open peek is pressed or under the
pointer. A pending group shows Saving and keeps the confirmed selection visible while its
controls are disabled. `Settings::appearance_saving` and `appearance_not_saved` both report
`AppearanceFields`, one flag per choice. Appearance shows a Kumo style refusal on the Kumo row;
General shows a frame rate refusal on the frame rate row. With no `[appearance]` table, the defaults
are Match system, Glass, Medium, Current and Balanced. The Kumo row saves `[appearance].kumo_style`
as `current`, `relief`, `solid`, `cotton` or `cotton_outline`; a missing or invalid value reads as
Current. Saving one choice leaves other known and unknown keys intact, including when an older
build that ignores `kumo_style` saves another choice. The shell shows `ui::theme::effective`: the
saved choice lowered to the richest backdrop the system draws, so Glass shows as Blurred on
Windows and on Macs before macOS 26, and as Solid while Reduce Transparency is on. Lowering
never changes the saved choice. Settings lists only the backdrops the system draws, and hides the
Backdrop control when that is Solid alone.

## When the file is bad

- **Missing:** the defaults, and the first change creates it.
- **A known key with a bad value:** that key reads as its default and stays in the file as it is
  until the user sets it.
- **Unreadable or not TOML:** the brain runs on the defaults and refuses every change, so the file
  is never overwritten. Repair or delete it, then restart Kumochi. `onboarded` reads `true`
  here, and with no roaming root, so a file Kumochi can't save never asks for onboarding.
- **No roaming root** (a release build's `APPDATA` missing or relative): the defaults, and changes
  are refused.

## Tuning

`[tuning.<group>]` tables override built-in limits (`config/tuning.rs`). Each group is a
typed struct built from a table of limits: key, default and range, with the unit in the key
(`_s`, `_count`). `Config::load` reads them once, so a change needs a restart, and nothing
writes them; the settings writer keeps them like any key it doesn't own. A file that doesn't
parse gives every group its defaults, as for every other key.

- **Wrong type** (not a non-negative integer): that key's default.
- **Out of range:** the nearer edge, in every build. Wider Dev-only ranges are for harmless
  values only and arrive with the first such key; budgets that bound requests, spending or
  privacy never widen.
- **Inconsistent group:** every key in the group takes its default, so a group is never half
  applied.
- **Logs** name only keys this build owns. Unknown keys are counted, never named, because a key
  can hold anything.

`[tuning.github]` holds the filing and listing budgets. A filing (`issues::transport::Control`)
gets one deadline, `filing_s`, at creation, shared by every request and retry in it, and
counts up to `filing_requests_count` requests, refusing the next without dispatching it. A
reservation is never refunded and a create that may have been sent is never resent. Local
settlement (`runtime/issues.rs`) may finish after the deadline, so a terminal write never loses
whether a create went out. A filing makes its listing's requests plus four (the user, two match
pages and the create), so the group
needs `filing_requests_count >= listing_requests_count + 4` and `listing_s <= filing_s`.
`repositories::fetch` takes the listing pair; review rearms use `filing_s` too.

`[tuning.model]` rides on `ModelClient` (`with_tuning`), so the ChatGPT engine and each Anthropic
Messages post use it; image and marks checks and API-key checks keep the built-in waits.
`send_s` can only shorten the existing upload timeout so it stays below the coordinator's
shortest send-grant deadline. `send_image_s` can only shorten what a further image's worth of body adds,
since the coordinator adds the built-in 9 s for each. A group with `content_idle_s` below `idle_s` takes its defaults.
`[tuning.runs]` supplies the coordinator and Claude Code lane: the round and call counts only
lower the compile-time ceilings `MAX_ROUNDS` and
`MAX_CALLS` (the engine's attempt budget is sized from `MAX_ROUNDS`), and `wall_clock_s` and
`finding_wait_s` replace `WALL_CLOCK` and `FINDING_WAIT`, which stay the defaults. The direct
send lease always outlasts the upload timeout. A held send still uses the remaining Claude Code
launch time plus its fixed teardown allowance, under the fixed outer cap.

`[tuning.oauth]` is copied into the ChatGPT account lane at startup. The local sign-in window
and refresh request cannot outlast their built-in limits. Refresh and revocation both bound
HTTP setup and network work under one absolute deadline. The nondecreasing backoffs must sum to less
than that budget, or all OAuth keys use their defaults. Token validation, shutdown settlement
and the number of retry attempts are unchanged.

`[tuning.tokens]` goes to the account lanes at startup. The lead can only shorten, and GitHub
still computes the smaller of its lead and half the token's remaining lifetime.
`[tuning.drawing]` supplies the draw controller and the readiness and scene-clear timers.
The first retry cannot be longer than the cap, and draw counts only lower the existing ceilings.
`[tuning.context]` supplies the page reader and compaction threshold. `reread_bytes` caps new
history reads and older reference excerpts; recall replay still checks saved selections against
the fixed record and request limits. `summary_input_bytes` limits the background compaction
input estimate (JSON-escaped strings plus fixed overhead), not inline rewriting or exact
provider request bytes. See [tuning](../user/tuning.md) for the examples the docs test checks.

`[tuning.update]` is read when the brain starts and times the [update check](updates.md#the-check).

`[tuning.hold]` supplies the same startup and drain values to the brain and shell-core.
Missing, mistyped and negative entries use the key's default; nonnegative out-of-range
integers clamp. The shell doesn't parse this file. Its required [startup snapshot](ipc.md#the-handshake)
must match the authenticated connection and its values must already be in range.

## Connections

`shell-core::connections::Connections` is the portable section model. It projects the
existing ChatGPT account, Claude Code, Anthropic key and GitHub owners as Empty, Checking,
Connected or Failed. There is no OpenAI API key row: no engine uses one. `needs_you` is true
for a failure or a GitHub device flow waiting for the user, even while Settings is closed;
not setting up an optional connection does not light the dot.

`Connections::can_manage_usage` follows the ChatGPT request, not the row's Checking status.
The next account snapshot on this connection releases the wait even if sign-in is still running.

Each row also carries its notes and, when Failed, a notice. The Anthropic key row's notes are
`KeyPaste::NOTES` (what the key is, that Anthropic checks it, who bills), as on the GPUI row,
plus the replace note whenever the row offers Paste, so Welcome and Settings warn before a
paste replaces a saved key. Its `saved` line is `KeyPaste::saved_line`: "Key saved" while a
stored key's check is Checking or Unconfirmed and no removal runs, so both shells say the key
was stored before its check settles. Its notice is `KeyPaste::notice`, naming the clipboard,
format, rejection, offline, save or removal failure, or else `KeyPaste::status_text`. Other
rows have none of these yet.

In NativeShell, provider actions wrap within the available width in both Settings and Welcome.
Wrapping keeps the original tab order. Welcome still omits Disconnect and the GitHub row.
A button stays mounted, and so keeps the keyboard focus, while its row offers the same action under
the same words. Its press sends the action of the row as it shows then, never the one it was made with.
A row takes its Check away as it starts checking, so a Check with the focus stays until the focus
leaves: while the row doesn't offer it, it looks and reads as unavailable, and a press does nothing.

The shell sets the link generation before forwarding account events in link order. The model
discards stale generations and returns typed operations through the same control dispatcher as
the existing accounts surface; it does not discover credentials, perform network or clipboard
I/O, or start sign-in. Check routes to ChatGPT's saved-sign-in read, explicit model-load
recovery or Retry, Anthropic's request-bound reconciliation, or GitHub verification/listing.
ChatGPT's Retry may finish saving a sign-in the person already approved, but never starts a
sign-in or a sign-out; while the row shows an unfinished sign-out, Check doesn't offer it. Check
never uses Anthropic's legacy Check or Claude Code's Look again: those can commit credential
changes or complete pending deletion. Claude Code currently has no separate
non-destructive Check. Cleanup retries are Disconnect actions, not Checks. The view must
confirm a Disconnect before passing its original action back. An
action is tied to the displayed row and is invalid after the relevant state changes, the
section closes, or the link changes. Anthropic key removal still requires the exact authority
revision and its matching reply. Claude Code reports an admitted cleanup as Disconnecting
and a settled cleanup requiring retry as CleanupPending, so ordinary progress does not light
the failure dot or offer a second Disconnect.

Open and close delimit the explicit GitHub repository-listing visit. A visit can list an
unlisted verified account once; it doesn't retry a refused send or cross a replacement link.
GitHub Disconnect can supersede a repository check. While its answer is pending the model
offers no repositories. For the device flow, display the current code from the model, then
resolve Copy at the click using the current monotonic time; don't cache the code for clipboard
use. The NativeShell follow-up owns the actual clipboard write and expiry refresh. Welcome
and sign-in flows are unchanged here.

## Claude Code

`[claude_code] enabled = false` in `config.toml` turns Claude Code's discovery off: the brain
finds nothing and starts no `claude`, and the view is `TurnedOff`. A missing section or key
leaves it on; any other value there, or a file that can't be read, turns it off, since it may
have said so. It's read once at startup, so a change needs a restart. It signs nothing out and
deletes nothing.
