# Quitting and recovery

Kumochi runs as two processes: the window you see and a background process that does the work.

- **Quit Kumochi**, in the tray menu or **Settings → General**, closes both. Closing the panel or the
  window leaves Kumochi running.
- If the window crashes, the background process reopens it, waiting a little longer each time. After four crashes within a minute it stops trying; start Kumochi again yourself.
- **Unsent drafts.** If the window crashes, you lose any unsent drafts and any words waiting for you to press **Restore**.
- If the background process stops, the window restarts it once. If it stops again within a minute, Kumo's card opens at the dock with **Retry**. Press it to start the background process again, or choose **Retry** or **Quit Kumochi** in the tray menu.
- **Credential Manager is full.** Windows keeps a limited number of saved credentials for each
  user. When it's full, Kumochi can't start its background process, and Kumo's card opens at the dock with
  "No room in Credential Manager." Until you choose **Retry**, on the card or in the tray menu, the
  shortcut, hold-to-talk and Chat only show that line again. To make room, open Control Panel → Credential Manager → Windows
  Credentials, remove entries you no longer need, then choose **Retry**.
- **Drawings.** Quit clears what Kumochi has drawn, and so does Esc. If the window or the
  background process crashes instead, the drawings that were on screen come back when it
  reconnects.
- An unrelated second window crash may clear up to four visible overlay drawings to stop a
  crash loop; their history is kept.

## Updating or repairing on Windows

Quit Kumochi, run the new `Kumochi-Setup.exe` and choose the folder Kumochi is already in; Setup
suggests the one you installed last. If you browse and Setup adds `\Kumochi` to it, leave that: Setup
finds the copy there. Your chats, settings and connections stay. If Setup says some files couldn't be
replaced, or Kumochi doesn't open afterwards, run Setup again on the same folder. Don't go back to an
older Setup: an older Kumochi may not open chats a newer one has saved.

## Uninstalling on Windows

To uninstall Kumochi, open **Settings > Apps > Installed apps** in Windows, find Kumochi and choose
**Uninstall**. If you removed Kumochi from the Start menu, an update won't put it back.

## Crash records

Kumochi can save a crash record only when it notices the failure itself. Not every crash
leaves one. Kumochi sends nothing. To see the files, choose **Settings → Privacy → Open folder**,
then open **logs**. The window and the background process each keep at most one record
(`shell-panic.txt` and `brain-panic.txt`). It lists the time, versions, which program stopped
and where it failed in the code, not your conversations or screenshots. **Delete everything**
removes both records.

If you see **Kumochi stopped unexpectedly** in Chat, you can ignore it or choose **Dismiss**.
The notice won't return for the same record. **Report a problem** takes you to **Settings →
About**. Choose **Report a problem** there to open a draft in your mail app. Nothing is
attached automatically.
