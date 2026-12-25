# The shortcut

On Windows, the default shortcut is **left Ctrl + left Alt**. On a Mac it's **left Control + left
Command**, because Control + Option is VoiceOver's modifier: holding it would also start
VoiceOver commands. You can [choose your own](#your-own-shortcut). Kumochi listens from any app
without taking those keys from it.

If you choose Control + Option on a Mac while VoiceOver is running, the Shortcut section says the
two clash and points you to **Restore default**. Kumochi never changes your shortcut by itself.

On a Mac, Kumochi listens only once you allow it: turn Kumochi on in **System
Settings → Privacy & Security → Input Monitoring**, then quit Kumochi and open it again; opening
its window isn't enough. Until you allow it, Kumochi says it needs Input Monitoring, and the
Shortcut section in Settings and Welcome offers **Allow Input Monitoring…** or **Open Settings**.
In the installed Mac app, both open Input Monitoring in System Settings. If Kumochi isn't in
the list, drag the **Drag Kumochi** tile into it or use **+** to add the app. Then turn on the
switch. If macOS can still show its own prompt, the Shortcut row offers **Ask macOS instead**.
If Kumochi couldn't check the grant, the row offers **Open Settings** and **Check again**, which
only rereads it.
**Show System Settings** brings the pane forward again.
**Not now** ends Kumochi's attempt but can't retract a macOS prompt already shown. Input Monitoring lets an app see the keys you press. Kumochi
uses only when the shortcut's keys go down and up, and whether another key was pressed
with them; it keeps nothing you type and sends none of it anywhere. To stop it listening, turn
Kumochi off in Input Monitoring. You can change and practice a shortcut in Settings or Welcome
(below). You can also type by choosing **Open
Kumochi** from the menu bar item.

- **Press and hold** the shortcut's keys. After about 300 ms, Kumochi prepares speech input. Wait
  for **Listening** and the dock's accent line before speaking, then release any of them to send.
  Speech is transcribed locally and sent once to the model and connection chosen for your
  [input target](tasks.md), like an ordinary chat message. A hold can include a screenshot
  when supported and enabled in [Privacy](settings.md).
  [Speech input](voice.md) must already be installed; the shortcut never downloads a model.
  You also need an [account](accounts.md) or a [model on your own computer](local-chat.md) that is
  ready to answer; without one, Kumochi says
  **No account is ready to answer. Open Settings → Connections to check or connect one.**
  If Kumochi only notices the hold as you release it, nothing was recorded and it says
  **Speech input failed. Try again.** Once the reply starts, Esc no longer cancels speech input.
- **Double tap** them, two short presses with their releases less than 300 ms apart. A small
  typing box opens under the dock and takes focus. [Esc](escape.md) hides it after stopping
  work and clearing any drawing. Whatever you typed is kept for next time, and the app you
  were using gets focus back. Input goes to Kumo unless you explicitly [switch tasks](tasks.md).
  In NativeShell, after you [put Kumo on an app](dock.md#put-kumo-on-an-app), the first double tap
  starts a [task linked to that app](tasks.md#a-task-linked-to-an-app) instead.

Pressing any other key while holding the shortcut cancels it, and that key still reaches your
app. AltGr, used for characters like @ or € on many keyboard layouts, never triggers the shortcut.
The keys are sided: right Ctrl doesn't stand in for left Ctrl. On a Mac, the shortcut doesn't start
while a password field or Secure Keyboard Entry is on.

Locking the screen, Ctrl+Alt+Del, sleep and unplugging the keyboard cancel a press in progress.

## Your own shortcut

In NativeShell on Windows and on a Mac, open Settings → Shortcut (Welcome has it too), choose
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
