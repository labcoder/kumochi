# Using Kumochi

Kumochi is a desktop assistant. Its character, Kumo, waits in a short line at the edge of your
screen: double-tap a shortcut and type to him. He answers with your ChatGPT plan, with an Anthropic
API key, or with a model on your own computer. On Windows, you can also connect Claude Code.

## Install on Windows

Look for `Kumochi-Setup.exe` in [GitHub Releases](https://github.com/labcoder/kumochi/releases).
If no download is listed, you can [build it from source](../../CONTRIBUTING.md#checks-and-ci).

1. Run `Kumochi-Setup.exe`. It isn't signed yet. It installs for your Windows account, without
   administrator rights, under `%LOCALAPPDATA%\Programs` unless you choose another folder.
2. Setup adds Kumochi to the Start menu and to Windows' Installed apps.
3. Leave **Open Kumochi** ticked and choose **Finish**. A new install also opens when Windows
   starts; you can turn that off with **Open when Windows starts** in Settings → General.

To get answers, Kumochi needs a [connection](accounts.md) or a
[model on your own computer](local-chat.md).

## The first time

The first time you start Kumochi, Welcome opens in its own window.

It starts with **Language**, which says whether Kumochi is in English or
[Spanish](settings.md#general), then Kumo's greeting and **Your name**. Both
names are optional; press Enter or leave the field to save an edit. **Connect** lets you
sign in with ChatGPT, connect Claude Code on Windows, add an Anthropic API key, or continue without
one. A sign-in you start there keeps running when you continue; **Finish later** cancels it only
while the page is still **Connect**.
On Mac, **Permissions** shows whether the microphone, Input Monitoring and Screen Recording are
allowed: Input Monitoring so the talk shortcut can work while you're in another app, Screen
Recording so a hold or a message can include a screenshot. You can **Continue** without allowing
them and come back to them in Settings. On Windows, microphone privacy stays on **Voice**.
**Voice** lets you choose how
you talk with Kumo: **Use voice**, the microphone, **Speak answers aloud**, a sample (once
spoken replies are installed) and when to free memory. Press **Check microphone** to see Kumo's
light follow your voice; nothing is recorded or sent, and leaving the page, **Stop** or playing
the sample ends it. Leaving the page stops the sample. Voice
models are installed or removed, and the voice language chosen, in [Settings](settings.md), not here. **Shortcut** explains
screen sharing and lets you set or try the [shortcut](shortcut.md) where it’s supported.
**Ready** says so if Kumo still needs a model. There, **Take a short tour** shows three tips about
the dock on the page; press it again to hide them. Choose **Finish** when you're done, with or
without the tour. Kumo then leaves the window for the dock, and the dock's card opens for a few
seconds so you can see where he lives.
The card can't open over a full-screen app.

Use **Back** to revisit a step. **Finish later** or closing the window saves a valid edit
and hides Welcome without finishing onboarding. Esc hides it too, but in a name field it first
cancels an edit you haven't saved. After you choose **Finish**, closing the window or pressing Esc
only skips the rest of Kumo's goodbye. Next time, Welcome resumes at the first step you haven't
done, and once you've finished it doesn't open again.

To bring Kumochi back, open it again from Start on Windows or Finder on a Mac.

To see Welcome again from the start, quit Kumochi, set `onboarded = false` and delete any
`onboarding_from` line in [`config.toml`](tuning.md#how-to-change-a-limit), then reopen Kumochi.

## Update or repair

Quit Kumochi, run the new `Kumochi-Setup.exe` and choose the folder Kumochi is already in; Setup
suggests the one you installed last. If you browse and Setup adds `\Kumochi` to it, leave that: Setup
finds the copy there. Your chats, settings and connections stay. If Setup says some files couldn't be
replaced, or Kumochi doesn't open afterwards, run Setup again on the same folder. Don't go back to an
older Setup: an older Kumochi may not open chats a newer one has saved. When Setup is done it opens
Kumochi, unless you untick **Open Kumochi**.

If Setup says Kumochi is open, quit it from its tray icon and run Setup again. If the disk is full,
free some space and run Setup again.

## Uninstall

Open **Settings > Apps > Installed apps** in Windows, find Kumochi and choose **Uninstall**.

- The connections saved on this computer always go: your keys, your sign-ins and Kumochi's Claude
  Code sign-in folder. A sign-in that some Claude Code versions keep in Windows Credential Manager
  stays (see [Claude Code](accounts.md#claude-code)). Your sessions with the providers don't end
  and your keys aren't revoked; do that with each provider.
- Your settings, chats, tasks, drawings, logs and voice models stay, so a later install finds them.
  To delete them too, tick **Also delete my settings, chats, tasks, logs and voice models**. That
  can't be undone.

If something gets in the way:

- If Kumochi is open, quit it from its tray icon, then choose **Retry**.
- If something can't be removed, the uninstaller lists it. **Retry** tries again, **Ignore** removes
  the app and leaves those things, and **Abort** keeps the app. While a connection is left, your
  chats and settings aren't deleted.
- If an uninstall with the box ticked stops partway, uninstall again and tick it again. Once
  deleting your chats and settings has begun, Kumochi finishes it the next time it opens, also after
  a new install.
- If Kumochi has left Installed apps but the uninstaller stopped, run `Uninstall.exe` in Kumochi's
  folder. If that's gone too, run Setup again on the same folder, then uninstall.
- Two copies on one Windows account share chats, settings and connections, so uninstalling either
  one removes the connections of both.
- If it says sign-ins it has no record of are left, see
  [what to do about them](accounts.md#if-delete-everything-leaves-connections-behind). A profile
  that's [too old to erase](accounts.md#if-a-profile-is-too-old-to-erase) keeps its connections.

## On a Mac

Kumochi requires macOS 14 or later on Apple silicon.

Look for `Kumochi-arm64.dmg` in [GitHub Releases](https://github.com/labcoder/kumochi/releases).
Open the disk image, drag Kumochi to Applications, then open it from Applications. If no download
is listed, a build you make yourself runs only when [signed for your Mac](../development/mac-dev-bundle.md).

Where these pages differ on a Mac:

- Kumochi's menu is on its menu bar icon.
- The shortcut is left Control + left Command, and Kumochi hears it only once you allow
  [Input Monitoring](shortcut.md#on-a-mac).
- Sign-ins and keys are saved in the Keychain.
- To hold to talk, allow the microphone and [set up speech input](voice.md#install-the-voices).
- A build you make yourself hears you, and speaks Spanish, French and Portuguese, only when it's
  made with the [speech libraries](../development/mac-dev-bundle.md#speech-libraries-and-the-speech-leaf-check).
- Not yet: Claude Code.

### Remove Kumochi from a Mac

Moving the app to the Trash alone leaves your connections and data on the Mac.
If Kumochi opens at login, turn it off under **Login Items** in System Settings.
Then choose one of these:

- **Keep my chats and settings.** In **Settings → Connections**, choose **Disconnect** for each
  account and key. Wait for each to finish and retry any failed cleanup. For a local model
  server, choose **Remove** in **Settings → Models → On this computer**.
  ChatGPT can keep an app registration without a sign-in. If the Keychain won't remove a
  sign-in or key, Kumochi stops using it and tries again the next time it opens;
  **Delete everything** checks that it's gone.
- **Remove everything.** Stop any answer in progress. In **Settings → Privacy → Delete everything**,
  choose **Delete…**, tick **Also remove downloaded voice models** and confirm. Wait for Welcome
  to say “This profile’s local data was deleted.” Check for a notice about
  [sign-ins left behind](accounts.md#if-delete-everything-leaves-connections-behind).
  If deletion stops, choose **Try again** before removing the app.

Quit Kumochi from its menu bar icon, then move **Kumochi.app** to the Trash in Finder.
After Delete everything, `Kumochi` (a fresh profile), `Kumochi Host Anchor` (a random identifier)
and lock files can remain in `~/Library/Application Support`, and macOS can keep the picture
helper's `~/Library/Containers/ai.kumochi.picture` folder; Kumochi doesn't save sign-ins, chats
or pictures in the anchor or the helper folder.

## The guide

- [Connections](accounts.md): ChatGPT, Claude Code, an Anthropic API key, deleting your data
- [A model on your computer](local-chat.md)
- [The shortcut and the dock](shortcut.md), with what Esc does
- [Chat](chat.md) and attaching images
- [Voice](voice.md): holding to talk and spoken answers
- [Your screen](screen.md): screenshots and what happens to them
- [Drawings](drawing.md)
- [Tasks](tasks.md)
- [GitHub and issues](github.md)
- [Settings](settings.md), and [tuning](tuning.md) its built-in limits
- [Privacy](privacy.md)
- [What you can do with Kumochi](../../LICENSING.md): what's free, and what needs a commercial license
- [When something goes wrong](troubleshooting.md), and where to report a problem
