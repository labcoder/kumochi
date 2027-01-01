# The shortcut and the dock

On Windows, the shortcut is **left Ctrl + left Alt**. On a Mac it's **left Control + left
Command**, because Control + Option is VoiceOver's modifier: holding it would also start VoiceOver
commands. You can [choose your own](#your-own-shortcut). Kumochi listens from any app without taking
those keys from it.

## What it does

- **Press and hold** the keys to talk, and release to send: [holding to talk](voice.md#holding-to-talk).
- **Double tap** them, two short presses with their releases less than 300 ms apart. The panel
  opens by the dock, on Chat, and takes focus. Input goes to Kumo unless you open
  [a task](tasks.md). [Esc](#esc) hides it, and the app you were using gets focus back. Whatever you
  typed is kept for next time.

Pressing any other key while holding the shortcut cancels it, and that key still reaches your app.
AltGr, used for characters like @ or € on many keyboard layouts, never triggers the shortcut. The
keys are sided: right Ctrl doesn't stand in for left Ctrl. Locking the screen, Ctrl+Alt+Del, sleep
and unplugging the keyboard cancel a press in progress.

## Your own shortcut

Open Settings → Shortcut (Welcome has it too), choose
**Press to set**, and press two to four keys that don't type anything: left or right Ctrl, Shift
and Win (Control, Shift and Command on a Mac), left Alt (Option), and at most one function key,
pressed last. If a combination isn't supported, the section says so. **Try it here** lets you
practice; it doesn't open chat, record audio or take a screenshot. A check marks what the press
you just made does: **Hold to talk** or **Double-tap to type**.

Once you choose **Save shortcut**, it works in every app right away, both to hold and to double tap,
and the default does nothing. Kumochi's hints show the new keys. **Restore default** switches back.
If a saved shortcut isn't supported any more, or your keyboard can't send it, Kumochi uses the
default and the section says so.

- **Other apps still get these keys.** If F6 does something in the app in front, it still does.
- **Esc cancels a hold.** The app in front doesn't get that press, except with a few shortcuts:
  - On Windows, if Ctrl keys are the shortcut's only modifiers, as in left Ctrl + F6. Windows keeps
    Ctrl + Esc for itself, so pressing Esc can also open Start.
  - On a Mac, if Option and Command are its only modifiers. macOS keeps Option + Command + Esc for
    itself, so pressing Esc can also open Force Quit.
  - If another app already uses Esc with the same modifiers.

  The hold is still cancelled. For the first two, the Shortcut section warns you before you save.
  To avoid it, choose a shortcut with another modifier, such as left Alt + F6 on Windows.
- **On a Mac, F-keys may need fn.** If your keyboard's top row controls brightness and volume, hold
  fn with the F-key, or turn on **Use F1, F2, etc. keys as standard function keys** in System
  Settings → Keyboard.

## On a Mac

If you choose Control + Option on a Mac while VoiceOver is running, the Shortcut section says the
two clash and points you to **Restore default**. Kumochi never changes your shortcut by itself.

On a Mac, Kumochi listens only once you allow it: turn Kumochi on in **System
Settings → Privacy & Security → Input Monitoring**, then quit Kumochi and open it again; opening
its window isn't enough. Until you allow it, Kumochi says it needs Input Monitoring, and the
Shortcut section in Settings and Welcome offers **Allow Input Monitoring…** or **Open Settings**.
**Open Settings** opens Input Monitoring in System Settings. If Kumochi can show its own row to
drag, **Allow Input Monitoring…** opens the same list with a small helper over the bottom of that
window: drag Kumochi's row from it up into the list if Kumochi isn't listed. macOS may take the row
wherever you let go over that window, the helper included, and ask for Touch ID or your password;
the helper steps aside while macOS asks. Press **Esc** before you let go to change your mind. You
can also use **+** to add the app. Then turn on the switch. If the helper covers **+** and **−**,
make the window taller or choose **Not now**, which closes the helper. If macOS can still show its
own prompt, use
**Ask macOS instead** when offered, or **Allow Input Monitoring…** when there's no row to drag.
If Kumochi couldn't check the grant, the row offers **Open Settings** and **Check again**, which
only rereads it.
**Show System Settings** brings the pane forward again.
**Not now** ends Kumochi's attempt but can't retract a macOS prompt already shown. Input Monitoring lets an app see the keys you press. Kumochi
uses only when the shortcut's keys go down and up, and whether another key was pressed
with them; it keeps nothing you type and sends none of it anywhere. Any key you press in another app also
ends a screenshot Kumochi hasn't taken yet. To stop it listening, turn
Kumochi off in Input Monitoring. You can change and practice a shortcut in Settings or Welcome
(below). You can also type by choosing **Open
Kumochi** from the menu bar item.

The shortcut doesn't start while a password field or Secure Keyboard Entry is on.

## The dock

The dock is a short line at the edge of your screen, at the top center until you move it. Point at
it to see the peek: a card with Kumo, how to reach him, the state of voice and your default model.
Click the card, or the strip between it and the line, to type in Chat. Clicking the line itself does
nothing; a touch or pen tap on it shows the peek.

- **The menu.** Right-click Kumochi's icon near the clock (on a Mac, click the menu bar icon) for
  **Open Kumochi**, **Open as window**, **Settings**, **Dock position** and **Quit Kumochi**.
  **Stop**, **Clear** and **Retry** are there when they apply.
- **From the keyboard** on Windows, press Windows+B, use the arrow keys to reach Kumochi (open the
  hidden-icons menu first if needed), then press Shift+F10 or the Menu key.
- **Moving it.** Drag the line, or pick one of nine positions from **Dock position** or
  **Settings → General → Bar position**. Esc cancels a drag.
- **The panel** under the dock has three tabs: **Chat**, [**Tasks**](tasks.md) and
  [**Settings**](settings.md). Switching to another window hides it and keeps your draft.
- **Out of the way.** The line hides while another app is full screen on the main display, and while
  the window from **Open as window** is open.
- **Quitting.** Closing the panel or the window leaves Kumochi running. **Quit Kumochi** closes it,
  asking first if a task is working.

## Esc

Esc does one thing at a time, in this order:

1. Cancels a hold or stops the answer. After you let go, your words and any
   [screenshot](screen.md#when-you-hold-to-talk) may already have reached the model, even if no
   answer shows yet. What you've received stays. If the answer is already written and Kumo is only
   reading it aloud, just the voice stops.
2. Clears the drawing. The answer's text stays.
3. Closes the panel, or Welcome until you next start Kumochi.

- [Marks on your screen](screen.md#marks-on-your-screen) go at the first press, along with stopping
  their answer if it's still running.
- A drawing you opened again with **Show drawing** is taken down by itself, without stopping an
  answer or closing the panel.
- From another app, Kumochi takes Esc only while you're holding or waiting for an answer to what
  you said, while a reply is spoken, or while a drawing is on screen. During a spoken reply, that
  press stops the reply and leaves marks up.
- If the system won't give Kumochi the key, point at the dock: its card shows **Stop** or **Clear**,
  and so does the tray menu.
- In a name or **How Kumo should help** in Settings, the first Esc puts the saved text back. To
  leave a task's **Rename**, choose **Cancel**.
- Esc doesn't close [an answer shown in the peek](voice.md#when-the-answer-isnt-read-aloud).
