# Onboarding

## NativeShell

Welcome starts with **Language** (English), then Kumo's greeting and **Your name**. Both
names are optional; press Enter or leave the field to save an edit. **Connect** lets you
sign in with ChatGPT or Claude Code, or continue without one; a sign-in you start there keeps
running when you continue; **Finish later** cancels it only while the page is still **Connect**.
On Mac, **Permissions** shows whether Input Monitoring is allowed so the talk shortcut can
work while you're in another app. You can **Continue** without allowing it and come back to
the grant in Settings. On Windows, microphone privacy stays on **Voice**.
**Voice** lets you choose how
you talk with Kumo: **Use voice**, the microphone, **Speak answers aloud**, a sample (once
spoken replies are installed) and when to free memory. Press **Check microphone** to see Kumo's
light follow your voice; nothing is recorded or sent, and leaving the page, **Stop** or playing
the sample ends it. Leaving the page stops the sample. Voice
models are installed or removed in [Settings](settings.md), not here. **Shortcut** explains
screen sharing and lets you set or try the [shortcut](shortcut.md) where it’s supported.
On **Ready**, **Take a short tour** shows three tips about the dock on the page; press it again
to hide them. Choose **Finish** when you're done, with or without the tour. Kumo then leaves the
window for the dock, and the dock's card opens for a few seconds so you can see where he lives.
The card can't open over a full-screen app.

Use **Back** to revisit a step. **Finish later**, Esc or closing the window saves a valid edit
and hides Welcome without finishing onboarding. Once Finish has been accepted, closing the
window or Esc only skips the rest of Kumo's leave. The next launch resumes at the first
incomplete step. Profiles that already completed onboarding skip Welcome.

## Original shell

The first time you start Kumochi, a window opens under the dock.

1. **Hi, I'm Kumo.** The assistant's name is in a box you can edit, with Kumo under it. Change it
   if you like, then press Enter or **Continue**.
2. **What should Kumo call you?** This is optional. Leave it blank to skip it. Your name is sent to
   the model you chat with, so the assistant can use it.
3. **Connect an account for Kumo.** Use the sign-in button beside ChatGPT or Claude Code.
   Scroll for more details when needed. You can also connect either later in
   [Settings → Accounts](accounts.md). The bottom button reads **Not now** until one is ready,
   then **Continue**; either goes on to the last step. A sign-in
   still waiting for your browser carries on after that, and closing the window later doesn't
   cancel it.
4. **Double-tap left Ctrl + left Alt to chat with Kumo.** Two quick presses of both keys finish
   onboarding and open the typing box under the dock. **Finish** finishes it too and opens the
   peek instead.

Both names can change later in [Settings](settings.md), and they follow the same rules there.

**Advanced tuning.** To change a built-in limit in `config.toml`, see [Tuning](tuning.md).

**Finish later**, Esc or closing the window hides onboarding until you next start Kumochi, which
opens it at the first step you haven't finished. Signing in or chatting after choosing
**Finish later** doesn't finish onboarding. A valid name you were editing is saved first;
one that can't be saved is dropped. Esc while editing a name restores the saved one instead
of closing onboarding.
A ChatGPT or Claude Code sign-in you started at the account step that hasn't finished is cancelled;
for Claude Code, Kumochi ends the sign-in running in Claude Code's window.

While the window shows, the taskbar button and the dock bring it to the front, and the shortcut
does nothing until the last step. If the background process disconnects, the window stays on its
step and waits.

To see onboarding again from the start, set `onboarded = false` and delete any `onboarding_from`
line in `config.toml`, in the `Kumochi` folder under `%APPDATA%`, then restart Kumochi.
