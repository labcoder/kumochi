# Settings

Click the dock, then **Settings…**. The **General** tab lets you change the assistant's name
and your name. Press Enter, Tab, or click outside a name field to save it. The label shows
**Unsaved**, **Saving…**, or **Saved**. A failed save restores its saved value and explains the problem
beside the field. Change the field to clear that error and try again.

Names use one line and 1–24 characters, with surrounding whitespace removed. Leave **Your
name** blank to unset it. Settings are stored locally; changing a name doesn't switch tasks
or discard your message draft. If the background process is disconnected, reconnect before
editing. **Accounts** manages your [model accounts](accounts.md) and
[GitHub connection](github.md). In NativeShell the section is called **Connections**; see
[accounts](accounts.md#nativeshell) for its sign-in buttons.

**Advanced tuning.** To change a built-in limit in `config.toml`, see [Tuning](tuning.md).

In NativeShell, open **Settings…** from the tray (it opens on the screen switch under **Privacy**)
or press Ctrl+, in the active panel. Use Up and Down in the sidebar to choose a section, then Tab
into its controls. Under **Appearance**,
**Theme** offers **Match system**, **Dusk**, or **Day**. You can also choose a **Backdrop**: **Glass**
(on macOS 26 and later, the default there), **Blurred** where the system supports blur, or
**Solid**. A choice is listed only where the system can draw it. If it can't, the dock uses the
richest one it can, or Solid when transparency is reduced or a Windows contrast theme is on, without changing your preference. The backdrop is for the dock's peek and panel; Kumochi's
own window, from **Open as window**, is always solid. **Panel width** sets how wide the peek and the
docked panel open: **Small**, **Medium** (the default) or **Large**. The change shows at once. On Windows,
larger text widens them further. The panel opens at no more than about half the screen's width, so on a small display two
choices can look the same. In a wide panel Kumo's answers keep to a comfortable line length, while tables and
code use the full width. Kumochi's own window keeps its size. Each choice is a picture of it over a round button; use the
arrow keys to change a focused choice. **General** has **Kumo’s name** and **Your name**, which
save when you press Enter or leave the field. Esc puts the saved name back, and the next Esc
closes the panel. Under the label each says **Unsaved** or **Saved**, with a check once
your edit is saved. **How Kumo should help** is one box for anything you want Kumo to keep in
mind, like a language or a tone: up to 2000 characters over several lines. It saves when you
leave the box; if the save fails your text stays so you can try again, and Esc puts the saved
text back. It joins each chat request to your chosen model, not the titles or summaries Kumo
writes, and applies from your next message. Clearing the box removes it. **Language** offers
English. **Bar position** moves the bar to one of nine presets, as the tray's positions do. If
you drag the bar to a custom point along an edge, Settings shows **Custom position** and names
the nearest preset. The bar stays at the custom point until you pick a preset or move it again.
If a move you pick fails, the row says **Couldn't move the dock.**
**Quit Kumochi** quits as the tray's **Quit** does, asking first if a task is still running and
the warning is on. If you can reach **General** while the question is pending, **Cancel Quit**
lets you stay. The tray menu can't open Settings during the question, and **Cancel Quit** can't
undo an accepted quit. If you chose **Don’t show this again**, turn on **Ask before quitting during
a task** in **General** to bring the warning back. On Windows, **Open when Windows starts**
adds Kumochi to the apps Windows opens when you sign in, or takes it off. The switch shows what
Windows has: if you turned Kumochi off in Task Manager's **Startup apps**, it says so, and you turn
it back on there. **Kumo’s frame rate** offers **Balanced**
(every refresh when Kumo has your attention, and slower when it's small beside other things) or **Uncapped** (the display's refresh rate everywhere while Kumo is animating). A setting whose save takes a moment shows **Saving…** in place of its description, and a refused
save goes back to the saved choice and says **Not saved. Try again.** there; point at it to see why. Nothing on the page moves meanwhile. The description returns once a save of
that setting succeeds, or once you edit a refused name. Confirmed changes take effect without restarting.

**Text size.** On Windows, Kumochi's text follows the system's text size. On a Mac, it doesn't
follow **Text size** in System Settings, under **Accessibility → Display**. To make it bigger on a
Mac, use **Zoom** under **Accessibility**, or choose **Larger Text** under **Displays**, which enlarges
everything on the screen
([Apple's guide](https://support.apple.com/guide/mac-help/increase-the-size-of-whats-on-your-screen-mchlbc4c53ca/mac)).

In Settings, Ctrl+Tab goes to the next tab and Ctrl+Shift+Tab to the previous one, wrapping at
either end, on Windows and the Mac. In the GPUI shell, focus returns to the Settings frame; use
Tab or Shift+Tab to reach its controls and Space to choose a focused radio. In NativeShell, focus
moves to the new section's name in the sidebar, and nothing changes while a question is open.

**Voice** shows speech input's reported installation/load status and its idle preference:
**Keep loaded**, **After 15 minutes**, or **After an hour**. A choice says **Saving…** while it
waits for the background process to save it. If saving is refused, the saved choice returns
and the error stays beside the control until a successful retry. Offline controls are disabled;
reconnecting reads the saved preference instead of assuming an interrupted save succeeded.
**Hold to talk** is the checkbox above it.

**Speak answers aloud** saves your preference for spoken replies when playback is available.
You can choose it before a voice is installed; it doesn't download a voice or start recording.
Use **Install spoken replies** (**Install** beside Talking back in NativeShell) on the same tab
to install the voice and see its setup status.
If Settings asks you to finish or stop current work first, the saved choice hasn't changed.
Try again once that work is done.

**Privacy** has one checkbox, named for your assistant: **Kumo can see what you see**, and a
**Your data** group with **Clear Kumo's chat** and **Delete everything**
([Accounts](accounts.md#delete-everything)). While
it's on, a hold to talk also sends the model you're using one screenshot of the screen your
pointer is on, taken when you let go. It's only for holds: a message you type sends your screen only
when you [include it](chat.md#include-your-screen). A hold's screenshot goes to the model service you
connected and nowhere else, and Kumochi keeps no copy once the answer is done. With Claude Code it goes through
Claude Code's own process, which may keep a copy for a while
([Pictures with Claude Code](accounts.md#pictures-with-claude-code)). The setting starts on, unless
you had turned off the earlier setting that shared one window.
[Voice](voice.md#showing-your-screen) says what is in the screenshot and what is left out.
In NativeShell it's a switch, and the page goes on to say what stays on this computer, what
leaves it and that Kumochi does no tracking. When the background process still has deleted
history waiting to be cleaned up, **Your data** says so: the old copies stay on this computer
until cleanup can run. If shortcut screenshots are unavailable in this
session, the switch still saves your choice, which may apply after a restart. When available,
an eligible hold on the shortcut can include a screenshot if screen sharing is on and
the selected model supports it.
Where shortcuts are supported, **Try it here** is only practice: it doesn't open chat,
record audio or take a screenshot.

On a Mac, **Privacy** also shows **Input Monitoring**, which lets Kumochi hear the talk shortcut
while you're in another app. In the installed Mac app, **Allow** and **Open Settings** both open
Input Monitoring in System Settings. If Kumochi isn't listed, drag the **Drag Kumochi** tile from
the small panel into the list, or use **+** to add the app. Turn on the switch yourself; a drag
doesn't grant access. The row also offers **Ask macOS instead** while the system can still show
its prompt. If Kumochi couldn't check the grant, the row offers **Open Settings** and
**Check again**, which only rereads it. **Not now** ends the attempt. The panel follows System
Settings while it is in front,
or hides during movement with Reduce Motion. If you turn it on while Kumochi runs, the row asks
you to quit and reopen Kumochi to use it.
While Kumochi reconnects to its background process, the row's buttons wait.

The preference can be chosen before speech input is installed. It doesn't install models,
start recording, reload an unloaded model or change spoken replies. **Installed · unloaded**
means the installed speech-input files remain available without a ready recognizer; it is not
a measurement of freed memory. See [voice](voice.md).

**Max frame rate** caps how fast the dock animates. **Automatic** picks 60 or 72, whichever
suits your display; a higher cap is smoother and uses more power. Kumochi draws at a rate your
display's refresh divides evenly, so motion stays steady, and Settings shows that rate. On a
75–119 Hz display that's about half the refresh; choose 120 or 144 there for smoother motion.
In NativeShell it limits only how fast drawings on your screen animate; Kumo has his own
**Kumo’s frame rate**, on the same page.

**Model** lists the models your connected accounts offer: ChatGPT's, Claude Code's and the
models Kumochi knows from a checked Anthropic API key. Picking one makes it the default. A saved
default that no account offers any more stays selected, shown by its id, while it remains your
saved default, and messages that would use it are refused as unavailable. ChatGPT and Claude Code
can replace a missing default of theirs on their own; an Anthropic API key's saved default stays
until you pick another. **Model** says **Saving…** until the
background process answers; a refused save returns the saved model and explains why at the top of
the page. Kumo and every task without a
model of its own use the new default from their next message; a reply already under way finishes
on its model, and a hold to talk in progress is cancelled.

In NativeShell, the default model has its own tab, **Models**. **Chat** is the model Kumo uses,
and every new task starts with it. Its button shows the model and how hard it thinks; press it
to pick another with the same picker as the chip in Kumo's chat ([chat](chat.md#nativeshell)).
The same tab sets up a [model on your own computer](local-chat.md).

**Dock position** offers the same nine anchors as the tray. Choosing one here moves the dock
without closing Settings; the panel follows its new anchor. The choice is saved for the next
launch. If a save is refused, the last saved position returns unless a newer choice is pending.
While disconnected, a pick still moves the dock and the latest choice is saved after reconnect.

In the classic shell, the taskbar checkbox saves whether Kumochi should also have a Windows taskbar button. Its
button opens the status panel; **Close window** requests Quit. If Windows refuses the change,
General reports it without changing the saved preference. While enabled, Alt-Tab has a blank
preview.

In NativeShell on Windows, **Show in the taskbar** is a switch in **General**. The tray icon
is independent. The choice applies after the save is confirmed and is restored on the next start.
The switch is unavailable until Settings loads and while disconnected. A refused save returns it
to the saved choice. A problem applying that choice in Windows is shown under the switch without
changing the saved value.
The taskbar button opens Chat or restores its open window; **Close window** uses the tray's
quit path, including its working-task confirmation.

**Version and build** identifies the running app. Its copy button copies that complete value.
In NativeShell, **About** shows Kumo, the version and the **Version and build** line with its
**Copy** button, with links to Help and the source code. In an
installed Windows build or a Mac app bundle, **Licenses and notices** opens a list: Kumochi's
license, the third-party notices, and the license of each voice and speech model. Each opens in
your usual text viewer. The list is closed again the next time you open Settings.
**Quit** ends Kumochi through the same shutdown path as the tray, and remains available offline.

Settings stays open when you switch to another app. Esc first stops active work or clears a
drawing. Otherwise it cancels the field you're editing without saving; press Esc again to
close Settings. **Close** also closes it, saving an active edit as if
you had left the field. Closing gives keyboard focus back to the previous app when Settings
still has it.

Opening the typing panel or Tasks, or choosing a tray position, also closes Settings. If an edit can't
be sent or fails validation, the dock says **Settings not saved**; reopen Settings to correct
or cancel it. The draft stays there. While Settings is open, the status panel is hidden;
close Settings to reach Retry. Retry and Quit are also in the dock's native menu.

If the dock says **Check settings**, open Settings for the full explanation. A successful retry
of the field that failed clears that notice. If the settings file can't be read, preserve it
and restore a compatible copy before restarting. Do not delete `config.toml` from an
existing profile. While it can't be read, **Delete everything** can't keep downloaded voice
models, because that file lists them: check **Also remove downloaded voice models**, on the
confirmation or beside **Try again** if a deletion is already under way. Debug builds use
`%APPDATA%\Kumochi Dev`, separate from an installed copy.
