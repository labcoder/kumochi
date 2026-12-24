# The dock

In the NativeShell preview, hover over the line to see Kumo and the current status.
When Kumo is idle, the peek shows how to reach it: "Hold Ctrl + Alt to speak, double tap to
write" ("Control + Command" on a Mac, or [your own shortcut](shortcut.md#your-own-shortcut)), or
only the double tap while voice is off. Below that, "Voice on" (with a dot) or the voice's state,
then your default model.
The peek doesn't take the keyboard. Click the card or the strip between it and the
line to open the Chat field. Clicking the line itself does nothing; a touch or pen tap
on the line shows the peek. If the background connection fails, **Retry** on the
card and the first item in the tray menu retry the same connection.
While Kumo answers in Chat, its eyes can show the reply's mood: happy, sad or excited.
The mood fades 1.5 seconds after the reply finishes, and at once if the reply is interrupted,
a new reply starts or the connection drops.
On Windows the peek announces its status when it opens, and announces new completions
and failures while it stays open. It doesn't announce task titles. It also announces a
[reply it shows](voice.md#when-the-answer-isnt-read-aloud).

To open Chat from the keyboard, double-tap the [shortcut](shortcut.md). You can
also press **Windows+B**, use the arrow keys to reach Kumochi in the notification
area (open the hidden-icons menu first if needed), then press **Shift+F10** or
the **Menu** key. Use the arrows and **Enter** to choose **Open Kumochi**,
**Dock position**, **Retry** when available, or **Quit**. None of these steps
focuses the peek. In Chat, the draft field is the only Tab stop for now. **Esc**
closes Chat and returns you to the previous window if you haven't switched away.
When you opened Chat from the notification area, that window is the taskbar.

## Put Kumo on an app

In NativeShell you can pull Kumo off the open peek with the mouse and leave him on another app's
window.

1. Open the peek, press on Kumo and drag him out. He follows the pointer.
2. Hold him over the title bar of a window. When it can take him, a label says "Drop on" and names
   the window, or the app on a Mac.
3. Let go. He sits on the title bar and moves with that window.

Let go anywhere else, or press [Esc](escape.md), and he flies back to the dock. Some windows can't
take him, such as one with no room on its title bar or one whose title bar Kumochi can't find.
Then no label shows.

To move him, press on him where he sits and drag him to another window. If you let go over
nothing, he goes back to the dock. Esc puts him back where he was sitting, and a plain click leaves
him there. A click beside him goes to the app, as usual.

He comes back to the dock by himself when you open the peek or a panel, when you hold to talk, or
when his window is closed or minimized, or hidden on a Mac. While another window covers his, he is
covered too.

He is never in the screenshots Kumochi sends to your model. If you hold to talk while he sits on a
window and let go before he is back at the dock, your words go [without a
screenshot](voice.md#showing-your-screen), and Kumochi says so.

While he sits on an app, a double tap of the [shortcut](shortcut.md) starts a
[task linked to that app](tasks.md#a-task-linked-to-an-app).

The rest of this page describes the default shell.

The dock is a short line at the top center of your screen's work area. Move the pointer onto
it to open the peek: Kumo beside a small status panel, which shows Starting, Ready,
Reconnecting or Offline. The space between the line and the open peek keeps it open as you
move the pointer across. Move away from the dock, peek and gap to close it after a short
grace period. Opening the peek doesn't take focus from your current app. Pressing the line
does nothing for now.

The peek's buttons are **Chat…**, which opens the typing panel in the peek's place,
**Tasks…** and **Settings…**.

The thin band around the line takes clicks. The gap keeps the peek open on hover but doesn't
take clicks away from the app underneath.

The line itself has no label. Its status, Offline, **Check settings** and **Settings not
saved** show in the peek.

The line steps aside while another app is full screen on the main display, and while the
Kumochi window is open; it comes back when that app leaves full screen, or when you minimize
or close the window. An ordinarily maximized window doesn't hide it. On Windows, an app in front
whose borderless window covers the whole main display counts as full screen; full screen on
another display, and exclusive modes with no such window, aren't noticed.

Use the tray menu to choose one of nine positions: top, middle or bottom, aligned left,
center or right. Kumochi saves this choice and restores it when you restart. A choice made
while disconnected moves the dock immediately and is sent when the background process reconnects.
If saving is refused, the dock returns to its saved position and shows **Check settings**.
Moving the dock from the tray closes any open Settings panel,
saving an active edit as if you had left the field.

If the taskbar or display work area changes, choose the position again to realign the dock.
Display-scale changes currently require restarting the shell.

In NativeShell you can also drag the line to move the dock: it shows where it will go, and
letting go places it there. While you drag, Kumochi holds [Esc](escape.md) from other apps, and pressing
it cancels the drag so the dock goes back to its place. If another app already holds Esc, the
drag doesn't start on Windows; on the Mac it goes on without Esc.

In NativeShell, right-click the icon for the tray menu; on the Mac, click the menu bar icon
either way. **Open as window** opens Chat in a
separate window, and **Settings** opens it on Settings. On Windows the window comes to the front
with the keyboard, unless Windows refuses it, for example while an app running as administrator
is in front. During Welcome, and while Kumochi is still starting, both do nothing. **Retry** appears for a failed
background connection after automatic retries end.

If you quit with the window still open, minimized included, it comes back on Chat the next time
Kumochi starts, but only on the Mac and only with **System Settings → Desktop & Dock → Close
windows when quitting an application** turned off (it's on by default). It waits for Welcome to be
done and the dock to be placed. A window you closed, or left with Back to the dock, doesn't come
back. Windows never reopens it, as Windows does for any app that doesn't register for restart.
Either way, opening the window yourself puts it where you last left it. After the Mac signs you
back in, the window follows the same setting for now, not **Reopen windows when logging back
in**.

**Quit Kumochi** shuts down the app and its background process. If a task is Working,
NativeShell asks first; a chat reply by itself doesn't prompt. Choose **Cancel** or press Esc
to keep working. **Don't show this again** is saved only when you choose Quit. Closing a panel
alone doesn't quit.

While you hold [the shortcut](shortcut.md), the line turns the accent colour to show it's
listening. A double tap opens a small
typing box under the dock; [Esc](escape.md) or switching to another window hides it and keeps
your draft. Enter sends what you typed and the answer appears in the box. A message that can't
be sent stays there, with the reason. Switching away leaves your chosen window in front.
**[Tasks…](tasks.md)** opens stored conversations without changing where you type next.
**[Settings…](settings.md)** opens the name fields. Opening the typing box or Tasks closes
Settings, saving an active edit as if you had left the field.

If the status panel says **Check settings**, open **Settings…** for the full explanation and retry the
field that failed. A successful retry clears that notice.

If the status panel says **Settings not saved**, an edit couldn't be sent or failed validation.
Open **Settings…** to correct or cancel the edit; the draft stays there until you do.
