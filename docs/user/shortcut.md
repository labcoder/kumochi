# The shortcut

The macOS first-light build doesn’t listen for shortcuts. You can’t change or practice a
shortcut in Settings or Welcome. To type, choose **Open Kumochi** from the menu bar item.

On Windows, the default shortcut is **left Ctrl + left Alt**. Kumochi listens from any app
without taking those keys from it.

- **Press and hold** both keys. After about 300 ms, Kumochi prepares speech input. Wait for
  **Listening** and the dock's accent line before speaking, then release either key to send.
  Speech is transcribed locally and sent once to the model and connection chosen for your
  [input target](tasks.md), like an ordinary chat message. A hold can include a screenshot
  when supported and enabled in [Privacy](settings.md).
  [Speech input](voice.md) must already be installed; the shortcut never downloads a model.
  You also need an [account](accounts.md) that is ready to answer; without one, Kumochi says
  **No account is ready to answer. Open Settings → Accounts to check or connect one.**
  If Kumochi only notices the hold as you release it, nothing was recorded and it says
  **Speech input failed. Try again.** Once the reply starts, Esc no longer cancels speech input.
- **Double tap** both keys, two short presses with their releases less than 300 ms apart. A small
  typing box opens under the dock and takes focus. [Esc](escape.md) hides it after stopping
  work and clearing any drawing. Whatever you typed is kept for next time, and the app you
  were using gets focus back. Input goes to Kumo unless you explicitly [switch tasks](tasks.md).

Pressing any other key while holding the shortcut cancels it, and that key still reaches your
app. AltGr, used for characters like @ or € on many keyboard layouts, never triggers the shortcut.
The right Ctrl and Alt keys don't either.

Locking the screen, Ctrl+Alt+Del, sleep and unplugging the keyboard cancel a press in progress.

In NativeShell on Windows, saving a non-default shortcut turns off the default shortcut. The new
combination is for **Try it here** only; practice doesn't open chat, record audio or take
a screenshot. Choose **Restore default** in Settings → Shortcut to use the default again.
