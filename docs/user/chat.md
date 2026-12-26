# Typing to Kumochi

Double-tap the [shortcut](shortcut.md) to open the typing panel. On a Mac,
choose **Open Kumochi** from the menu bar item instead. Enter sends your message to
Kumo, or to the task you explicitly [switched to](tasks.md). Browsing Tasks doesn't change
where your next message goes. Esc stops work, clears the drawing, then closes the panel;
closing and reopening keeps your draft.

If a different task is still working, typing or holding to talk here won't stop it
automatically. The typing panel tells you another task is working and keeps your draft.
Wait for the task to finish, or stop it explicitly and send again.

In the default shell, the panel shows the focused conversation below the input, including live
answers. **Tasks…** opens the separate browser without changing where your next message goes.
A task header offers **Back to Kumo**. Tab or click into the message region to use Page Up and
Page Down; scrolling to its top or choosing **Older messages** loads earlier messages. A read
failure keeps the messages and offers Retry.
There, long streamed answers show a trailing preview with a cut notice. After a successful turn,
a fresh history read replaces it with the separate stored answer sections, each where its
live part stood. A failed or stopped turn keeps its preview until another answer replaces it
or the connection changes.

If a named run fails before answering because its connection needs sign-in again, Kumochi puts the submitted
message back into the empty input. It never overwrites a newer draft, switches you back to
another task, or sends the message again automatically. Stopping, changing tasks or losing
the background connection discards that recovery copy. A general account warning alone does
not restore a message.

For ChatGPT, open **Settings… → Accounts** to sign in again. Its sign-in error can offer this
action even while the old account details are still displayed. Controls wait for the current
account operation to finish; sign-in stays blocked while earlier sessions still need to end.
Submitting the restored message is a new turn, so the earlier stored user turn can remain
in the task history.

Accounts also shows Claude Code's connection controls; it doesn't replace an Anthropic
API key. A later-round failure after answering starts doesn't automatically put
the original message back into the composer.

An error can offer recovery controls beside the input. **Retry** on a failed message sends
that message as a new turn in its original task, including a task created by **New task**.
It requires an empty draft and the same selected task; even whitespace keeps the draft
untouched. The attempt is single-use, including when it can't be sent. Changing tasks,
stopping, clearing, dismissing the notice or losing the connection discards its saved copy.
Retry can repeat earlier work, including tool effects; it doesn't resume the failed turn.

Account and settings errors use their own recovery instead of resending a message.
**Settings…** opens the appropriate tab without closing an already-open settings window;
**Manage usage** opens ChatGPT's public usage page. **Dismiss** hides the notice. A matching
renewal warning appears once per incident, even if its account and failed-message reports
arrive separately.

## NativeShell

In the NativeShell preview, the conversation sits above the message box, in the typing panel
and in the window that **Open as window** opens. Both show the same history, and a reply appears
as it streams. Shift+Tab from the message box moves into the conversation. Up and Down move
between messages, and Page Up and Page Down move a page at a time, loading earlier messages at
the top. End, or **Latest ↓**, returns to the newest message. You can select and copy message
text. Moving between the panel and the window, or closing and reopening them, keeps your place.
If messages can't load, **Try again** reads them again; it never resends a message.

As Kumo writes, completed paragraphs show their formatting. Headings, list markers and code
start to take shape right away. Each list item formats as the next begins. You still see
marks like `**` until the paragraph or step ends. Selecting text holds the formatting in
place while new words arrive. When the answer is complete, wide code blocks and tables
scroll sideways.
**Copy** above the first line of a code block copies the code
and tells you if the clipboard refused it. Only web and email links open, in your browser or
mail app; Kumochi never opens a file, a folder or another app from an answer, and says so.
Tab reaches each link of an answer in reading order, and Enter opens it; screen readers name it
as a link. A link's menu (right-click, or the menu key) offers **Load preview**: only that click
contacts the linked site, from your machine and following its redirects, and the answer then
shows that page's title and description under the text, with the site it came from. Nothing is
fetched until you ask, and no image or other file from the page is requested.
Pictures in an answer are never downloaded: you see their description and address instead, and
pressing one opens that address in your browser, like a link. Line breaks show as they were
written.

When your message names a video on this computer, a card under it offers **Play video**. Give the
file's full path and an `.mp4` name, such as `C:\Clips\bug.mp4` on Windows or
`/Users/you/Movies/bug.mp4` on a Mac. It plays in the chat, with pause and a bar to move through
it. **Expand** opens the video bigger over the chat, where it plays on; **Close**, Esc or a click
beside it puts it back. Kumochi doesn't look at the file until you press Play, and Kumo gets only your words, never the
video. A video never starts by itself, and only one plays at a time. It stops when you scroll it out
of sight, send a message, open another chat or close the panel, and pauses when you hold to talk.
On Windows the file counts as in use while its video is open, even paused, so you can't replace or
delete it until the video stops.
Kumochi doesn't play files on network drives, through links or shortcuts to other folders, or kept
only online. Those, and a file that is missing or can't be played, leave the card with a line saying
why. Some videos play on one computer and not another: HEVC, for example, doesn't play on every
Windows PC. If the end of a file is missing, Windows says it can't play the file when it gets there,
and a Mac stays on the last picture. Messages from before this version show no card.

When Kumo uses a tool to answer, such as drawing or searching your chats, that work appears as a
small line inside the reply, at the point where it happened. While a tool runs, the line says
what Kumo is doing; afterwards it counts what happened, such as "2 tool calls · 1 ended in an
error". Select it, or press Enter or Space on it, to see the notes Kumo wrote while fixing a
problem and each call with how it ended. Those notes are never spoken. If an answer stops or
breaks off while Kumo is working, the line opens by itself so you can see how far it got.

With Talk-back on, each sentence or line of an answer appears as Kumo starts saying it. Text
waits up to three seconds for speech to start and up to half a second between sentences. If
either wait runs out, or the voice stops or can't speak, the whole answer so far appears at once
and the rest streams as it arrives. With Talk-back off, text appears as it arrives.

The chip at the start of the box's second row shows the model of the chat you're in and how hard
it thinks, such as **Luna · High**. Press it to pick another: type to search, pick a model (the
picker stays open and keeps its thinking level if the model has it), then a level, which closes
the picker; a double-click or Enter on a model picks it and closes. Esc closes and keeps what you
picked. In Kumo's chat, and in a new task before its first message, this is the same choice as
Settings' **Model** (**Models › Chat** in NativeShell), so it moves Kumo too. It applies from
your next message; an answer already under way finishes on the model it started with. Each change
leaves a line in the conversation, such as **Now on Luna · High**. If your accounts no longer
offer the model, the chip says **Pick another**.

In NativeShell, once a task has started, its chip is that task's model and level. Picking there
changes only that task, from its next message, and **Use the default** at the top of the list
makes it follow **Models › Chat** again. While Kumochi checks a chat's model the chip can't be
pressed, and if a change can't be saved the chip goes back to the saved one.

In Ollama 0.34.3 or later, a model that can answer without thinking first is asked to, in every chat.
Answers start sooner, and a small model no longer uses up its whole answer on thinking before it draws
or replies. A question that takes several steps to work out may get a weaker answer. A model that
can't stop thinking works as before.

If nothing is connected that could answer, a card above the box says **I need a model to think
with**, and **Open Connections** takes you there; the box stays, so you can write ahead. Where the
panel is too short for the card, scroll up over the box, or press Shift+Tab from it, until **Open
Connections** shows. In a short panel the card also makes way while you write, and comes back once you
send or clear your words. You can also [use a model on your own computer](local-chat.md), with no account. If your
newest message failed because your ChatGPT plan is used up, the card says so, with **Manage
usage**, which opens ChatGPT's usage page. In Kumo's chat it also has **Pick another model**,
which opens the model picker by the box. Where the panel is too short for this card, in Kumo's chat
or a task, its buttons show the same way: scroll up over the box, or press Shift+Tab from it. It
goes away once you send another message, or in Kumo's chat once you pick a model. If the limit was
hit before your message finished sending, the message only says something went wrong and no card
shows, even after you reopen the chat.

While the box is empty, its corner shows the keys to hold to talk instead (Ctrl and Alt, or
[your own shortcut](shortcut.md#your-own-shortcut)); **Send** takes their place once you type. Type in the box under the conversation and
press Enter or **Send**; Shift+Enter starts a new line.
While you're composing with an input method (for Japanese, Chinese or Korean, say), Enter and Esc
go to the input method. Your words stay in the box until Kumo takes them: closing the panel,
switching tabs, opening it as a window or losing the connection keeps them. If a message can't
be sent, a line above the box says why and your words stay. While Kumochi isn't connected,
**Send** is unavailable and you can still edit your draft. If there isn't a send refusal,
the line above the conversation explains why you can't send. It is in the normal text colour,
not the red of a refused send, because being offline isn't a mistake.

### Attach an image

On Windows, the picture button beside the model's name attaches one image to your next typed
message. A message carries one picture, so the button is off while yours includes your screen. It's
also off until the chat has a model that can take images. Hovering over it says why.
Choose a PNG, JPEG, GIF or WebP of up to 25 MB, 16 megapixels and 8,192 pixels a side. An animated
image sends one still: its first frame, or for a PNG the still it shows where animation isn't
supported. Picking an image that's only in OneDrive downloads it to this computer first. Chat stays
open meanwhile, unless you switch to another app.

The image's name shows above your words, with **×** to remove it. Write a message to go with it,
then send as usual. Closing the panel or pressing Esc keeps the image; quitting Kumochi doesn't.

Kumochi makes a new JPEG from the image, smaller if it's large and without hidden details such as
where a photo was taken. That copy goes with your words to the model the chat shows, through the
account or key it uses, and nowhere else. If the reply uses tools, Kumochi includes the image in
each follow-up round it sends, so it can count towards your usage again. Your own file isn't
changed. Kumochi keeps no copy in the chat, which says only that an image may have been sent, and
trying or asking again sends the words without it.

With Claude Code, Kumochi hands over the image once and Claude Code runs its own follow-up rounds.
It may also keep a copy for a while
([Pictures with Claude Code](accounts.md#pictures-with-claude-code)).

**Kumo can see what you see** is for holding to talk. You can attach an image with it off, and turning
it off doesn't remove one you attached. It can still end a Claude Code reply that also carries
details of a drawing on your screen; the chat then says that the image may already have reached the
model.

If the model, account or connection changes before you send, the image is removed and the box says
so. If your words come back after you sent the message, the image doesn't come back with them.
Either way, choose the image again, or press **Continue without it**; your words never go alone
unless you say so. If Send is refused before the message leaves the box, both stay there.

### Send and stop

While Kumo answers you here, **Stop** replaces **Send**. Esc stops him too; a second Esc closes the
panel. What he already wrote stays. If you had just started holding the shortcut to speak, **Stop**
ends that too, and nothing you said is sent. While Kumo's question about a working task is up, Esc
closes the question instead and stops nothing.

If a task is working when you send, Kumo asks first: "Pricing notes is working. Sending this
stops it." **Not now** keeps your words in the box; **Send and stop it** sends them and stops
that task. Changing your words closes the question the same way as Not now. If the task finishes while you decide, the question goes away and nothing is stopped.

### Diagrams in answers

On Windows, Kumochi tries to draw the first two finished diagrams in each completed answer as you
scroll to them: SVG drawings and Mermaid flowcharts. **Show code** under a picture turns it back to
its code, and **Show picture** returns it, drawing it again if need be. **Expand**, or a
click on the picture, opens it bigger over the chat; scroll in it, or Tab to it and use the arrow keys.
**Close**, Esc or a click beside it closes it. Pictures are drawn on
this computer, and nothing in a diagram can load anything from the web. A flowchart
is drawn in Kumochi's own colors: its styles, links and title are left out, and shapes Kumochi
doesn't have, such as hexagons, become boxes. A diagram Kumochi can't draw
safely stays code, and so do all diagrams on a Mac.

### Include your screen

On Windows, the screen button beside the model's name sends one screenshot with your next typed
message. Press it, and a **Your screen** tag shows above your words; hover over the tag to see which
model the screenshot goes to. Press the button again, or **×** on the tag, to take it off. The button
itself takes no picture. Kumochi takes one when you send, of the display your pointer is on.

It's for that message only: the next one goes without your screen unless you include it again.
Everything visible on that display is in the screenshot, including passwords and notifications. Only
Kumochi's own dock and panels, and what other apps keep out of screenshots, are left out
([Voice](voice.md#showing-your-screen)).

The screenshot goes to the model the chat shows, through the account or key it uses, and nowhere
else. Kumochi never saves it to a file. It stays with the whole reply: if Kumo uses tools, the
follow-up requests for that reply can send it again, and Claude Code keeps it in the session it runs
for that reply ([Pictures with Claude Code](accounts.md#pictures-with-claude-code)). Later messages
never carry it.

**Kumo can see what you see** in **Settings → Privacy** is for holding to talk. With it off, you can
still include your screen in a message you type; holds still send none, and the setting stays off.

If the model or account changes before you send, your screen comes off the message and a line says so.
Send then sends the words alone. Clearing Kumo's chat does the same to a message you're writing there.
It leaves your screen on a message in any other chat; press **×** on the tag to take it off. If the
screenshot can't be taken, a line says so, nothing is sent and your words are kept. If you press Esc
before the message goes, nothing is sent, and your words and the tag stay. If you typed something else,
attached an image or moved to another chat before the words came back, the tag comes off and a line
says so. If another task is working, stop it first; the tag stays then too.

The button is off, and hovering over it says why, while an image is attached, the model can't take
screenshots, Chat is open as a window, Kumochi isn't ready yet, or your screen setting isn't saved.
