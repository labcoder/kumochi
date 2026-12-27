# When something goes wrong

Kumochi is two processes: the window you see and a background process that does the work. Quitting
from the tray menu and starting Kumochi again is a safe first step. A window crash loses unsent words.

## Kumochi stops or won't connect

- If the window crashes, the background process reopens it. After four crashes within a minute it
  stops trying; start Kumochi yourself.
- If the background process stops, the window restarts it once. If it stops again within a minute,
  choose **Retry** on the dock's card or in the tray menu.
- **No room in Credential Manager.** Windows limits saved credentials. Open Control Panel →
  Credential Manager → Windows Credentials, remove entries you no longer need, then choose **Retry**.
- **Your history is open in another session or program.** Close it, then choose **Retry**.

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

If Kumochi says your settings file can't be read, repair or delete `config.toml` in
`%APPDATA%\Kumochi`, then restart. Keep a copy first: deleting it loses your settings and Kumochi's
list of downloaded voice models. While it can't be read, **Delete everything** can't keep those
models: check **Also remove downloaded voice models**.

## Report a problem

Open an issue at [github.com/labcoder/kumochi/issues](https://github.com/labcoder/kumochi/issues).
**Issues are public.** Don't include anything private: no chats, screenshots, keys or personal
details.

Say what you did, what happened and what you expected, and add **Settings → About → Version and
build**. A crash record or log from **Settings → Privacy → Open folder**, then `logs`, can help. Read
it before you attach it.
