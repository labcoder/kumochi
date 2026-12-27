# Voice

Voice runs locally after its optional models are installed. Each part downloads separately:

| Part | Downloads | Installed size |
|---|---|---|
| Speech input | Parakeet TDT 0.6B v3, int8 | 670 MB |
| Spoken replies | Phonon 31M (Q8), its tokenizer and configuration, and the Juniper voice | 65 MB |
| [Talking back in other languages](#other-languages), optional | Supertonic 3 (int8) | 145 MB |
| [Graphics card voice](#graphics-card-voice), optional | LFM3-Audio 2B (Q4_K_M), its audio projector and the llama.cpp libraries that run it | 1,479 MB |

Sizes are decimal megabytes. Files come from pinned revisions on Hugging Face and its
`hf.co` download servers, without an account or credentials. The graphics card voice's libraries
come from llama.cpp's pinned release on GitHub. Installation and download
verification check each file's expected size and SHA-256. Start-up and idle reload do not
repeat SHA-256 verification for speech input or the Juniper voice. The Supertonic and graphics card
voices' model files are checked again each time they load, and the graphics card voice's libraries
each time its process starts. The other parts' native runtime ships with the app, not as a download.

Downloads need space for the remaining bytes plus 10%. Cancelled or interrupted downloads
keep their partial files for a later explicit attempt; they never resume just because the app
starts. In **Settings → Voice**, press **Install** on a part's row to
start setup for that part. A retry may verify or fetch files again, even when the status says
installed. **Load model** reloads installed, idle-unloaded speech input without another download.
There is no model picker.

The page shows each part on one line: what it does, its installation and load
status, and its size, such as **Speech to text · Installed · 670 MB**. Its buttons say
**Install** and **Remove**. Screen readers also hear the model's name, and each part's buttons
say which model they act on. Removing a voice while it's speaking stops the sound and keeps the
answer's text.
**Speak answers aloud** saves a preference and never downloads a model. The first spoken replies
install turns the preference on only if you haven't already set it. **Installed**
describes the voice model. Spoken replies also need an available
audio output and **Speak answers aloud** turned on. After the first install, answers are
spoken without a restart if nothing was under way when it finished. If the page says to
restart Kumochi to hear answers, restart Kumochi before expecting spoken replies.

Each setting is a row:
**Use voice** and **Speak answers aloud** are switches, and **Microphone** and **Free memory
when idle** are dropdowns, each with a line under it saying what it does. Under **Kumo's voice**,
**Play** uses the installed voice when Talking back is ready and the speaker isn't busy. It doesn't
download anything or add to your chat. Choose **Stop** or press Escape in Settings to end it.

The **Microphone** choice is saved to your profile, not applied to the Windows default.
**System default** removes the saved override. Reopen Voice to refresh the device list. If
Windows reports a privacy block, the page links to Windows microphone settings.

Holding to talk and **Check microphone** use the microphone you chose. If it isn't connected, Kumo
uses the system default and the row says so. If it's connected but can't be opened, the recording
ends rather than switch to another microphone. The row shows the choice for the next start: changing
it while Kumo listens leaves the open microphone as it is.

For speech input, **Free memory when idle** lets you keep its model warm or unload it after 15 idle minutes or
an idle hour. The policy takes effect only after
its setting is saved and speech input is ready. Active decoding finishes before idle unloading;
the status changes to unloaded only after the background owner reports release. This does not
certify how much native memory returned to Windows.

**Cancel voice setup** applies to pending setup for all voice features, not just speech input.
It also drops setup waiting for a removal to finish, without stopping the removal.
Some loading or finishing work cannot be stopped, including a model loading at startup.
Installed files and reusable partial downloads are kept. A request answer is not a cancellation
or release receipt: the current status can stay loading or later become ready. While a request is
pending, the model's row says **Starting setup…**, **Loading…**, **Cancelling…** or **Removing…**.
If the request fails or is refused, the reason appears below.
Only that status establishes whether a model is ready or unloaded.

Tab and Shift+Tab reach the labeled controls; Enter or Space activates a focused model button.
These are explicit Settings actions; opening the page or reconnecting does not start setup.
**Remove** deletes only the model on its own row. The page does not open the microphone.

A newly saved drawing step's narration goes to Chat if it isn't queued for speech.

## Other languages

On Windows (x64), Kumo can speak its answers in Spanish, French or Brazilian Portuguese
too:

1. In **Settings → Voice**, choose the language under **Voice language**.
2. Press **Install** beside **Talking back in other languages**. One download of 145 MB covers all three.

**Voice language** changes the voice, not the words, so pick the language your answers are in. It
applies from the next answer. Until the voice for the chosen language is installed, answers stay as
text: English needs **Talking back**, and the other three need this one. This voice takes longer to
start than the English one, so an answer's words often show before you hear them.
On Windows, each drawing step shows as Kumo says its sentence, in every voice language.

Supertonic 3's license doesn't allow some uses, such as giving medical advice or impersonating
someone without their consent. Read it under **Settings → About → Licenses and notices**.

## Graphics card voice

On Windows (x64), Kumo can answer in a more natural voice that runs on your graphics
card. It speaks all four languages and needs a card with at least 2.25 GiB of its own memory. It works
beside the installed voice for your **Voice language**, so install that first: **Settings → Voice** then
shows a **Graphics card voice** row if your card is big enough. **Install** downloads about 1.4 GB.

While it's loaded, the voice uses about 1.9 GB of the card's memory. **Free memory when idle** doesn't
change that. Ten seconds after it stops speaking, Kumochi checks the card once. If other
programs have filled it, the voice unloads, and loads again for a later answer once there's room.

Each answer is heard in one voice. Kumo uses the other voice, Juniper for English and Supertonic for
the rest, when the graphics card voice isn't loaded, or fails or is too slow before it makes a sound.
If it fails later in an answer, the speech stops there and the text stays. The row says how it's doing:

| The row says | What it means |
|---|---|
| **Installed** | It speaks your answers when the card can keep up |
| **Installed · waiting for graphics memory** | The card is too full, so the other voice speaks for now |
| **Installed · not in use** | It failed or was too slow, so the other voice speaks. **Retry setup** or a restart tries it again |
| **Can't run on this graphics card** | Its files are still here, but this card can't run it. **Remove** deletes them |

**Remove** stops the voice, even in the middle of an answer, and deletes its files. A cancelled first
download also leaves files that **Remove** deletes. The other voices stay installed. Removing the one
for your **Voice language** also stops this voice, because Kumo speaks a language only while that
language's own voice is installed.

LFM3-Audio's license limits commercial use by larger companies. Read it under **Settings → About →
Licenses and notices**.

## Hold to speak

**Use voice** starts on. Turn it off in **Settings → Voice** to disable holding to talk and
its key-down model reloads; changing the idle-unload preference does not turn it back on.

Hold the [shortcut](shortcut.md) and wait for **Listening** before speaking. Preparing or loading
is not recording permission: Kumochi enables audio collection after it sets the hold to
**Listening**. Releasing either key stops collection, transcribes locally and
sends nonblank words once through normal chat, using the captured target, model and connection.
An installed but idle-unloaded speech model can reload while the same hold is still down.
Missing models, an unavailable connection or an already-busy turn are refused before recording.
Right after Kumochi starts, ChatGPT's model list can still be loading. You can speak then too: your
words are sent once the list arrives. If it can't be loaded, a model on this computer may answer
instead, as for any message. Otherwise, or if your model isn't on the list, the dock says "Not
sent. Your words are in the box." and you can send them from there.
If normal turn capacity closes while speech is being transcribed, the hold ends as Busy
without saving the words or calling a model; it is not queued for a later retry.

The peek shows preparing, listening, stopping, transcribing and thinking.
While it listens, Kumo's light follows how loudly you speak, so you can see the microphone
hearing you. While Kumo reads an answer aloud, its light follows its own voice the same way.
With reduced motion on, Kumo stays still. Welcome's **Check microphone** shows the same light
before your first hold, and records and sends nothing.
The answer goes to Chat without opening it or taking focus from your app. Empty speech
creates no message. Recognized words become ordinary deletable chat history; raw audio is not
saved.

In Chat, if you press Enter in the message box while Kumo is still **Thinking…**
about what you said, Chat asks you to try again. It keeps your draft and doesn't cancel your
voice request. Press Enter again once Kumo starts answering or after you cancel the request.
If Kumo is already reading an answer aloud, sending a message can interrupt the speech.

### When the answer isn't read aloud

When Kumo doesn't read an answer aloud and Chat is closed, the peek writes the
answer out. It shows the newest two lines, or one with large text, and rolls up as each line
fills. If your system reduces motion, whole lines appear without rolling. After the last word, the
peek stays for 6 to 12 seconds, by the answer's length, and as long as the pointer is on it. Click
it to open Chat with the whole answer. When there's more than the peek shows and room to say so,
it says "Click for the rest in Chat".

If there's no answer to show, the peek says so for 6 seconds: "Stopped", "No answer came
back.", "The answer broke off." if the connection drops, or why the reply failed.

A screen reader hears the whole answer once, when it's complete, even if the peek has closed. It
doesn't if you opened Chat, a task or the window first.

## Showing your screen

While **Kumo can see what you see** is on in **Settings → Privacy** (the switch carries your
assistant's name), a hold to talk also sends your model one screenshot: the screen your pointer
is on, as it is at the moment you let go of the shortcut, shrunk to fit 1280 by 720 before it
goes. Everything visible on that screen is in the screenshot, including passwords,
notifications and windows running as administrator. Kumochi doesn't look for or hide anything
in it, so turn the setting off, or move what you don't want sent out of view, before you hold.
The setting is only for holds: with it off, you can still
[include your screen](chat.md#include-your-screen) in a message you type.
The setting starts on, unless you had turned off the earlier setting that shared one window.

On a Mac, macOS must also allow Kumochi under **Screen Recording**. Its row is in
**Settings → Privacy** and in Welcome. In the installed Mac app, **Allow** there opens Screen
Recording in System Settings, where you turn Kumochi on yourself, and **Ask macOS instead** makes
macOS show its own prompt ([Settings](settings.md#privacy)). A hold or a message never makes
Kumochi ask. macOS may still show its own reminder that Kumochi can record the screen.
Until it's allowed, a hold still sends your words, and the peek says
"Screen not included: Kumochi isn't allowed to record the screen". The Mac also needs
[Input Monitoring](shortcut.md), which the talk shortcut already uses.

Three things are left out: Kumochi's own dock and panels; windows of apps that ask Windows to
keep them out of screenshots, which show blank; and some videos, which show black. On a Mac,
Kumochi's own windows are left out. Don't count on anything else being left out.

If you move the pointer while you hold, Kumochi draws its path on your screen as a pink line,
and the model gets the same line on its screenshot. A pointer that stays put draws nothing. The
line is drawn on your main display only: if you draw there and let go with the pointer on
another display, the screenshot is of that other display, without the line.

Nothing is captured while you hold. A hold cancelled before you let go captures nothing, and
one cancelled after you let go, before the answer starts, sends nothing.

Between holds the dock says nothing about the screenshot: not that a hold will send one, not
that the setting is off, and not that something else will stop it. A task with its own model
sends the screenshot to that model, not the default. If the conversation's model isn't
confirmed to accept screenshots when you press the keys, or that confirmation is withdrawn
during the hold, only the words go as long as the hold is still active. Only the words go
while a card's reply or Carry on has the input.
Changing the task's model or the default model during the hold cancels the hold: neither the
words nor a screenshot go.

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

In chat history, a small screen icon under your message means a screenshot may have gone with it.
Point at the icon to read that. When no screenshot was included, a line under the message says
why instead. Kumochi sends the screenshot only to the model you chose. [Your own server](local-chat.md#what-a-local-model-can-do)
needs separate permission and can keep or forward it. With Claude Code it goes through Claude Code's own process first, which may keep
a copy for a while ([Pictures with Claude Code](accounts.md#pictures-with-claude-code)). Kumochi keeps no copy: it holds the screenshot in memory until the reply ends
and never saves it to a file. The screenshot stays with the whole reply: if Kumo uses tools, the
follow-up requests for that reply can send it again, and Claude Code keeps it in the session it runs
for that reply. Later messages never carry it. The icon can appear only after history refreshes, so while
a reply is running, or just after you stop it, a missing icon doesn't prove no screenshot was
sent. In rare cases it can show on a message whose screenshot never left your computer: when
the request failed just as it started, before its upload began, or when Kumochi closed before it
recorded how the send ended.

Kumochi can point at things in that picture with marks and short labels over
your desktop as it answers. It marks when you ask it to, and without being asked when finding
something is part of the answer: where a control is, which of several to pick, what to press
next. Asked what's wrong with something, it names the cause, marks what shows it one step at a
time and ends with the fix. Asked only what something is or says, or to explain or rewrite it,
it answers in words: asked what you are pointing at, it names the thing where your line gathers
most, without marking it. The marks do not take clicks: a click reaches the app underneath.
Shown marks stay up on clicks in the same window, though a click before they arrive skips them. A wheel scroll or key in another
app, switching apps, another hold, turning screen sharing off, locking the session or losing the
connection clears the marks.
They also expire 60 seconds after the answer ends. That deadline applies only to desktop
annotations, not contained drawings. Esc takes the marks; if their answer is still running,
the same press stops it too. Marks are the model's reading of the picture and can be wrong,
so look at what a mark is on before you click.

The watch notices selected input, not changing pixels. A late page load, moving video,
touch or a touchpad's two-finger gesture can leave marks over content that has changed until
another recognized event or the deadline. Moving the pointer alone does not clear them.
If marks are skipped, the peek says "Marks skipped: your screen changed"; separate pipe
ordering can also cause that skip before a run is named. A lock cannot retract a picture
already sent to the model. On a Mac, a pinch, Mission Control, Show Desktop or a lock without sleep
can also leave marks up until the next key, click, scroll or app switch, or their time limit.

Not checked yet: displays at different scales, multiple monitors, HDR and exclusive fullscreen.

Esc, a target/model/connection change or deletion cancels pending voice input. Another key cancels while the shortcut
is held, not arbitrary typing after release.
Changing foreground apps alone does not cancel a global hold. Release
before Listening cancels rather than submitting startup audio. The peek
warns after 55 seconds if you're still holding; the microphone stops at 60 seconds.
If microphone cleanup cannot be confirmed, input stays unavailable and another recording is
refused; a timeout never means the microphone was released. Follow the restart warning if it
stays active. A system-default-device change does not migrate an already-open microphone.
Losing the connection cancels that recording; it never retries your words. Once microphone
cleanup is confirmed, its stop receipt is retried across reconnects until acknowledged.
Another hold waits for that acknowledgement. Unconfirmed cleanup still keeps input unavailable.
