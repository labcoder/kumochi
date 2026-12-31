# Chat

Double-tap the [shortcut](shortcut.md) to open the panel on **Chat**, or choose **Open Kumochi** from
the tray menu, or the menu bar item on a Mac. Enter sends your message to Kumo, or to the
[task you opened](tasks.md). Esc stops work, clears the drawing, then closes the panel; closing and
reopening keeps your draft.

The conversation sits above the message box, in the panel and in the window that **Open as window**
opens. In the panel that is the icon at the end of the header; point at it to read its name. Both
show the same history, and a reply appears
as it streams. Shift+Tab from the message box moves into the conversation. Up and Down move
between messages, and Page Up and Page Down move a page at a time, loading earlier messages at
the top. End, or **Latest ↓**, returns to the newest message. You can select and copy message
text. Moving between the panel and the window, or closing and reopening them, keeps your place.
If an answer ends with an unclosed formatting mark, the passage you're reading in that paragraph may shift by one line.
If messages can't load, **Try again** reads them again; it never resends a message.

In long chats, Kumo gets the newest exchanges that fit. ChatGPT and a connected Anthropic key
can also summarize earlier messages. If older exchanges don't fit and no summary covers them,
the chat says so once, until you change models. If your next message interrupts a summary,
the notice waits to see whether those exchanges are still missing on a later answer.
Those messages stay in your history.

When a message fails, a line under it says so, and why if Kumochi knows. If the newest one was never
sent, **Try again** sends it again. If the model may already have read it, the button says **Ask
again**, and asking can repeat earlier work, including what tools did. Neither sends its picture
again. Where something else fixes it, the line offers that instead: **Sign in again**, **Open
Connections** or **Pick another model**. Kumochi never sends a failed message again by itself.

As Kumo writes, bold, italic and code appear in the paragraph or list item you're reading.
Very long paragraphs and list items are formatted when they end.
A link shows its words before you can open it: you can open it once its paragraph ends.
Selecting text holds its formatting in place while new words arrive. Tables stay plain
until the block ends. When the answer is complete, wide code blocks and tables scroll sideways.
Hold Shift and press an arrow key to move the end you dragged. On Windows, Shift+Home or End selects to the start or end of the line, and Ctrl+Shift+Home or End to the start or end of the answer. On a Mac, Shift+Home or End selects to the start or end of the answer.
**Copy** above the first line of a code block copies the code
and tells you if the clipboard refused it. Only web and email links open, in your browser or
mail app; Kumochi never opens a file, a folder or another app from an answer, and says so.
Tab reaches each link of an answer in reading order, and Enter opens it. If the link has scrolled
out of sight, the first Enter brings it back into view and the next one opens it.
On Windows the menu key does the same. Screen readers announce each link by its words.
A link's menu (right-click, or the menu key) offers **Load preview**: only that click
contacts the linked site, from your machine and following its redirects, and the answer then
shows that page's title and description under the text, with the site it came from. Nothing is
fetched until you ask, and no image or other file from the page is requested.
Pictures in an answer are never downloaded: you see their description and address instead, and
pressing one opens that address in your browser, like a link. Line breaks show as they were
written.

With **Speak answers aloud** on, an answer's text appears as Kumo says it. If his voice is slow to
start or stops, the text shows without it.

Type or say the full path to a local `.mp4`, such as `C:\Clips\bug.mp4`. The first one in your
message gets a card with the file name and, when available, a preview picture from your computer.
Press **Play video** to open it in your default player. Kumo gets only your words. Kumochi won't
open a file on a network drive, through a link or kept only online.

On a Mac, the first time a card comes into view for a video in Desktop, Documents or Downloads,
macOS may ask for permission to read that folder. Allow access to see the preview, or decline
to leave the card without a picture. Previews are limited to visible folders in your home folder,
excluding Library, Photos libraries and mounted drives.

When Kumo uses a tool, such as drawing or searching your chats, a small line in the reply says so.
Select it to see each call and how it ended.

## Pick a model

The chip at the start of the box's second row shows the chat's model and how hard it thinks, such
as **Luna · High**. Press it to pick another; it applies from your next message. In Kumo's chat,
and in a new task before its first message, it's the same choice as **Chat** in
**Settings → Models**. A started task keeps its own, and **Use the default** makes it follow
**Chat** again. If your accounts no longer offer the model, the chip says **Pick another**.

With nothing connected, a card says **I need a model to think with** and **Open Connections** takes
you there; you can also [use a model on your computer](local-chat.md). Until then, Enter keeps your
words in the box. If your ChatGPT plan is used up, a card offers **Manage usage** and, in Kumo's chat, **Pick another model**.

## Write and send

Press Enter or **Send**; Shift+Enter starts a new line. While an input method is composing, Enter
and Esc go to it. Your words stay in the box until Kumo takes them, so closing the panel or losing
the connection keeps them. If a message can't be sent, a line says why.

## Send and stop

While Kumo answers you here, **Stop** replaces **Send**. Esc stops him too; a second Esc closes the
panel. What he already wrote stays. If you're still holding the shortcut to speak, **Stop**
cancels that hold too. While Kumo's question about a working task is up, Esc closes the question
instead and stops nothing.

**Stop** also shows while a drawing is still moving after its answer is done, and ends the drawing
where it is. Press Enter to send a message without ending the drawing. While Kumo answers that
message, **Stop** ends both.

If a task is working when you send, Kumo asks first: "Pricing notes is working. Sending this
stops it." **Not now** keeps your words in the box; **Send and stop it** sends them and stops
that task. Changing your words closes the question the same way as Not now. If the task finishes while you decide, the question goes away and nothing is stopped.

## Attach images

The picture button beside the model's name attaches images to your next typed message:
up to five, PNG, JPEG, GIF or WebP, each up to 25 MB, 16 megapixels and 8,192 pixels a side. Each
name shows above your words with **×** to remove it. Write a message to go with them, then send.
Closing the panel keeps them; quitting Kumochi doesn't. The button is off while your message
includes your screen, or the model can't take images; hover over it to see why.

Kumochi sends a new JPEG of each image, smaller if it's large and without hidden details such as
where a photo was taken, to the model the chat shows, through its service or
[your own server](local-chat.md#what-stays-on-this-computer). Your files aren't changed. If the
reply uses tools, the images go again in each follow-up round, so they can count towards your usage
again. Claude Code may also [keep copies](accounts.md#pictures-with-claude-code) for a while.

The chat keeps no copy, only a note that what you attached may have been sent. **Try again** and
**Ask again** send the words without images.

If one can't be attached, the box says which and why: choose another, or **Continue without it**.
If the model, account or connection changes before you send, the images come off and the box says
so. Your words never go without them unless you say so. An animated image sends one still, and
picking an image that's only in OneDrive on Windows downloads it first.
On a Mac, download an image from iCloud before you choose it.

## Diagrams in answers

Kumochi draws the first two finished SVG drawings or Mermaid flowcharts in each answer,
on this computer, loading nothing from the web. **Show code** turns a picture back into its code,
and **Expand**, or a click, opens it bigger; **Close** or Esc closes it. A diagram Kumochi can't draw
safely stays code. Shapes it doesn't have become boxes, and styles,
links and titles are left out.

## Include your screen

The screen button beside the model's name adds one [screenshot](screen.md#include-your-screen)
to your next typed message. Once you press **Send** or Enter, the screenshot may already have
reached the model, even if you press Esc before you see an answer.
