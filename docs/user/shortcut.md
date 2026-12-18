# The shortcut

On Windows, the default shortcut is **left Ctrl + left Alt**. On a Mac it's **left Control + left
Command**, because Control + Option is VoiceOver's modifier: holding it would also start
VoiceOver commands. Kumochi listens from any app without taking those keys from it.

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
uses only when the shortcut's two keys go down and up, and whether another key was pressed
with them; it keeps nothing you type and sends none of it anywhere. To stop it listening, turn
Kumochi off in Input Monitoring. You can change and practice a shortcut in Settings or Welcome
(below). You can also type by choosing **Open
Kumochi** from the menu bar item.

- **Press and hold** both keys. After about 300 ms, Kumochi prepares speech input. Wait for
  **Listening** and the dock's accent line before speaking, then release either key to send.
  Speech is transcribed locally and sent once to the model and connection chosen for your
  [input target](tasks.md), like an ordinary chat message. A hold can include a screenshot
  when supported and enabled in [Privacy](settings.md).
  [Speech input](voice.md) must already be installed; the shortcut never downloads a model.
  You also need an [account](accounts.md) that is ready to answer; without one, Kumochi says
  **No account is ready to answer. Open Settings → Connections to check or connect one.**
  If Kumochi only notices the hold as you release it, nothing was recorded and it says
  **Speech input failed. Try again.** Once the reply starts, Esc no longer cancels speech input.
- **Double tap** both keys, two short presses with their releases less than 300 ms apart. A small
  typing box opens under the dock and takes focus. [Esc](escape.md) hides it after stopping
  work and clearing any drawing. Whatever you typed is kept for next time, and the app you
  were using gets focus back. Input goes to Kumo unless you explicitly [switch tasks](tasks.md).

Pressing any other key while holding the shortcut cancels it, and that key still reaches your
app. AltGr, used for characters like @ or € on many keyboard layouts, never triggers the shortcut.
The right Ctrl and Alt keys don't either. On a Mac, neither do the right Control and Option keys,
and the shortcut doesn't start while a password field or Secure Keyboard Entry is on.

Locking the screen, Ctrl+Alt+Del, sleep and unplugging the keyboard cancel a press in progress.

In NativeShell on Windows and on a Mac, saving a non-default shortcut turns off the default shortcut. The new
combination is for **Try it here** only; practice doesn't open chat, record audio or take
a screenshot. Choose **Restore default** in Settings → Shortcut to use the default again.
