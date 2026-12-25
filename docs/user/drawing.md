# Drawings

Kumochi can draw diagrams and other 2D visuals over your windows. When a turn shares a picture
of your screen with a model that can see pictures, Claude Code included, it can also mark a spot
in that picture.

Those marks go as soon as your screen may have changed: a key in another app, the wheel,
switching windows, locking, a display change, your next hold or Esc (and in the legacy GPUI
shell, a click; NativeShell keeps shown marks up on clicks unless the click switches windows,
though a click before marks arrive still skips them). Otherwise they stay for a
minute after the answer ends. If your screen changed before they arrived, the peek says **Marks
skipped: your screen changed**. Turning off **Kumo can see what you see** in Settings → Privacy
clears them once Kumochi confirms the change.

Conversation history marks stored steps with **I made a drawing here**, and a step whose drawing
is on screen right now with **Drawing shown on screen**. History keeps surrounding text and
never changes a drawing still on screen.

In NativeShell, a row of stored steps also offers **Show drawing** for each drawing it made,
numbered when there are several. Pressing it reads **Getting the drawing…** with a **Cancel**,
then shows the finished picture where drawings appear, until **Hide drawing**, Esc, leaving
that conversation, or Kumochi starting to draw again. It shows only while nothing else is being
drawn, it isn't part of what Kumo sees or says, and Clear, deleting the task or Delete
everything takes it down as soon as you confirm. A drawing that can't be shown again, such as
one on your screen's own windows or one from an older Kumochi, reads **Couldn't show that
drawing.**

A standalone diagram, nodes and arrows on their own or a grouped diagram, sits on a soft card
so its labels stay readable over whatever is behind it.

A drawing that isn't marking your screen goes away when you switch to another app, on its card or
not. That includes one you opened with **Show drawing**, which you can show again. A drawing that
hasn't appeared yet appears over the new app. One that first appears just as you switch can go too,
because Kumochi hears about the switch a moment later. The answer carries on, and its text stays in Chat.
Kumochi's own windows, and another window of the same app, don't count as a switch. Opening a link,
a folder or a sign-in page from Kumochi does, once the browser or file manager comes to the front.

When Kumochi draws a 2D diagram, each step appears on screen once it is prepared, and its parts
draw or fade in one after another unless the drawing times them itself. A newly saved step's
narration goes to Chat if it isn't queued for speech. On Windows, a step timed to its narration
aims to appear when its sentence is predicted to start playing. If its sound can't play, it
appears on the drawing's own timing instead.

In NativeShell, drawings and screen marks follow your system's setting for less motion: **Animation
effects** turned off on Windows, **Reduce motion** on a Mac. Each step then appears whole, already
finished, with nothing drawing in, fading, moving or spinning. Steps still come in the same order and
at the same times, in step with Kumo's voice too. If you change the setting while a drawing is up,
anything still moving finishes at once and stays put, and only later steps follow the new setting.

On ChatGPT or an Anthropic API key, when an answer only draws and every step draws without an
error, the steps' narration is its closing words: Kumochi doesn't ask the model for a separate
recap afterwards. A step counts once Kumochi has prepared it, which isn't always the moment it
paints. If a step fails or is refused while the answer is still going, the model gets another
turn to fix it or explain.

In NativeShell, drawings follow **Appearance** in Settings: Day draws in a light palette and
Dusk in a dark one, and Match system follows Windows. A drawing already on screen keeps its
colors; the next drawing takes the new look.

Drawings that were on screen come back after Kumochi reconnects. If you stop a drawing, the
parts that had already finished appearing stay on screen.

Of the models that run on your computer, only one listed as exactly `gemma4:12b` draws. It has passed
Kumochi's drawing test, running in Ollama. Any other is told to say it can't draw
here. Drawings already in a chat stay when you change models. `gemma4:12b` makes new drawings without
changing or replacing drawings from earlier answers. For a separate diagram, use different box names or dismiss the old drawing before
reusing its names.

With a cloud model, asking for a change to the same subject continues its drawing. A new
subject normally replaces this conversation's earlier drawings once the new drawing's first
step is saved.
Normally their last picture stays briefly until the new drawing starts on the same drawing
layer. This visual hold lasts at most 250 ms while the interface is running and can end sooner
when space is tight; it does not keep the old drawings available for further changes. If the
replacement then fails before any of it was shown, the screen may be left empty and its
conversation gets one notice that the previous drawings were removed, even if the drawing call
had already ended. This includes a rejected later drawing record or a failed save after the
replacement's first step was saved; the error keeps its specific cause. The notice waits until
the reply can no longer fix the drawing: when the reply finishes or fails, or once it has drawn
as much as one reply may. If the same reply shows a drawing first, there is no notice, even when
that drawing is a different one; the earlier drawings stay removed. Stopping the reply with Stop
or Esc, sending a new message or deleting the conversation reports no drawing failure.
If Kumochi tries to draw but none of its drawing can be shown, its reply ends with the notice
**No drawing came back**. With the message box empty, choose **Retry** to send the same message
again, or Dismiss to keep the reply as it is. A retried message is an ordinary reply: Stop and
Esc end it, and it can draw, fail or come back empty like any other. Retry is offered for a
message you typed while that conversation is still the one you're typing to; sending something
else, switching conversation, or an Esc that stops the reply, clears the drawing or closes chat
withdraws it.
Separate drawings can be kept for comparison, up to four on
screen; they can still overlap until side-by-side arrangement is available.

Simple node-and-arrow diagrams do not need a separate container: their nodes belong to
the scene itself, and each arrow follows the diagram shared by its endpoints. These
diagrams have the same 48-node and 96-arrow limits as explicitly grouped diagrams. In
practice, what can be painted is smaller: about 40 filled circles or ellipses across the
drawings on screen, or a diagram of about 30 boxes with labelled arrows. A step past that isn't
shown. If Kumochi is still drawing when that happens, it's told to use fewer or simpler shapes.

For function graphs, Kumochi asks the model for sampled values on a chart, with y growing
upward, rather than a hand-drawn path. Curves draw in along those samples; functions such
as 1/x use separate branches across a discontinuity. The model still supplies the values
and ranges: Kumochi does not calculate the function or guarantee its mathematics.

To take down one drawing or screen mark and keep the rest, open the typing panel on Chat and choose
**Dismiss one…**. The button only appears when there is a drawing or mark to choose. Point at it
without clicking and press Enter, or Tab to the list and choose it
there. The list names a drawing by its title, or by a number without one, then says where it is.
Drawings in the same place also say which side they are on, or add a number. The list also works
while drawings move or are still being drawn; pointing needs a still picture. Esc closes the picker and dismisses nothing.
On a small screen at a large display scale, the button is an icon at the top of the panel. With
very large text or a very narrow panel there is no room for it; Esc still clears everything there.

Drawings appear on the main display, over your other windows. They never take focus or catch
clicks, so the app underneath keeps working. While one is on screen, Esc clears it
(see [Esc](escape.md)). Kumochi centers each drawing in the free area beside its panel,
shrinks it to fit, or enlarges it up to twice its canvas size when there is room. A drawing
uses its declared canvas, or its content bounds when no canvas size was given. What already shows
stays where it is as the next steps appear, unless a later step doesn't fit; then the drawing moves
once to make room. When a new drawing
is added next to one that stays, it takes free room beside it, or beside what that one shows
when its canvas leaves none. With too little room for both, as with the chat open on a 2560 × 1440
display, the new one is drawn smaller, down to 60% of its usual size. If it would have to be
smaller still, or its words too small to read, it's centered at its usual size and can overlap.
Opening the chat over two drawings makes the newer one smaller the same way, and closing it leaves
both as they are. Moving the dock, opening a typing, Threads or Settings panel, or changing the display
re-places the drawing immediately, without redrawing its steps. When there is room, the free
area stays clear of the open panel and reserves room for the smaller status peek even when
it is hidden. On a display too small for both, an open panel can cover a drawing and its
entrance can play unseen.

This update changes how drawing coordinates are laid out. Drawings left on screen by an
older version are cleared on reconnect; conversation history is kept.

A shape whose outline crosses itself, like a star, is filled everywhere inside it, its middle
included. Labels stay upright even when the shape around them is turned. Where translucent
parts of a drawing overlap, the overlap looks darker, as with layered tracing paper.

A drawing at rest uses no animation frames, and when nothing is on screen the drawing layer is
hidden. If part of a drawing can't be painted, Kumochi clears the whole drawing rather than
leave only part of it on screen.
