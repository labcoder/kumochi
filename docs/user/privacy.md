# Privacy

Kumochi keeps your data on your computer and sends no analytics or telemetry about you. This page
says what stays, what leaves and when it goes online.

## What stays on your computer

- Your chat, tasks, drawings, logs and downloaded voice models: in `%LOCALAPPDATA%\Kumochi`, which
  **Settings → Privacy → Open folder** shows. Your settings are in `config.toml` in
  `%APPDATA%\Kumochi`. On a Mac, both are in `Kumochi` under Application Support.
- Sign-ins and keys: in Windows Credential Manager (the Keychain on a Mac), never in the settings
  file. On Windows, Claude Code keeps its sign-in in Kumochi's Claude Code folder or, for some
  versions, in Credential Manager.
- Screenshots, attached images and recorded audio aren't saved with your chat. On Windows,
  Claude Code may [keep its own copy](accounts.md#pictures-with-claude-code) of an image for a while.
- When a [video card](chat.md) comes into view, Kumochi can ask your computer for a preview.
  For a video you name in Desktop, Documents or Downloads, macOS may ask for access the first
  time, before you press Play. If you decline, the card has no picture.
  Kumochi doesn't save the picture or send it or the video to the model. The path is part of
  your message. **Play video** opens the file in your default player.
- On Windows, Kumochi saves a small file in `ShaderCache` to draw Kumo faster next time. It
  contains no personal data and is removed when you delete everything or uninstall Kumochi.

## What leaves your computer

- **To the model you chose:** your messages and the conversation they're part of, the names and
  **How Kumo should help** text you set, and any [screenshot](screen.md#what-happens-to-a-screenshot)
  or [image](chat.md#attach-images) you send. A question to Claude Code also includes the path to
  the folder where Kumochi runs it, which usually contains your account name on this computer.
  The provider keeps what you send under its own terms. Speech is turned into text on this
  computer first.
- **To your providers:** sign-ins, checks of saved accounts and of API keys you enter or saved, and
  requests for their model lists. A ChatGPT sign-in includes a random ID for this profile.
- **To GitHub:** Kumochi signs in to the account you connect, checks it and refreshes its sign-in.
  It lists where Kumochi App is installed and which repositories you can access through it.
  To look for a match, it reads recently updated issues you opened in the selected repository
  and compares their titles and bodies with the draft on your computer. It sends the draft's
  title and body to GitHub only when you confirm filing.

Kumochi uses only the connections you set up in it. It never reads the sign-ins or settings of
other apps.

## When Kumochi goes online

- **When it starts,** it can check your connected accounts, load their model lists and finish signing
  out earlier sessions. On Windows it also runs an installed Claude Code to check its version and
  sign-in, unless you [turn that off](accounts.md#turning-off-claude-code).
- **Sitting idle,** once it has started and finished what you asked for, Kumochi sends nothing
  but the update check below.
- **Update checks:** Kumochi normally asks its update address, `updates.kumochi.ai`, once a day
  whether there is a newer version, and also when you choose **Check for updates**. It
  downloads a newer version it learns of. The address forwards to a file on GitHub
  (`raw.githubusercontent.com`), and the download comes from GitHub's release servers
  (`github.com` and `release-assets.githubusercontent.com`). The check is the same from every
  copy: it names no version, system, account or install, and nothing about you is sent. The
  download's address names your system, Windows or Mac. Like any website, those hosts see
  your computer's internet address and the time. **Settings → About → Update automatically**
  switches both off. Copies built before automatic updates were turned on, and Dev or Gate
  builds, make no such check.
- **Downloads you ask for:** voice models come from Hugging Face and its download servers, and the
  graphics card voice's libraries from GitHub's release servers. When you press **Download** for a
  [local model](local-chat.md), Ollama gets it from the internet.
- **A model on this computer:** opening **Settings → Models** looks for Ollama here, and Kumochi talks
  to your model server only within this computer. Use a server you trust: it can
  [keep or forward](local-chat.md#what-stays-on-this-computer) what you send it.
- **Link previews:** only when you choose **Load preview** on a link. Kumochi contacts that site, may
  follow redirects to other public addresses, and reads only the page's title and description.
- **To connect by name,** your computer looks the name up. To check a secure connection, your
  system may contact certificate services: Apple's, Microsoft's or one named in the site's
  certificate. They can see your internet address and may learn which certificate your system
  needs, never your sign-ins, messages or files.

Links, sign-in pages, your mail app, your video player and the file window belong to you and your system, and can go
online on their own when you use them.

## Logs and crash records

Logs and crash records stay on your computer, in `logs` under the folder **Open folder** shows.
Kumochi doesn't write your conversations or screenshots to them. If Kumochi notices a crash, it may leave
`shell-panic.txt` or `brain-panic.txt` with the time, versions and where the code failed. Kumochi
sends neither.

## Delete your data

- [One task](tasks.md#delete-a-task), or [Kumo's chat](accounts.md#clear-kumos-chat).
- [Everything](accounts.md#delete-everything) in your profile.
- [Uninstall](README.md#uninstall).

Deleting here doesn't remove what you already sent to a provider, issues you filed, or your
accounts and keys with providers.
