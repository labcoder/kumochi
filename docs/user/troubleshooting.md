# When something goes wrong

Kumochi has two main parts: the window you see and a background process that does the work. It may
also run helper processes. Quitting from the tray menu and starting Kumochi again is a safe first
step. A window crash loses unsent words.

## Kumochi stops or won't connect

- On Windows, if the window crashes, the background process reopens it. After four crashes
  within a minute it stops trying; start Kumochi yourself.
- On a Mac, open Kumochi again after a window crash. Your saved chats and settings are still there.
- If the background process stops, the window restarts it once. If it stops again within a minute,
  choose **Retry** on the dock's card or in the tray menu.
- After a crash, Chat may say **Kumochi stopped unexpectedly.** once. **Report a problem** takes you to
  [the button in About](#report-a-problem). You can also choose **Dismiss** or ignore it.
- **No room in Credential Manager.** Windows limits saved credentials. Open Control Panel →
  Credential Manager → Windows Credentials, remove entries you no longer need, then choose **Retry**.
- **Your history is open in another session or program.** Close it, then choose **Retry**.
- **Check the permissions of** a folder, or **Kumochi can't use a linked folder.** On Windows,
  Kumochi stops when other accounts on the computer could change its data folder or a folder
  above it, or when one of them is a link. The card names that folder: fix it, then choose
  **Retry**. If it's the data folder itself, a message names it before Kumochi opens: fix it,
  then start Kumochi again.

For Setup and uninstall problems, see [update or repair](README.md#update-or-repair) and
[uninstall](README.md#uninstall).

## The shortcut does nothing

Check **Settings → Shortcut**. If a shortcut of yours can't be used, Kumochi falls back to the
default and says so. On a Mac, allow [Input Monitoring](shortcut.md#on-a-mac). You can always type:
choose **Open Kumochi** from the tray menu.

## No answer

- A line under a failed message usually says why and offers **Try again**, **Ask again**, **Sign in
  again**, **Open Connections** or **Pick another model**.
- **I need a model to think with**, or **No account is ready to answer:** set up a
  [connection](accounts.md) or a [local model](local-chat.md).
- A local model that isn't answering: [local models](local-chat.md#if-it-doesnt-answer).

## Settings won't save

If Kumochi says your settings file can't be read, quit it, then repair or delete
[`config.toml`](tuning.md#how-to-change-a-limit) and reopen Kumochi. Keep a copy first: deleting it
loses your settings and Kumochi's list of downloaded voice models. While it can't be read,
**Delete everything** can't keep those
models: check **Also remove downloaded voice models**.

## Report a problem

Choose **Settings → About → Report a problem**. It opens a draft to support@kumochi.ai in your mail
app, with your Kumochi build, system version and the architecture Kumochi was built for. Say what
happened and what you expected, then send it yourself. If no mail app opens, choose **Copy address**
and **Copy details** and paste them into a new message.

Kumochi sends nothing, but your mail app may save or sync the draft before you send it. Nothing is
attached. A crash record or log can help: choose **Open folder**, then `logs`, and read the file
before you attach it.

You can also open an issue at
[github.com/labcoder/kumochi/issues](https://github.com/labcoder/kumochi/issues), with **Settings →
About → Version and build**. **Issues are public.** Don't include anything private: no chats,
screenshots, keys or personal details.
