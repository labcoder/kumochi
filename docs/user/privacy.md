# Privacy

Kumochi keeps your data on your computer and sends no analytics or telemetry about you. What leaves
is what you send to the services you set up.

## What stays on your computer

- Your chat, tasks, drawings, logs and downloaded voice models: in `%LOCALAPPDATA%\Kumochi`, which
  **Settings → Privacy → Open folder** shows. Your settings are in `config.toml` in
  `%APPDATA%\Kumochi`. On a Mac, both are in `Kumochi` under Application Support.
- Sign-ins and keys: in Windows Credential Manager (the Keychain on a Mac), never in the settings
  file. Claude Code keeps its sign-in in Kumochi's own Claude Code folder, or for some versions in
  Credential Manager.
- Screenshots, attached images and recorded audio aren't saved with your chat. Claude Code may
  [keep its own copy](accounts.md#pictures-with-claude-code) of a picture for a while.

## What leaves your computer

- **To the model you chose:** your messages and the conversation they're part of, the names and
  **How Kumo should help** text you set, and any [screenshot](screen.md#what-happens-to-a-screenshot)
  or [image](chat.md#attach-images) you send. The provider keeps it under its own terms. With a
  [model on your computer](local-chat.md#what-stays-on-this-computer), it goes to the server at the
  address you chose.
- **To your providers**, to check a sign-in or a saved key, and to list models.
- **To GitHub**, when you connect it and file an issue.
- **Downloads you ask for:** voice models from Hugging Face and GitHub, and local models, which
  Ollama fetches.
- **Link previews:** only when you choose **Load preview** on a link. That contacts the site, may
  follow redirects, and reads only the page's title and description. On a Mac, macOS may also look
  up the site's certificate.

Kumochi uses only the connections you set up in it. It never reads the sign-ins or settings of
other apps.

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
