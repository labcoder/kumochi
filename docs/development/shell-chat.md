# Chat transcript and videos

[NativeShell shell guide](shell-nsh.md#shell-guide)

## Chat

Both hosts render one transcript projection from `Threads::bounded_pair()` and the bounded
answer prefix from `Runs`, which also takes the reply's mood hints (`ReplyMood`) and credits them
like its text. Each admission to the Chat tab starts its own visit, identified by
the panel opening or window generation and a fresh token. The pump accepts history actions
only from the current confirmed host and visit, and credits replies to their own session.
Outbox contention defers admission without reserving a request. A hidden or replaced host
retires its visit and stops exposing transcript rows to accessibility. The replacement uses
the same history without reloading. Losing the pair or entering profile maintenance retires
private text even while hidden. A failed page offers a retry, not a resend of the message.

The native virtual list renders only mounted rows. Stored text stays with its event,
streamed text with its run. For day separators and Today/Yesterday, the host supplies
the local date of the UTC instant. Windows uses its configured dynamic time zone and
`SystemTimeToTzSpecificLocalTimeEx` so past events use the rules for their date, not
today's DST rules. If conversion fails or the instant is outside the supported range
(Win32 `SYSTEMTIME` starts in 1601), the shared calendar uses the UTC day.
Today's date comes from the same conversion on the engine's clock. A list re-reads it
when it mounts and on each quarter hour, where every zone's midnight falls, so the labels turn
over at midnight. Timers don't count sleep, so after resume or a clock or zone change a label
can lag by up to a quarter hour.
Local day keys and the live-to-stored handoff keep row identity stable. Each stored row
keeps its original list key while it stays in this conversation's loaded window. Otherwise
finishing another answer discards the older row's measured height and can shrink the list
past the passage being read. The view publishes streamed text and its caret together on the
next display frame. Arrow keys move the message cursor without adding a Tab stop per row.

Every settled message, yours or Kumo's, has a Copy link under it; the answer still writing has
none. Its row fades in under the pointer, with the message cursor or the focus, and fades out
otherwise without giving up its height, so nothing under it moves; faded, it takes no pointer, so
a tap under a message copies nothing. Of these links only the cursor's Copy is a
Tab stop. A Copy code inside an earlier message can come first in Tab order.
The message link copies the words as stored (an answer's Markdown,
not its drawing) through Copy code's write and outcome. For 1.4 s the same button shows a muted,
non-underlined Copied caption with a green tick when the clipboard took the words, or Couldn't
copy when it didn't. The caption doesn't replace the focus or press target. The Copy action's
name says whose message it copies ("Copy your message", "Copy Kumo’s message"), so Tab doesn't
read a long answer again. A failed message's fill dims to half, and its words keep their contrast. Its
recorded `HistoryFailureCause` adds Kumo's sentence under the delivery line, with one move where
one mends it here: Sign in again (ChatGPT, Claude Code), Open Connections (a refused Anthropic
key or a Claude Code sign-in problem) or Pick another model (an unsupported or invalid request,
or a model that needs data retention the key has off).
The first two open Settings › Connections through the header's navigation; the last opens the
box's own picker, as the plan card's does, in Kumo's chat and in a task. What's wrong with the model
on this computer is said in its error's own words with no move, such as "The model server on this
computer isn't answering. Start it, then try again.", since Try again is on the line above.
A provider that couldn't be reached is named with no move either ("I couldn't reach ChatGPT."), under
Not sent and Try again.
Spending, billing and permission refusals point to the Claude Console rather than a key
replacement. A plan used up says so, and its moves are on the card below; a refusal (`Refused`), a message
stopped (`Stopped`) or replaced by a newer one (`Replaced`) before it was sent and no recorded cause
add nothing: the delivery line says Not sent, or Not delivered when the provider refused it. When Claude
Code failed the turn before any answer began, the row adds the live `RunState`'s reason in its error's
own words, with Open Connections when that error carries `OpenSettings` (`Mine::reason`). The pump keeps
it by run and conversation until the connection ends, or Claude Code's state becomes signed out (which
keeps a signed-out reason) or ready, since old advice to disconnect would then remove a working sign-in.
History never saves it, so after a restart only the delivery line is left. `claude_code_state` tells these errors by their catalog id, so a new one needs
only its `error-claude-code-` line. Not sent and Not delivered go, with their cause, once
a later turn may have carried the message ([store.md](store.md)). The cause never offers a resend. A message whose screenshot left
the machine (`Mine::screen`, a picture the page reads as `Attached` or `Screen`) has a small
monitor mark after its Copy, in a 24-point square that always shows and takes the pointer. Its note, "A screenshot of your screen was sent in
this message. Kumochi keeps no copy.", is its accessible name and its tooltip, which shows while the
pointer rests on it or, on Windows, the keyboard focuses it (macOS tooltips follow only the
pointer) and is hidden from screen readers, since the name already says it; like Copy it's a Tab stop only under the message cursor. A message with an image the user attached
(`Image`) has a picture mark there instead, built the same way, whose note is "What you attached to
this message may have been sent. Kumochi does not save images in chat history." The shell never
decodes that image, so the row doesn't show it. A turn whose picture wasn't included or was withdrawn
has the reason there instead, in `Text::held_screen`'s words as plain text, on every such message. One
whose picture never went (`Unsent`) or wasn't sent yet when history was read has neither; a later
read adds the mark only if a send may have written the picture.

Your message and every line under it share one column, 85% of the list wide. It has that width whatever
is in it, not just a largest width: the lines wrap to it, and a row measured before its lines wrap comes
out too short, so the next one is drawn over them.

The thread's newest message, when its page says it failed in a way that allows it, offers a
repeat on its delivery line: Try again for one that was never sent, whatever its hold held (a
repeat carries no picture, and one whose hold reads `Unsent` is labelled Try again without
images), and Ask again for one that may have been read (a broken-off answer, an unproven
delivery, or no recorded delivery), labelled Ask again without images when it reads `Image`.
`RepeatHow::offered` always allows Try again for Not sent. Otherwise it withholds both for
provider failures that need a change first. Not delivered
offers Try again for temporary refusals and ones with no cause to name (`Refused`), labelled Try
again without images when it reads `Image`. A message written for the model on this computer that a cloud model would now get
(`Shell::repeat`) sends nothing on the first press: its row shows "You wrote this for the model on
this computer. Press Try again to send it to …", read out politely, and a press under that line sends
it to that model only. If the model has changed since, the line changes and nothing goes. A turn that
fell back wasn't written for that model, so its line starts "I moved this one to the model on this computer."
The button's name is its label and the message's words. A press goes to the pump as
`chat::Input::Repeat`, which asks `Runs` and presses it through custody as a canned press
(`Custody::press_canned`, sent as `Claimed::Repeat`): it waits for its pair's `TextReady`, and
one that would stop another task's run asks the box's question first,
whose Send and stop it sends the repeat and whose Not now spends the press. Both answers carry
the offer they were shown for, and the question's row is keyed by it, so a replaced question is
remade and one queued before it answers nothing. While it goes the
button reads Sending… and can't be pressed, so the press hands the focus to the message box, as
Send's does; a refusal shows its reason beside it, in a polite
live region, and the button can be pressed again; a refusal because the page no longer offers that
repeat shows its reason alone. The store's refusal fails the run, shown as any failure is. The
message itself changes only with its page: once a later turn repeats it, it keeps its stored delivery line, adds "Asked again below"
and offers nothing. The list's row estimate, 82
points, is a one-line message with its Copy row.

Under the list, right above the box, a card says why Kumo can't answer now
(`chat_view/card.rs`). shell-core's `threads::chat::card` decides it once per projection:
- **No model yet** ("I need a model to think with", Open Connections) while nothing connected
  could answer: `Connections::no_engine` (ChatGPT's, Claude Code's and the key's states have all
  arrived and each reads not set up), no catalog lists a model and no model on this computer is saved.
  A saved one counts before its list arrives and while its server is stopped. In debug builds,
  the [fixture engine](runs.md#the-fixture-engine) also counts for the connection that announced it.
  An unknown, checking, failed or connected engine never shows it, so a signed-in user sees no
  flash while catalogs load. It wins over the other card.
- **Plan used up** ("Your ChatGPT plan is used up for now", Manage usage · Pick another model)
  while the page, read at its newest end with no live answer, ends on a turn stored with
  `ChatGptUsageLimit`: a later turn or a model change takes it away, and a reload shows it again.
  It reads only the stored cause. A usage-limit refusal that nothing ties to delivery, such as a
  429 that arrives before the turn's upload finishes, is stored as `Unproven`: the turn reads
  "Something went wrong. Kumo may already have started on this." with the plan's sentence under
  it, offers Ask again, and shows the card, after a reload too.

Open Connections opens Settings › Connections through the same callback as a cause's move. Pick
another model sends `chat::Input::PickModel`, which opens the box's own picker as its chip does,
only while the card or a failed message on the page still offers it. The
press hands the focus to the message box, as a repeat does, so it never stays on a card that's going; the picker's
search field takes it as the picker opens. The picker writes the default, whose model
change the brain notes only in Kumo's conversation, so only Kumo's card offers it
(`CardFacts::picks`) and a task's card has Manage usage alone. Manage usage opens ChatGPT's usage
page in the browser, once until that open answers, and says "Couldn't open the link." if it
couldn't. The link needs a Settings host and no unanswered ChatGPT account request. Its disabled
state and its press both read the current Connections projection, so a press before repaint can't
bypass the wait. This doesn't disable Pick another model, on the card or on a message, which is
disabled only while the box's chip is (`Unsettled` or `ReadOnly`), since its picker can't open then;
the message box takes the focus if the link held it.
Each move is admitted on the list's visit and spends nothing. The card is a polite live region.
`typing::Room` shares a height too short for everything, in this order: the message box at its
smallest with its question and notices, three lines of the conversation with the space Copy keeps
under the newest message, the draft in a short dock, the whole card, then a task's heading. So as the
room below the header shrinks, the empty place kept for Dismiss one… closes, a task's name drops to one
line (its tooltip has the whole name), the heading scrolls away above the conversation, and last the
card leaves the view. It is never cut to part of itself, which hid its button (`Room::under` counts
its measured height): it scrolls with the same mounted editor in one viewport, which rests with none
of the card in view; the wheel and Tab bring all of its button. While it waits there, a draft still
grows the box, out of the room past those three lines and the heading (`Room::draft_max`), so the
page gives up what the draft takes (`Room::page_min`) and none of it shows the card. A host under 600
points tall times the text size (`short_for_text`), the dock's height where its display has the room, is
short, with half a point to spare since the dock's height is rounded to whole pixels: there a draft
takes the heading's room, then the card's. The card then leaves whole and stays out until the draft is
sent or cleared, or the host is tall again, so it doesn't come and go as someone types; the wheel and
Shift+Tab still bring it. While one of its buttons has the focus, that button stays in view as the
room changes, and the card may leave once the focus moves on. A taller host keeps both beside a draft. Only a mounted card counts (`Room::follow_card`): New task's page has none. The message under a failed Manage usage
is revealed, since it makes the card taller and can leave it no room.
The heading and the conversation share the page's viewport, and the box and its rows the footer's, so
scrolling one never moves the other. Both rest at their end, where the newest words and the box
are, until the reader scrolls. A question or notice over the box is never shortened: where it and the
smallest box don't fit together, the footer rests at its start instead, and typing brings the box
back until something new is said (`FooterScroll::notice`). With “Delivery unknown; check history.”
after reconnecting, the editor scrolls under the notice to leave up to three lines of history
until the first edit, but only where those lines would not otherwise fit.
A notice taller than the footer scrolls. A move to another address
starts at the end again. Pressing the Tasks tab with a task open brings its heading back. A dock under about 400 points tall can't
always give three lines: the box stays whole and the conversation takes what it leaves. The room
below the header decides which viewport can scroll, and in a short dock the draft does too. Focusing the
editor returns the footer to the box, or to the notice that rests over it. The footer also reveals an already focused editor when the dock
admits it or the shared scroll range changes, including when the recovery card returns after the
editor took focus. Scrolling away to read does not move focus or snap back; editing again reveals
the same box. The header and virtual history stay outside the footer, and the editor's top
focus-ring clearance is inside the composer's scroll clip in either layout. A local-draft reminder
takes priority over automatically revealing the editor: its start comes into view on arrival
and when the footers switch between shared and separate scrolling. The editor can sit partly out
of view while that warning is up. In a shared footer the reminder is a reading stop, with arrow
keys to scroll through wrapped copy. Send and a fresh Enter on the same editor still answer it,
but held Enter does not.
The Latest slot still keeps its height while its control comes and goes, except where the footer
is shared: there the slot lies over the list's end and takes no height, so Latest coming or going
moves nothing. The list's end is blank under it: a settled message keeps Copy's height there, and
under anything else, such as words still being written or a slow turn's line, the list adds as much
itself. Further up, the rows end above Latest while it shows, and a strip under it takes the pointer,
so nothing it hides can be pressed or hovered. The strip is Latest's height with its margins, which three lines are kept
beside. The list's top fade is off at that least height, so all three show at full strength. The
strip isn't inside the list, so a wheel over it scrolls the page with the heading. It is also the
list's `scrollbar_inset`, which the thumb and a control that Tab reaches keep clear of. A list too
short for three lines keeps its words under Latest, and in one shorter than Latest with its margins,
as beside a task in the shortest dock at 225% text, Latest stays inside the list. What stands over the box, such as a reminder or a
kept message, is counted before the split, so the card gives way to it before the conversation does.

shortcut: a local-only setup can show No model yet for a moment at start, until the local
catalog arrives, since local chat has no Connections state; add one if it's seen.

A spoken reply's text shows as its speech reaches it (`runs::pacing`). The
live run's `Pacing` starts unpaced; `ReplySpeech { spoken: true }` before its first text makes
it paced, and from then `Shown::part` shows text up to the end of the furthest segment playback
has started or finished. The first time speech doesn't lead, the run opens for good and shows
everything received: no more segments, `RunEnd`, any stop of its speech (Esc, a hold, the
brain's revoke, a stopped worker), silent playback, a bad hint, 3 s of idle voice with text
hidden, or 32 s with a segment started and nothing finishing. Until the first segment finishes,
the 3 s limit gives the CPU time to start a long first sentence, with or without a missed GPU
opening. After that, a waiting segment gets at most 0.5 s of idle voice. Neither wait applies once
speech is known to be off or unavailable. If the first sentence fails without any audio, the brain
ends pacing immediately, even when the voice can still try a later sentence.
The output owner's changes wake the pump with a `Tick`; every settle reads the session's frontier and the run's one deadline, and asks to be woken at it. A run with no
`ReplySpeech` streams as before. The regular Windows and macOS NativeShell builds pace queued
spoken replies when Talk back and playback are available; they do not need step-by-step drawing
narration. While speech paces a reply, the live row starts with just its speaker's name instead
of adding each audible reveal. The stored parts before work rows use the same rule. A segment
that completes with no audio presented had no sound, so the voice
will never say it: its own delivered text joins the name then, and stays there when later
segments play or an ordinary gap passes. A segment with any presented audio adds nothing, and a
bits-only frontier update still refreshes the name even when the revealed text does not move.
Each stored part observes its own shown text, cut and clipped unspoken ranges together. Later
speech that leaves those inputs alone neither reparses the part nor rebuilds its name.
The name is the drawn text, not the Markdown source: a stored rich part maps its unspoken ranges
against the rendered answer's plain text. It keeps the mapped offsets (including misses) beside
that text until the source changes or pacing opens. Ranges that share an edge reuse it. The
written reading wins; only a range it cannot map needs the streaming reading that closes open
syntax. The prefix readers reuse settled Markdown blocks and omit the finished-diagram wrapper,
which writes the same plain text as its code block. A range whose mapping is ambiguous (an
image's alt text, a table) is left out rather than read as source.

The first name read still fills the cache synchronously. On optimized Linux cloud probes with
the full plain text already cached, `RichPart::name` first mapped all 31 silent lines of a
32,760-byte reply in 58.85 ms (median), down from 879 ms on the old path. The first read of all
three lines of a 4 KiB reply took 3.17 ms. These one-time costs exceed the original 8 ms and
2 ms goals and are accepted as such. Adding the last line to already-mapped ranges took
2.49 ms and 1.41 ms respectively; rereading the same ranges took 14.6 µs and 4.7 µs. These
are stored-name timings, not native UI Automation or live announcement timings.

For a silent drawing line added without a segment, the brain names the exact byte range with
`ReplyUnsegmented`. Shell-core merges it
with the skipped-segment ranges once it is visible, then clips to the retained part and rounds
both edges inward to UTF-8 boundaries. No hint means no guessed range, and a hint cannot advance
reveal. Once the run ends or pacing opens (a mute, a stop or a fail-open), the name follows
the whole text again.

A turn's work shows in an activity row (`chat_view/work.rs`, projected in
[chat-rows.md](chat-rows.md#a-turns-work)): NativeShell's `collapsible` under a `button` whose
expanded state screen readers hear. Enter and Space toggle it. Tab reaches it; the arrow keys'
message cursor moves between messages only. It has no title (the owner's
call): while a call runs it names it ("Drawing"), and otherwise it counts what happened ("2 tool
calls · 1 ended in an error · 1 note"). Open, it lists notes as selectable text and calls with
their outcome, in order; arguments, results and error text never reach the shell. Drawing
steps are said once, in the line, so a row of steps alone is a plain line, not a button. The
reader's open and closed rows are kept per key until the reading life ends. The chat takes
`Work` frames from the pump like reply text; a note fragment republishes the open live row
without reprojecting the list. A stored row reads its entries when it opens and again only when
the page changes.

A native reader movement names the committed visit, viewport and row mapping. The engine adds the
row its own list starts in, so Chat marks no rows. Chat opts into
`reader_focus`: when revealing a focused control moves the list, the same reader samples as a
wheel move keep the passage in view. Focusing a visible control does nothing. Tasks leaves this
off so a focus reveal cannot turn a page. A layout clamp
or restore acknowledgment is not a choice to follow. Ambiguous movement detaches and retains
the last measured message or end across host changes until it can be measured. A new text size changes
every row's height, so the message being read is placed again by its fraction, and stays in view. The
panel's new width can come in a later layout, and that message then follows it by the same fraction.
A place in a row that isn't a message is kept in `known_end`, also while the list has no height. A day's or
loading line is kept by the first other row under it. Any other row, such as an opened activity row,
is kept by itself, since its height changes when it opens or rewraps. When an older page adds work
to the top of that activity row, either place moves to the row under it. While following,
the list stays within one point of the newest end. Page Up and Page Down request adjacent pages;
End goes to Latest, retiring any older in-flight request. A tall row keeps its relative depth
when it rewraps. A message shorter than the list keeps its depth in points at a new width, or its
relative depth when it unwraps and would end above that. A list of another width or text size
than the one the place was taken in, as when Chat reopens after its width changed or opens as a
window, can't count that depth: the message is another height there. Until the cell reports,
even a short message is placed by share. Chat gives `scroll_to_index` that share as the
alignment and subtracts the same share of the viewport height. This puts the chosen part of
the row at the top even before its cell reports.
An open list does this on the width change itself: the old depth can put the message outside
the rendered rows. This scroll ends a wheel's glide, unlike holding a row as others land above it.
Only a size the cell reports in this visit sets the new depth in points: the message may have
changed height since an earlier visit. If a short message still fits the old depth at the same
text size, Chat puts it back at that depth.
A cell's first report can be the frame of the row it showed before, so that one waits a frame
and counts only if nothing has moved the list; a later report counts at once. A reused cell
that reports its own frame after the old one, and an open list taking a new width or text
size, are counted before the next frame in the mounted tests. A live edge drag is different:
NativeShell can defer wrapping distant paragraphs within a visible answer, so its height mixes
two widths and the paragraph at the top can still move (OSC-2168).
Widths are the same within 0.51 of a device pixel (`same_width`): a row's frame is on whole
pixels and the list's width less its sides isn't, and rounding puts them up to half a pixel and
a 128th apart (a 684-pixel list at 114 DPI). At such a tie the next whole pixel width counts as
the same. Latest has a slot of its own below the list that keeps its height while Latest
comes and goes, so it covers no row, and following is a bound list setting (`ListLayout::follow_end`).
Arriving at the end or leaving it then changes neither the list's height, which would move the
extent under the scrollbar's thumb, nor the scope that owns its pending measurements (OSC-1735).
The button is made again in each visit, as the rows are, because a press counts only in the visit
its control was made in: Latest stays up while Chat closes and reopens, and one kept from the
visit before took no press.
Once the newest end is established for a visit and viewport size, a row arrival or live-to-stored
handoff follows it with the list's anchoring adjustment, not another scroll-to-end command. This
keeps a held thumb alive. A fresh visit, a viewport resize, and explicit Latest still restore
the end when needed (OSC-1747). End and Latest change the press number in the list's bound
`native_id`, so earlier samples can't undo the jump. This keeps the cells, controls and visit
that owns page requests. On the Mac and with mouse wheels and keys the command stops the glide.
Windows precision touchpads can send further momentum as new wheel deltas (OSC-2174).
A send accepted for this conversation takes it to Latest too:
the pump returns history to its newest page, keeping a first read already underway. The list
starts a new reader visit even if the rows haven't changed yet, so a prior focus movement can't
detach it. Typed, pictured and repeated messages count when queued, speech when the released
hold gets its run. Background turns and incoming text have no such effect.
The anchor reconciles to the measured end even if a row is shorter than estimated or the bounded
history drops an old row as a new one arrives. A native overscroll remains under the platform's control.

### Answers as rich text

A settled answer (`chat_view/answer.rs`) is drawn by NativeShell's `TextView` over the stored
Markdown, which stays the source. Both Chat hosts use `chat_view/writing.rs` while it grows.
The row reads only `Shown::part`, after speech pacing, never the unrevealed reply. The scan
keeps offsets into that append-only part. A blank line, heading, list marker or fenced block
can end the preceding paragraph. Blank lines and shorter runs inside a fence don't close it.
At a boundary, only the newly completed byte range goes to a new `TextView`. The row
keeps earlier ranges mounted by their starts: appending to a single Markdown view would
read its last paragraph again and could change earlier links when a definition arrived.
The views share the settled styles, safe link and image handlers, Copy code and one status
note. Copy has its own row above the horizontally scrolling code, including when a picture
falls back to code. Cross-range references, previews and the
finished-diagram pass wait for settle.

Plain prose uses `append_text` with the caret. Inline marks switch the open range to
`TextView` with streaming repair. Check the length before looking for marks. Above
2,048 UTF-8 source bytes the open block goes back to plain text until it closes.
Showing link addresses again can push a paused line down several lines; closing the
paragraph moves it back up. A selection keeps the formatted words in place and adds
the excess as plain text. After the limit, the next paragraph or sibling starts a
separate append cursor in the same selection area and takes the one writing caret.
The open block draws link labels and addresses as styled words, with no press, menu,
Tab stop or preview. Only closing the block gives them actions. The repair never changes
the source. A heading takes the pin's type and top margin, including across ranges.
An unfinished fence appends the code in mono, holding the opening line and any
possible closer. A bullet replaces its typed
marker once the space arrives. A sibling starts when its marker has the same delimiter
and starts before the previous item's content column. The previous step formats, including
its nested items, paragraphs and fences. The gap goes between steps, not wrapped lines.
Across a split, retain the list's loose spacing and the displayed number, not necessarily
the number typed in the Markdown. Apply that number after parsing so a wider number never
changes the indentation needed by a child.
If a list turns loose later, earlier steps keep their original spacing until the answer finishes.
The open item starts with one `TextView` and the same ten-point indent as the plain
item so a later bold word doesn't replace its selectable paragraph. Only siblings
take the running number. Unmarked lines skip the Markdown parser.
The limit counts the whole step, including nested items, paragraphs and fences.
Above it, the append cursor keeps the bullet or running number. The next step
starts with a fresh limit.
Recognize a table by its delimiter row, including after prose. Keep the open block
literal until it ends. Selecting holds the split and the formatting
already drawn, not arriving words. Clearing the selection catches up with the source.
Both open renderers hide their changing words from screen readers and report focus
to the row. The row exposes one answer name on the 500 ms clock, not another per word.
Retirement still clears it immediately.

The live scan recognizes top-level markers, not every Markdown container. Indented markers
and setext headings can stay plain until the block closes. An HTML container such as `<pre>`
can span a split at a blank line, so marks inside it may format while writing. Reference
links and footnotes defined in another range may stay literal. Stop and completion hand the
original source to the usual reader with the same row key for the final interpretation.

The selectable view keeps the answer part's identity across that change and its move to
stored history. The Markdown component owns new text nodes, so the pin's usual rule
(a selection ends with either endpoint node) would lose the highlight. For this view only,
both desktops give `SelectionModel::reconcile` every text between the ends, even an empty
cell or a paragraph touched only at its edge. It follows surviving nodes by key, comparing
replacement text from the start of each node through the last selected UTF-16 offset.
The model keeps each end before the writing caret's noncopying attachment, so the first
appended character cannot enter the selection. It allows the caret and final line breaks
to disappear, but never searches for matching words.
If a picture replaces selected code, the range stops on the anchor side; if the anchor went away, so does the
selection. A drag, Shift+arrows and Copy all use that same range.
Both desktops pass selection keys to `SelectionModel::extend` and reveal the caret in its
text view, including inside a sideways scroller. Windows maps Shift+Home/End to line edges
and Ctrl+Shift+Home/End to document edges. Both desktops leave selection keys for the
visible page when the answer is hidden. The Mac keeps its AppKit bindings and the selection
itself, but doesn't offer Copy or take Select All or Escape for a hidden area.

Link preview cards and the live region for Copy and link feedback stay outside the range.
The live region stays mounted and announces changes, but never adds a blank line or its
status to a selection. On Windows,
once a mouse move selects text, the area holds the drag instead of the text it started on.
Removing the area still cancels the gesture. The Windows `test-support` hook lets Chat's
picture tests apply real mount batches and mouse moves to a windowless surface: the model
alone cannot tell whether a pointer move reaches it or which texts the platform includes.

For a headless comparison, run `cargo test -p kumochi-shell-nsh --locked --profile bundle
writing_frame_cost -- --ignored --nocapture --test-threads=1` on Windows. The optimized
Dev profile keeps the assertions required by the Windows test hooks. For a closer release
comparison replace `--profile bundle` with `--release` and these three Cargo arguments:

```text
--config profile.release.package.nsh-engine.debug-assertions=true
--config profile.release.package.nsh-platform-windows.debug-assertions=true
--config profile.release.package.kumochi-protocol.debug-assertions=true
```

Use `--release` alone in place of `--profile bundle` on macOS. This times the
answer in a 520 × 600 core, from synthetic delivery through publication and commit, not the
GPU or screen reader. Compare the retained plain and split paths at the same scale, including
growth after mouse-up with words still selected. Without a block boundary, one long
unbroken paragraph still lays out its entire selected text on each update. Include
the 16–32 KiB growth case, after 24 warm frames over 120 changes (p95 target 0.37 ms).
For list comparisons use the same test file on both revisions. Compare `loose steps live`
(12 items with four fences) and `tight steps live` (40 short items) between builds, not
against the raw append control. Ordinary changed frames have a 256-allocation budget.
Report mounting completed blocks
separately: the dense case finishes one or two rich paragraphs on every measured frame.
It exceeded both targets on Windows; that tradeoff was accepted, not a pass.
It reports peak allocation requests on the test thread, marker-removal height changes and
first display separately. The whole-paragraph comparison uses the finished reader as a
cost estimate, not a shipped threshold or a measurement of styled append.

Plain paragraphs keep the body's 14/20 type and a blank line's spacing (inline code
gets a shorter leading, so its monospace face can't make its line taller), and the
pin's `preserve_line_breaks` option keeps single line breaks (standard Markdown joins them with
spaces), so the switch only adds what formatting adds. A row reads its Markdown once
(`answer::read`), when its body changes. The view draws a copy of that document (the pin's
`document` prop takes it by value) and the row's accessible name is its plain text, without the
Markdown's marks, so a long answer isn't parsed a second time on the UI thread for its name
(OSC-1434). Each list cell is drawn from a memo of its own row's inputs, so a publish that
leaves a row alone doesn't rebuild its text view.

The workspace uses the vendored `markdown` 1.0.0 reader for NativeShell and brain
task snippets. Its `patch.diff` keeps adjacent list items separate after an unclosed fence,
and uses the moved opening event when a stray Setext underline becomes part of another heading.
Both fixes keep the parsed text instead of dropping it or changing the saved answer. It also opens
at most 32 quotes and list items in one another and reads the marks past them as text: Chat draws no
deeper, and the reader's time grows with the square of the depth. A footnote it doesn't open is text
too, not a link definition, which would hide its words. Remove the pin when a release contains both
fixes and a nesting limit, and the answer regressions pass against it.

```mermaid
flowchart LR
  md[stored Markdown] --> read[answer::read: one parse] --> tv[TextView]
  read -->|plain_text| name[accessible name]
  tv -->|raw HTML| lit[shown as its text]
  tv -->|picture| hook[render_image: a line of text]
  tv -->|link or picture press| opener{Kumochi's opener}
  opener -->|https, http, mailto| core[core openUrl grant: same three schemes]
  opener -->|anything else| note[note: only web and email links]
  tv -->|Copy code| clip[set_clipboard_text] --> result[Copied / Couldn't copy]
```

Untrusted Markdown makes no request of its own: HTML and math are off, the image hook returns
before the pin creates or sizes an image, and links only report (`TextViewLinks::Report`). The
opener refuses a file, a relative path, a share, a protocol-relative address and every other
scheme, and anything the core's `check_url` refuses; the root's `openUrl` grant holds the same
`LINK_SCHEMES`, so the core refuses the rest too. Pressing a picture opens its address the same way.
An in-document anchor opens nothing yet. An `svg` or `mermaid` fence the answer closed (or an `xml`
one that starts with `<svg`) sits in a `diagram` node (`answer/diagram.rs`), and shows as its
code block while `DIAGRAM_PICTURES` is off (see [Diagram pictures](#diagram-pictures)). An answer that ended inside such a fence gets no node, even when what arrived reads as a
whole diagram. Code blocks carry Kumochi's own Copy code, which says
what the clipboard did instead of the pin's unconditional tick; the shell grants the clipboard.
Code is plain monospace: the pin's `highlight` feature stays off (OSC-940's C4b decides it).
A settled answer spans the list. Its paragraphs and headings keep the reading width, 85% of the
block they are in, so prose inside a list or a quote is narrowed once rather than once per
level. In the docked panel they also stop at 640 points at 100% text, about 80 characters, and that
grows with the text (`answer::reading_width`): Medium's panel doesn't reach it and Large's does. A
window has no such stop. Code blocks may use the whole width and only then scroll sideways.
Tables fit their contents, with 16 points between columns and none after the last, and wrap at the
chat's edge unless even one em per column won't fit, when they scroll sideways without taking the
vertical wheel from Chat.
Code in a line sits on the lavender `code` chip with four points of room on each side and a four-point radius.
In both the formatted prefix and the finished answer, that room stays with the chip.
`nsh-core` finds the Unicode line breaks without the padding, keeping real inline views.
Only an outer edge at one of those breaks may wrap: after a space, a slash or a hyphen,
for example, or next to Chinese text, but not before a full stop. DirectWrite gives the
placeholders break conditions. CoreText uses unpaired punctuation or a nonbreaking
hyphen only in its layout string, so a spacer cannot pair with a real bracket. The delegate
supplies the width. Neither changes the text readers select or copy.
On the solid ground it stands 1.83:1 off Dusk's and 1.44:1 off Day's, and at least 1.38:1 on a
blurred one over any desktop; its words read at 4.5:1 or better on every one. A table draws only hairlines under its rows,
with no outer frame, column rules or tinted header, at the body's 20-point pitch, its first column
on the text's edge. The list's top inset is 20 points. A `maskImage` on the list's box fades rows
out over that inset, transparent at the top edge and opaque from where the first row rests, so a
row scrolled under the header fades instead of being cut and the fade covers no row at rest. It
stays on rather than following the scroll, so text renders the same before and after the first
scroll. Chat and the Tasks detail share it. A tint over the rows would stack on the glass.
A note under the answer says Copied, Couldn't copy, Couldn't open the link or why a link stayed
shut, for three seconds. Its text stays mounted in a polite live region and only changes, since
the Windows backend announces a changed text, not a new one. Pictures and Copy code are their own
elements. A link inside the text is a span. The keyboard reaches it as NativeShell has it on each
system. On Windows Tab stops at each pressable span in text order, scrolls it into view and gives
the span `focus:`, `Focus` and `Blur`, and Return, Space and the menu keys act at once, wherever
the link is. On the Mac Tab moves between controls and passes the links of a text, as in other
Mac apps: the pointer opens one, and so does VoiceOver. A linked picture is a control of its own
and a Tab stop on both. Return uses the same opener and scheme check as a click.
In UI Automation each link is a Hyperlink element under the text's element, named by its
words; on macOS each is a link element VoiceOver reaches and presses. The answer's
`TextViewClasses` link class fills a focused link with
`info`. Inline code follows its link's focus group so its own tint can't cover that fill.
A modal that closes gives the focus back to the link it took it from. A batch that removes
the focused link, or makes it no stop, clears that focus and reports its `Blur` in the same
batch, before anything reads the focus.

### Diagram pictures

While `DIAGRAM_PICTURES` is on, a settled answer's first two finished diagrams, SVG and Mermaid
alike, can show as pictures on Windows and [Mac](processes.md#the-mac-picture-helper).
If the worker is missing or refused, the diagram stays code. They count as written, across all the
rows work splits an answer into and with the refused ones, whichever row mounts first. A row counts
nothing while its answer's first rows may not be loaded, and a diagram in a footnote stays code.

```mermaid
flowchart LR
  node[diagram node] --> card[answer/picture.rs: the card]
  card -->|on screen, at this size| kept[Conversation's Pictures]
  kept -->|one at a time| thread[a thread: a chart as SVG, svg_check, then the drawing worker]
  thread -->|pixels and title| kept
  thread -->|refused| code[stays code until the conversation closes]
  kept --> plate[picture on a plate, Show code under it]
```

- **Nothing starts early.** A card shows its code block and asks for a picture only when its box
  overlaps the list on an active host. It looks 150 ms after the list moves, its contents or width
  change or a drawing ends, not at each step of a scroll. Nothing is queued, so a card that was
  hidden or scrolled away meanwhile starts nothing.
- **The size** is the card's width less the plate's room and at most 560 points tall, in the
  display's pixels, never over the SVG's own size. After a resize the last picture stays, scaled,
  until the new one lands.
- **Expand** shows beside Show code under every picture, and a press on the picture does the same. It
  opens the picture over the dimmed chat (`chat_view/lightbox.rs`), in the panel or window it was
  pressed in. The host disables its own content meanwhile and hides it from screen readers
  (`Conversation::covered`), so Tab and a screen reader stay in the picture. The picture is drawn
  once more, in a box twice as wide and tall as the message's and still never over the SVG's own size.
  Where it is larger than the room it scrolls both ways, and Tab stops at each way it scrolls. Until
  that one lands, or if it can't be drawn, the view shows the message's picture, and nothing else is
  given up on. The message keeps its own picture, so the chat doesn't move.
- **It closes** on Close, Esc or a press beside the picture, and with the visit it was opened in, which
  ends as the panel hides or a message is sent. `Chat::expanded` tells the pump one is open:
  Esc's press closes it before it stops Kumo or clears a drawing, though after a pending hold.
  Once its visit has ended or a message was sent, Esc passes it by, though the view may still show it.
- **One at a time.** Two fingers can press two Expand buttons before either picture shows.
  The first press takes the room (`Pictures::open`) and the second does nothing.
- **The focus goes back** to Expand, or to the message box after a press on the picture
  (`List::hand_back`). The system scrolls the chat to what takes the focus, so where the whole of
  Expand isn't in view, as when the chat moved on under the picture, the message box takes it and the
  chat stays where it is. It isn't a dialog, since the system gives a dialog's focus back whatever is
  in view. The system still scrolls Expand 16 points clear of the list's edge, so the chat can move
  that far when the mouse pressed it nearer.
- **Mermaid** is read and laid out by the scene crate, and `shell-core::mermaid_svg` writes that
  layout as an SVG for the same check and worker. Only its flowcharts draw
  ([scene.md](scene.md#bounded-mermaid-flowcharts)); any other diagram stays code. Group title
  plates and text paint after the chart's strokes, without changing the layout. Labels are
  sized and broken by `WideMeasure`, whose advances are at least Segoe UI's, so the text the worker
  sets fits its box. The layout runs in the shell, on the diagram's thread and outside the worker's
  deadline, so the whole chart, not each group, is held to 48 nodes and 96 links before it starts,
  and leaving the conversation cancels it.
- **`Pictures`** belongs to the conversation, so the panel and the window share it. It keys a picture
  by source, language, size and ink, keeps at most 8 and 32 MiB, counting the largest picture still
  to come, the old size included. Pictures no mounted card shows go first, unseen longest first. The
  list keeps cards mounted past both its edges, so next come the cards at least the list's own height
  off screen, farthest first. A position is a turn old when it is used, and that margin keeps an
  ordinary scroll from reaching such a card in between. A longer jump can, and its picture is then
  drawn again. The card keeps its buttons and an empty plate of the picture's size, so nothing being
  read moves and the focus stays. It is drawn again once seen. If it can't be, for want of
  room too, that card alone reads its code, as if Show code were pressed. If nothing is that far
  away, a card with no picture yet stays code until another goes.
- **A refusal** (the check, the worker, its deadline or its start) is remembered by the hash
  of the source and its language, so scrolling never tries again. A drawing that ran out of time is
  drawn once more first, with the same time again, unless the conversation has been left: the time
  counts the worker's start, which can be slow the first time. A drawing that found the worker's slot still taken is asked
  for again; after three in a row, what isn't drawn stays code while the conversation is open.
- **Chat with the real worker** is checked on Windows by two ignored tests, which CI runs after
  building `kumochid` (`pictures_worker_tests.rs`). An answer's SVG and chart become pictures, and
  inside a job that restricts the desktop, where Windows refuses the worker's start, both stay code.
- **Leaving the conversation** drops the pictures and cancels the drawing out. So do a cleared chat,
  a lost connection and an erase, which `Model::forget` marks and tells even a hidden view. That
  view takes the old rows down at once, without waiting for a frame. What a cancelled drawing still
  returns belongs to an earlier turn of `Pictures::follow` and is dropped.
- **The plate** has the card's corner and border. Under an SVG it is white in both looks, since its
  ink is usually black on nothing. A chart is drawn in the drawings' Day or Dusk palette on that
  palette's surface; when the look changes, the old picture stays until the new one lands. The
  picture is an Image named by the SVG's title, or Diagram, which a chart always is. The message's
  own name says that in place of the code, which it reads only while the card shows it.
- **The focus** inside the code, on Copy code, holds the picture back until it leaves.
- **A late picture** keeps the passage showing below it still. The list already compensates for
  whole rows above the viewport. Within the first visible row, the card asks the local NativeShell
  core (`ElementRef::keep_below`) to include its measured height change in the same `ScrollBy`
  if it was wholly above the viewport or shrinks past the top while the passage shows.
  If the code filled the viewport and the picture would disappear above it, the picture
  starts at the top instead. A card that still spans the top keeps its own top edge in place.
  The adjustment carries a gesture along, and Chat remembers the new depth in the answer.
  Following Latest and showing a pressed button keep their own rules.
- **Show code** is an ordinary button Tab reaches. It turns the card back to its code block, with
  its Copy code, and becomes Show picture. The choice is that one diagram's and lasts as long as the
  conversation.
- **A pressed button stays in view.** Show code and Show picture change the card's height.
  The list then scrolls just far enough to show the button and
  its focus ring (`List::keep_in_view`; the pin's `reveal` doesn't scroll lists). It doesn't move
  when they already show, after another press, when the reader or the rows have moved since, or while
  it follows its end. Show picture on code lists taller than its picture takes the card off
  screen before it has a layout, so its row is scrolled to first.

### Issue cards

A saved issue's event is a `Row::Issue(draft)`. While its run goes on, a card or note stored after
some of the live answer waits for the saved one, since the live answer can't be split to place it.
An answer that was stopped or broke off is never handed over, so what waited follows it instead. A
finished one whose conversation is opened again is: the model tells the reopened history that the
answer ended before it asks for its page (`Model::refresh`), so that page proves the saved one.
Each history member's `Threads::requests` reads the
cards its page displays after its list and page reads, and the pump routes `IssueCardRead` and
`IssueCardsDone` to whichever member owns the request, so a task's card reply frees its read slot
too. A card conflict ends the pair. `ActionState`, `IssueRefused` and `IssueUnavailable` from the
current pair update the cache both members share (`shell/chat/issues.rs`); their requests and the
app's one review route live in the chat model's `Issues`. A notice for an unknown draft marks
the open pages for a reread through the same history pump; it does not fetch the draft by id.

`Chat::issue_row` projects a row from the conversation's member: `Strings::issue_row`'s status,
title, details with the literal body (no Markdown) and read-only line, the duplicate warning and
feedback; Check again and Dismiss as `action_allowed` offers them; and the guidance
`review_control` gives, with Open Connections when Connections can mend it (connect GitHub, or
refresh its repository list), and a note while the event's title was cut and no card replaces
it. The guidance reads the pair and GitHub as Connections last projected them: each Connections
projection hands the chat a snapshot and moves its version. That snapshot only guides the row; a
filing decision must read Connections' `github()` at press time. A row is computed again only
when the chat's version moves, not on every live-text publish. A press is checked again
against the admitted host, the current visit and `action_allowed` before `Reviews::send` sends
`Discard` or `CheckAgain`.

**Review to file and File issue.** The chat model's `Issues` holds the app's one review route
and at most one confirmation, `Pending<Ticket>`, bound to the visit and the surface (Kumo's chat
or a task) that showed the card as well as everything `Opening` records. A `Ticket` is the File
issue question's identity and is never reused. Every filing decision builds its `Facts` from the
open pair, Connections' own `github()` and the history of the confirmation's surface, never
from the row's snapshot.

- *Review to file…* (`IssueReview`) settles first, then `Opening::new` checks the card again and
  `Reviews::begin` sends `Rearm{draft, version, hash}`; the row shows "Saving a fresh review…" and
  Cancel (`IssueCancelReview`).
- The brain's `IssueReview{request, card}` reaches `issue_review_data`: `deliver`,
  `review_reply`, `accepts` and `Threads::issue_review`, then `offer(Ticket)`. Anything else
  retires the confirmation and cancels the review.
- The conversation shows `question()` while `Chat::issue_question` finds an offer that still
  stands for that visit and surface: the literal title, details with the body, and the
  consequence line, Cancel focused first and File issue styled Destructive.
- *File issue* (`IssueFile(t)`) takes the confirmation only if its dialog is `t` and the visit is
  its own, checks the binding, and calls `consent(true, ..)` then `Reviews::confirm`, which sends
  the one `Consent{draft, hash, approval, File}`. A second press, a press before the offer or one
  from a closed question finds nothing; a failed check cancels the review instead.
- Esc goes to `EscapeTaker::Consent`, right after a pending hold, whenever a question is offered
  (`issue_consent_open`), which can be just before the view has drawn it; it and the question's
  own Esc and Cancel (`IssueCancel(t)`) call `issue_cancel`, which sends
  `CancelReview{draft, review}` by the original rearm id. Esc never reaches the panel's dismissal
  while a question is offered.
- `issues_settle` runs at the start of each chat settle, before a hidden host drops the chat's
  visit, and cancels the confirmation when its host stops admitting chat, its visit or surface
  changes, or `stale` finds its card, scope, pair or GitHub origin moved on.
- A pair change (`Connected` or `State`) retires the route with no pair to send on, which retires
  the confirmation; the history caches, GitHub's new origin and `matches`' generation and issue
  session are each a further guard, and the brain's offers die with the old pair.
- Row guidance waits until GitHub's view for the pair has arrived, then says to connect, sign in
  again or refresh, with Open Connections.

```mermaid
sequenceDiagram
  participant V as chat row / question (nsh)
  participant S as Shell issues (Pending, Reviews)
  participant B as brain (offers + store)
  V->>S: IssueReview(draft) [admits_chat, visit]
  S->>B: Issue{Rearm{draft, version, hash}} (route r)
  B-->>S: DataToShell::IssueReview{r, card(A)}
  S->>S: deliver, review_reply, accepts, offer(Ticket t)
  alt File issue (t, bound visit and surface, card unchanged)
    V->>S: IssueFile(t) -> Pending::consent -> Confirmed -> Reviews::confirm
    S->>B: Issue{Consent{draft, hash, A, File}}
  else Esc / Cancel / hide / switch / card changed
    S->>B: Issue{CancelReview{draft, r}}
  else reconnect
    S->>S: route retired, nothing sent
  end
```

## Videos

`CHAT_VIDEO` enables a card for the first full local `.mp4` path in a message the person typed or
spoke. `ClipPath::in_message` accepts quotes or a bare path, not a URL, network or device path,
relative path or `..`. Its debug output omits the path. Only `PageEvent::written` qualifies: a
stored user turn may instead quote the model’s words in an [ask about a part](runs.md#asking-about-a-part).

**Both actions check the file.** On a worker, `ClipPath::open` checks folders from the root down,
refuses links, junctions and online-only content, then checks that the open regular file is still
where named and starts with an MP4 `ftyp` box that fits. Windows checks the drive letter before any
lookup, holds each folder against renames, and shares the file only for reading. The Mac checks
local volumes and dataless flags, opens with `O_NOFOLLOW_ANY` and compares device and inode.
Neither the video nor its picture joins the message sent to the model.

**Preview.** A card measures itself against the active list after a short delay. Only a card in
view asks. List changes while an answer streams share one pending measurement and don’t restart
an in-flight preview. The card owns the wait and image; a late picture preserves the passage
below it. A missing or late answer leaves just the name and button. Kumochi writes no thumbnail.

Before metadata, the Mac limits paths to visible top-level folders under the user’s home in
`/Users`, excluding Library, Photos libraries and mounted volumes. It consults the cached mount
table and disables cloud materialization on the preview thread. The checked open can wait for a
Desktop, Documents or Downloads permission prompt. macOS remembers the decision, not Kumochi.
Only after the open does the worker take one of four extraction slots and start the one-second
thumbnail deadline. A busy card tries up to three times while in view. Leaving closes the
receiver, so an open that returns after the card is gone starts no extraction.

Both adapters reject empty images and dimensions over 512 pixels before copying at most 1 MiB
of RGBA. Windows asks `IThumbnailCache` for `WTS_REQUIRESURROGATE`, `WTS_EXTRACTDONOTCACHE`
and `WTS_SCALETOREQUESTEDSIZE`, never falling back to an in-process handler. A synchronous
call can outlive the card’s wait and holds the file and folders against replacement until it
returns. The Mac requests only a Quick Look thumbnail and cancels a slow request.

**Play video** checks again even after a picture arrived. It ignores repeated presses during
the handoff without disabling the focused button. A refusal stays on the card. As for
packaged documents, `open_path` asks the system to open the name in its default app. The checked
handle stays open through the request, but the system and the player resolve a name, not a handle.
The Mac cannot pin a name against replacement. The player controls playback and any further
resources it opens, and can keep playing after Chat closes.
