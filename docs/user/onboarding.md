# Welcome

The first time you start Kumochi, Welcome opens in its own window.

It starts with **Language** (English), then Kumo's greeting and **Your name**. Both
names are optional; press Enter or leave the field to save an edit. **Connect** lets you
sign in with ChatGPT or Claude Code, or continue without one; a sign-in you start there keeps
running when you continue; **Finish later** cancels it only while the page is still **Connect**.
On Mac, **Permissions** shows whether Input Monitoring is allowed so the talk shortcut can
work while you're in another app, and whether Screen Recording is allowed so a hold or a message
can include a screenshot. You can **Continue** without allowing either and come back to
them in Settings. On Windows, microphone privacy stays on **Voice**.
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

**Advanced tuning.** To change a built-in limit in `config.toml`, see [Tuning](tuning.md).

To see Welcome again from the start, set `onboarded = false` and delete any `onboarding_from`
line in `config.toml`, in the `Kumochi` folder under `%APPDATA%`, then restart Kumochi.
