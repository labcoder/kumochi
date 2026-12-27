# Settings

Open **Settings** from the tray (it opens the window on the screen switch under **Privacy**), choose the
panel's **Settings** tab, or press Ctrl+, in the active panel. Use Up and Down in the sidebar to choose
a section, then Tab into its controls. Ctrl+Tab goes to the next section and Ctrl+Shift+Tab to the
previous one, wrapping at either end, on Windows and the Mac; nothing changes while a question is open.

Settings are stored on this computer. If the background process is disconnected, reconnect before
editing. A setting whose save takes a moment shows **Saving…** in place of its description, and a refused
save goes back to the saved choice and says **Not saved. Try again.** there; point at it to see why. Nothing on the page moves meanwhile. The description returns once a save of
that setting succeeds, or once you edit a refused name. Confirmed changes take effect without restarting.

Settings in the panel closes when you switch to another app; the window stays open. Esc first stops
active work or clears a drawing. In a name or the help box you're editing, it first puts the saved text
back; press Esc again to follow that order.

**Advanced tuning.** To change a built-in limit in `config.toml`, see [Tuning](tuning.md).

## General

**Kumo’s name** and **Your name** save when you press Enter or leave the field. Names use one line and
1–24 characters, with surrounding whitespace removed. Leave **Your name** blank to unset it. Under the
label each says **Unsaved** or **Saved**, with a check once your edit is saved.

**How Kumo should help** is one box for anything you want Kumo to keep in
mind, like a language or a tone: up to 2000 characters over several lines. It saves when you
leave the box; if the save fails your text stays so you can try again, and Esc puts the saved
text back. It joins each chat request to your chosen model, not the titles or summaries Kumo
writes, and applies from your next message. Clearing the box removes it.

**Language** offers English.

**Bar position** moves the bar to one of nine presets, as the tray's positions do. If
you drag the bar to a custom point along an edge, Settings shows **Custom position** and names
the nearest preset. The bar stays at the custom point until you pick a preset or move it again.
If a move you pick fails, the row says **Couldn't move the dock.**

On Windows, **Show in the taskbar** gives Kumochi a taskbar button too. The tray icon
is independent. The choice applies after the save is confirmed and is restored on the next start.
The switch is unavailable until Settings loads and while disconnected. A problem applying the choice in
Windows is shown under the switch without changing the saved value. The taskbar button opens Chat or
restores its open window; **Close window** on its menu quits as the tray does, asking first if a task is
still running.

On Windows, **Open when Windows starts**
adds Kumochi to the apps Windows opens when you sign in, or takes it off. The switch shows what
Windows has: if you turned Kumochi off in Task Manager's **Startup apps**, it says so, and you turn
it back on there. A new install turns it on, unless **Startup apps** has Kumochi off, and updating keeps your choice.

**Kumo’s frame rate** offers **Balanced**
(every refresh when Kumo has your attention, and slower when it's small beside other things) or **Uncapped** (the display's refresh rate everywhere while Kumo is animating).

**Max frame rate** caps how fast drawings on your screen animate. **Automatic** picks 60 or 72, whichever
suits your display; a higher cap is smoother and uses more power. Kumochi draws at a rate your
display's refresh divides evenly, so motion stays steady, and Settings shows that rate. On a
75–119 Hz display that's about half the refresh; choose 120 or 144 there for smoother motion.

**Quit Kumochi** quits as **Quit Kumochi** in the tray menu does, asking first if a task is still running and
the warning is on. If you can reach **General** while the question is pending, **Cancel Quit**
lets you stay. The tray menu can't open Settings during the question, and **Cancel Quit** can't
undo an accepted quit. If you chose **Don’t show this again**, turn on **Ask before quitting during
a task** in **General** to bring the warning back.

## Appearance

**Theme** offers **Match system**, **Dusk**, or **Day**. You can also choose a **Backdrop**: **Glass**
(on macOS 26 and later, the default there), **Blurred** where the system supports blur, or
**Solid**. A choice is listed only where the system can draw it. If it can't, the dock uses the
richest one it can, or Solid when transparency is reduced or a Windows contrast theme is on, without changing your preference. The backdrop is for the dock's peek and panel; Kumochi's
own window, from **Open as window**, is always solid. **Panel width** sets how wide the peek and the
docked panel open: **Small**, **Medium** (the default) or **Large**. The change shows at once. On Windows,
larger text widens them further. The panel opens at no more than about half the screen's width, so on a small display two
choices can look the same. In a wide panel Kumo's answers keep to a comfortable line length, while tables and
code use the full width. Kumochi's own window keeps its size. Each choice is a picture of it over a round button; use the
arrow keys to change a focused choice.

**Text size.** On Windows, Kumochi's text follows the system's text size. On a Mac, it doesn't
follow **Text size** in System Settings, under **Accessibility → Display**. To make it bigger on a
Mac, use **Zoom** under **Accessibility**, or choose **Larger Text** under **Displays**, which enlarges
everything on the screen
([Apple's guide](https://support.apple.com/guide/mac-help/increase-the-size-of-whats-on-your-screen-mchlbc4c53ca/mac)).

## Connections

Manages your [model accounts](accounts.md) and [GitHub connection](github.md).

## Models

**Chat** is the model Kumo uses, and every new task starts with it. Its button shows the model and how
hard it thinks; press it to pick another with the same picker as the chip in Kumo's chat
([chat](chat.md)). It lists the models your connected accounts offer: ChatGPT's, Claude Code's and the
models Kumochi knows from a checked Anthropic API key. A saved
default that no account offers any more stays selected, shown by its id, while it remains your
saved default, and messages that would use it are refused as unavailable. ChatGPT and Claude Code
can replace a missing default of theirs on their own; an Anthropic API key's saved default stays
until you pick another.
Kumo and every task without a model of its own use the new default from their next message; a reply
already under way finishes on its model, and a hold to talk in progress is cancelled.

The same section sets up a [model on your own computer](local-chat.md).

## Voice

**Use voice** turns holding to talk on or off, and **Speak answers aloud** saves your preference for
spoken replies. You can choose either before a voice is installed; neither downloads a model or starts
recording. **Free memory when idle** offers **Keep loaded**, **After 15 minutes** or **After an hour**.
See [voice](voice.md) for installing and removing each part.

## Shortcut

Choose or practice the keys you hold to talk and double-tap to type; see [the
shortcut](shortcut.md#your-own-shortcut). **Try it here** is only practice: it doesn't open chat,
record audio or take a screenshot.

## Privacy

**Kumo can see what you see** is a switch, named for your assistant. While
it's on, a hold to talk also sends the model you're using one screenshot of the screen your
pointer is on, taken when you let go. On a Mac, a hold's screenshot also needs Screen Recording
and Input Monitoring allowed (below). It's only for holds: a message you type sends your screen only
when you [include it](chat.md#include-your-screen). A [model on your own server](local-chat.md#what-a-local-model-can-do)
needs a separate yes in Models. Privacy names the server, which may keep or forward screenshots.
Kumochi keeps no copy once the answer is done. With Claude Code it goes through
Claude Code's own process, which may keep a copy for a while
([Pictures with Claude Code](accounts.md#pictures-with-claude-code)). The setting starts on, unless
you had turned off the earlier setting that shared one window.
[Voice](voice.md#showing-your-screen) says what is in the screenshot and what is left out.
If shortcut screenshots are unavailable in this session, the switch still saves your choice, which may
apply after a restart. The page goes on to say what stays on this computer, what
leaves it and that Kumochi does no tracking, and **Open folder** shows the files Kumochi saved.

**Your data** has **Clear Kumo's chat** and **Delete everything**
([Accounts](accounts.md#delete-everything)). When the background process still has deleted
history waiting to be cleaned up, **Your data** says so: the old copies stay on this computer
until cleanup can run.

On a Mac, **Privacy** also shows **Screen Recording**, which lets Kumochi take the screenshot a
hold or a message includes, and **Input Monitoring**, which lets Kumochi hear the talk shortcut
while you're in another app. In the installed Mac app, a row's **Allow** and **Open Settings** both open
that permission's own list in System Settings, Screen Recording or Input Monitoring, without
making macOS ask. If Kumochi isn't listed, drag the **Drag Kumochi** tile from
the small panel into the list, or use **+** to add the app. Turn on the switch yourself; a drag
doesn't grant access. While macOS can still show its own prompt for that permission, the row also
offers **Ask macOS instead**, which makes macOS show it. Where Kumochi has no tile to offer,
**Allow** makes macOS show that prompt the first time, and opens the list after that.
If Kumochi couldn't check the grant, the row offers **Open Settings** and
**Check again**, which only rereads it. **Not now** ends the attempt. The panel follows System
Settings while it is in front,
or hides during movement with Reduce Motion. If you turn Input Monitoring on while Kumochi runs, its row asks
you to quit and reopen Kumochi to use it.
While Kumochi reconnects to its background process, the row's buttons wait.

**Privacy** on a Mac also shows **Other apps**: the permission macOS asks for before an app may
read and use other apps. Kumochi doesn't do that yet, so you can leave it off; nothing asks for
it unless you press the row's button. The row names the pane as your macOS does: Accessibility,
Device Control and Data Access, or, from macOS 27.3, System & App Protection Override, where
you add Kumochi with **+** and choose which apps it may use. The row then says **Allowed**, or
**Limited to the apps you chose in System Settings**. If you asked and it's still off, or it was
turned off while Kumochi was open, the row says so and offers **Open Settings**. The macOS 27.3
steps haven't been checked on a Mac running it yet.

## About

**About** shows Kumo, the version and the **Version and build** line, whose **Copy** button copies that
complete value, with links to Help and the source code. In an
installed Windows build or a Mac app bundle, **Licenses and notices** opens a list: Kumochi's
license, the third-party notices, and the license of each voice and speech model. Each opens in
your usual text viewer. The list is closed again the next time you open Settings.

If **Report a problem** appears in About, it opens a draft in your mail app with the
Kumochi build, system version and the architecture Kumochi was built for. Describe what
happened and what you expected. If you don't use a mail app, choose **Copy address**
and **Copy details** and paste them into a new message.

Kumochi sends nothing. Your mail app may save or sync the draft before you send it.
Nothing is attached. To include a [log or crash record](quitting-and-recovery.md),
choose **Open folder**, then `logs`. Read the file before attaching it yourself.

## If the settings file can't be read

Keep it,
and restore a compatible copy before restarting. Do not delete `config.toml` from an
existing profile. While it can't be read, **Delete everything** can't keep downloaded voice
models, because that file lists them: check **Also remove downloaded voice models**, on the
confirmation or beside **Try again** if a deletion is already under way. Debug builds use
`%APPDATA%\Kumochi Dev`, separate from an installed copy.
