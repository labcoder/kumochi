# Your screen

A screenshot can go with a message in two ways: the screen button on a message you type, or
letting go of a hold to talk while screen sharing is on. The model must accept images.
Kumo can then answer about what you see. With a cloud model, he can also
[mark things](#marks-on-your-screen) on your screen.

## Include your screen

The screen button beside the model's name can add one screenshot to your next typed
message. Press it, and a **Your screen** tag shows above your words; hover over the tag to see which
model can get the screenshot. Press the button again, or **×** on the tag, to take it off.
Kumochi captures the display under your pointer when you send, not when you press the button.

It's for that message only: the next one goes without your screen unless you include it again.
Everything visible on that display is in the screenshot, including passwords and notifications.
Kumochi's own dock and panels are left out. On Windows, so is what other apps keep out of
screenshots. On a Mac, don't count on anything else being left out
([what's left out](#when-you-hold-to-talk)).

If the model or account changes before you send, your screen comes off the message and a line says so.
Send then sends the words alone. Clearing Kumo's chat does the same to a message you're writing there.
It leaves your screen on a message in any other chat; press **×** on the tag to take it off. If
Kumochi can't take a screenshot, it sends nothing and keeps your words. Unless you stopped the
message yourself, a line says your screen couldn't be included. It gives the reason only when the
display changed while the screenshot was being taken or, on a Mac, when the display is mirrored or
macOS didn't allow the screenshot. A
display that changes earlier, while the message waits to go, gets the line without a reason.

Once you press **Send** or Enter, the model may already have received the screenshot, even if no
answer shows yet. If Esc cancels the message before it goes, your words and the tag stay. If you
typed something else, attached an image or moved to another chat before the words came back, the
tag comes off and a line says so. If another task is working, stop it first; the tag stays then too.

The button is off, and hovering over it says why, while an image is attached, the model can't take
screenshots, Chat is open as a window, Kumochi isn't ready yet, or your screen setting isn't saved.
On a Mac, it's also off until you allow Screen Recording and Input Monitoring in System Settings; if
you allowed Input Monitoring while Kumochi was open, quit and reopen Kumochi. If Kumochi couldn't
check Screen Recording, the button stays available. Kumochi checks again when you send, and if it
isn't allowed, nothing is sent and your words stay.

## When you hold to talk

While **Kumo can see what you see** is on in **Settings → Privacy** (the switch carries your
assistant's name), a hold to talk can send your model one screenshot: the screen your pointer
is on, as it is at the moment you let go of the shortcut, shrunk to fit 1280 by 720 before it
goes. Everything visible on that screen is in the screenshot, including passwords,
notifications and windows running as administrator. Kumochi doesn't detect or hide sensitive
information, so turn the setting off, or move what you don't want sent out of view, before you hold.
The setting is only for holds: with it off, you can still
[include your screen](#include-your-screen) in a message you type.
The setting starts on, unless you had turned off the earlier setting that shared one window.

On a Mac with more than one display, a hold includes a screenshot only if the pointer is on the main
display when you let go. On another display only your words go, and the peek says the screen wasn't
ready. To show Kumo another display, [include your screen](#include-your-screen) in a message you type.

On a Mac, macOS must also allow Kumochi under **Screen Recording**. Its row is in
**Settings → Privacy** and in Welcome. **Open Settings** opens Screen Recording in System Settings.
If Kumochi can show its own row to drag, **Allow** opens the same list. Add Kumochi and turn it on
as with [Input Monitoring](shortcut.md#on-a-mac). When offered, **Ask macOS instead** brings up the
system prompt. If there's no row to drag, **Allow** brings up that prompt the first time and opens
the list after that.
A hold or a message never makes Kumochi ask. macOS may still show its own reminder that Kumochi
can record the screen. Until it's allowed, a hold still sends your words, and the peek says
"Screen not included: Kumochi isn't allowed to record the screen".

When you turn this switch on, macOS may offer to quit and reopen Kumochi. You can choose **Later**
and try a screenshot first. If it isn't included, quit and reopen Kumochi. The Mac also needs
[Input Monitoring](shortcut.md#on-a-mac), which the talk shortcut already uses.

If you turn Screen Recording off while Kumochi is open, macOS can go on telling Kumochi it's
allowed. Kumochi finds out when macOS refuses a screenshot. From then on, while macOS still says
it's allowed, the row says macOS didn't allow the last screenshot and offers **Open Settings**,
and the screen button in Chat says so too. You can still try again, and both go back to normal
after the next screenshot that goes. Once macOS says it's off, the row is the ordinary one for a
permission that's off.

Three things are left out: Kumochi's own dock and panels; windows of apps that ask Windows to
keep them out of screenshots, which show blank; and some videos, which show black. On a Mac,
Kumochi's own windows are left out. Don't count on anything else being left out.

If you move the pointer while you hold, Kumochi draws its path on your screen as a pink line,
and the model gets the same line on its screenshot. A pointer that stays put draws nothing. The
line is drawn on your main display only: on Windows, if you draw there and let go with the pointer on
another display, the screenshot is of that other display, without the line.

Nothing is captured while you hold. If you cancel before you let go, nothing is captured. After
you let go, the screenshot may already have reached the model, even if no answer shows yet.
Changing the model during the hold cancels the hold.

In a task, only its chosen model can get the screenshot. Your words go alone if Kumochi can't
confirm that the model takes screenshots, or if what you say is going to a task's **Needs you**
reply or **Carry on**.

When you change your default model to one that can't take screenshots, the conversation you have
open says so once, in a quiet line: "Hold to talk can't include a screenshot right now."
Changing back to one that can adds "At this point, holding to talk could send a screenshot to"
and the model's name. On a Mac, that line waits until Screen Recording is allowed. A model on [your own server](local-chat.md) counts as one that can't until
you allow it screenshots, so allowing that while it is your default adds the second line. The line
isn't saved with the conversation, so it's gone after you restart Kumochi. It appears only in the
conversation that is open, once its messages have loaded: a change made before you first open chat,
or in a new conversation you haven't sent anything in yet, leaves no line. A change made with the
setting off, or in a task that uses its own model, is noticed later and may leave no line.

A hold says nothing more about the screenshot while you hold, unless the model doesn't support
screenshots: then the peek says so from the start. If the screenshot couldn't be included, the peek says why: the screen wasn't ready, the display changed, the
display is mirrored and can't be captured yet, the screenshot was too large, Kumochi isn't allowed to record the screen, the model doesn't support screenshots, or you turned the setting off
during the hold. Turning the setting off while a screenshot is waiting to be sent withdraws it.

## Marks on your screen

With a cloud model and a screenshot, Kumochi can point things out with marks and short labels over
your desktop as it answers. It marks when you ask it to, and without being asked when finding
something is part of the answer: where a control is, which of several to pick, what to press
next. Asked what's wrong with something, it names the cause, marks what shows it one step at a
time and ends with the fix. Asked only what something is or says, or to explain or rewrite it,
it answers in words: asked what you are pointing at, it names the thing where your line gathers
most, without marking it.

When the model names words to mark, Kumochi uses your computer's text recognition to find
them near the spot the model chose. For this it keeps a sharper black-and-white copy of
the same screenshot in memory on your computer until the answer ends. It never sends that
copy or saves or shares the text it finds. If it can't find one clear match quickly, the
mark stays where the model put it.

The marks do not take clicks: a click reaches the app underneath.
Shown marks stay up on clicks in the same window, though a click before they arrive skips them. A wheel scroll or key in another
app, switching apps, another hold, turning screen sharing off, locking the session (on a Mac, only
once it sleeps) or losing the connection clears the marks.
They also go 60 seconds after the answer ends; that time limit isn't for other drawings.
Esc clears the marks, and if their answer is still running, the same press stops it too. Marks are the model's reading of the picture and can be wrong,
so look at what a mark is on before you click.

A page that loads late, a moving video, a touch or a two-finger gesture on a touchpad can leave
marks in the wrong place until you scroll, press a key or switch apps, or their time runs out.
Moving the pointer alone doesn't clear them. If marks are skipped, the peek says "Marks skipped: your
screen may have changed". The model can still answer from that picture. To try again, include
the screen and wait for the mark before clicking or typing.

Locking your computer can't take back a picture already sent to the model. On a Mac, a pinch,
Mission Control, Show Desktop or a lock without sleep can also leave marks up until the next key,
scroll or app switch, or their time limit.

Marks show on your main display only.

Not checked yet: HDR and exclusive fullscreen.

## More than one display

Kumochi hasn't been tried on real hardware with more than one display, on Windows or on a Mac. That
includes displays at different scales, mirrored or rotated ones, and plugging one in or out while
Kumochi runs. If Kumochi can't tell which display you pointed at, it says so. If it notices a display
change while taking a screenshot, it discards the screenshot without sending it. When the displays
change, Kumochi clears its marks. If a screenshot shows the wrong display, a mark or drawing lands
in the wrong place, or Kumochi's dock goes missing, please tell us with
[**Report a problem**](troubleshooting.md#report-a-problem), and say how your displays are
arranged and which one is the main one.

## What happens to a screenshot

- It can go only to the model you chose: the one the chat or task shows.
- [Your own server](local-chat.md#what-a-local-model-can-do) needs a separate yes first, and can
  keep or forward it.
- Kumochi keeps the screenshot and the sharper black-and-white copy for marks in memory
  until the reply ends. It never saves either to a file or sends the sharper copy.
- It stays with that reply: if Kumo uses tools, the follow-up requests can send it again. Later
  messages never carry it.
- On Windows, [Claude Code](accounts.md#pictures-with-claude-code) handles the screenshot itself
  and may keep a copy.
- In chat history, a small screen icon under your message means a screenshot may have gone with it.
  A missing icon doesn't prove none was sent while a reply is still running.
