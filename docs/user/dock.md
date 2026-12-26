# The dock

The dock is a short line at the edge of your screen, at the top center until you move it. Hover over
it to see Kumo and the current status in a card, the peek.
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
the **Menu** key. Use the arrows and **Enter** to choose **Open Kumochi**, **Open as window**,
**Settings**, **Dock position** or **Quit Kumochi**. **Stop**, **Clear** and **Retry** are there when
they apply. None of these steps
focuses the peek. **Esc**
closes Chat and returns you to the previous window if you haven't switched away.
When you opened Chat from the notification area, that window is the taskbar.

The space between the line and the open peek keeps it open as you move the pointer across, and
doesn't take clicks away from the app underneath. Move away from the dock, peek and gap to close it
after a short grace period.

The line steps aside while another app is full screen on the main display, and while the
window from **Open as window** is open; it comes back when that app leaves full screen, or when you
minimize or close the window. An ordinarily maximized window doesn't hide it. On Windows, an app in front
whose borderless window covers the whole main display counts as full screen; full screen on
another display, and exclusive modes with no such window, aren't noticed. On a Mac, full screen
means macOS full screen; an app that covers the screen in its own way, as some games do, isn't
noticed.

Use the tray menu to choose one of nine positions: top, middle or bottom, aligned left,
center or right. Kumochi saves this choice and restores it when you restart. A choice made
while disconnected moves the dock immediately and is sent when the background process reconnects.
If saving is refused, the dock returns to its saved position. **Bar position** in **Settings →
General** offers the same nine. The dock moves by itself when the main display, its resolution or its
scale changes.

You can also drag the line to move the dock: it shows where it will go, and
letting go places it there. While you drag, Kumochi holds [Esc](escape.md) from other apps, and pressing
it cancels the drag so the dock goes back to its place. If another app already holds Esc, the
drag doesn't start on Windows; on the Mac it goes on without Esc.

Right-click the icon for the tray menu; on the Mac, click the menu bar icon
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
Kumochi asks first; a chat reply by itself doesn't prompt. Choose **Cancel** or press Esc
to keep working. **Don't show this again** is saved only when you choose Quit. Closing a panel
alone doesn't quit.

While you hold [the shortcut](shortcut.md), the line turns the accent colour to show it's
listening. A double tap opens the panel under the dock, on Chat, with the cursor in the message box.
The panel has three tabs, **Chat**, **[Tasks](tasks.md)** and **[Settings](settings.md)**.
[Esc](escape.md) or switching to another window hides it and keeps your draft. Switching away leaves
your chosen window in front.
