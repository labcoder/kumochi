# Accounts

Open **Settings → Connections** to connect ChatGPT, Claude Code or an Anthropic API key. Welcome's
**Connect** step has the same controls, except **Disconnect**. GitHub is connected from Settings
only; see [GitHub connection](github.md).

## ChatGPT

Choose **Continue with ChatGPT** to sign in using your browser. Finish there, then return to the app.
While it waits, **Cancel** stops the attempt and **Open again** replaces it. Once you've finished in
the browser, the sign-in completes even if you press Cancel.

The panel hides when your browser or Claude Code's window comes to the front. Hiding it, pressing Esc
in it or closing the window from **Open as window** doesn't cancel a sign-in you started there: it
ends when you finish it, press **Cancel**, it fails, or it times out. Open Connections again to see it.
In Welcome, **Finish later**, Esc or closing the window cancels a sign-in you started on its Connect
step, and continuing past Connect keeps it running.

The connected account shows its email, when provided, and **Using ChatGPT plan** when plan
use is enabled. If plan use is off, **Enable** asks for permission in your browser. If the
account or workspace can't use its plan here, the row says so.

**Retry** tries the account again after a temporary failure. It never starts a sign-in or signs you out,
and it doesn't send a message again. **Sign in again** means your session ended and needs a new browser
sign-in. If another copy of the app has the account in use, close that copy, then choose **Try again**.
If the background process disconnects, the controls wait until it reconnects and reports the current
state.

If earlier sessions still need to end, new sign-in stays unavailable. Choose **Retry** to end them now.
Kumochi also tries each time it starts, and the row explains when they expire and how ChatGPT's own
settings can help.

### Check a saved sign-in

If the app can't read your saved ChatGPT sign-in, Connections and Welcome's Connect step say why: part
of it wasn't found, its format wasn't recognized, it couldn't be read, or it changed. The app doesn't
use the account while the saved sign-in is unavailable. This doesn't mean it was permanently lost.

Choose **Check again** to reread the saved sign-in on this computer. This check doesn't open a
browser, contact OpenAI, or delete or replace the saved sign-in. After it succeeds, choose **Load
models** if it's shown: that contacts ChatGPT for the models your plan can use. If the
app couldn't verify which saved sign-in to check or it changed, the row doesn't offer the check.
Restarting checks the current sign-in as part of normal startup, which may also run account
maintenance.

While part of the saved sign-in is missing, signing in again won't reconnect ChatGPT, even
if the check isn't available. This happens when Kumochi's files are copied from another
computer. In Settings, choose **Forget saved sign-in** and confirm to remove what's left of it here, then
**Continue with ChatGPT** to connect again. Your tasks and conversations stay, and the account that
signs in next can use them and the permissions you gave before. If another account you've already
connected has an available model, choose it in **Settings → Models** to keep working.

### Disconnect ChatGPT

**Disconnect** asks first, with **Cancel** selected. Confirming stops
account use and removes the saved sign-in from this profile. Kumochi only tries to end the
OpenAI session and delete credentials it can prove belong to the profile. An older profile
may leave credentials in Windows Credential Manager and the OpenAI session open.
Tasks aren't deleted. If plan use wasn't available, disconnecting also removes the app registration;
signing in again registers the app anew. Switching to a different ChatGPT account isn't
supported yet: an ordinary disconnect keeps the registration.

If Credential Manager refuses part of it, the account stays unused and the row says **Sign-out needs
attention**. Choose **Retry** in Settings and confirm to try now; the app also tries at each start. If the
sign-out couldn't be recorded at all, the row explains that restarting before a retry works signs the
account in again. Don't treat that warning as a completed sign-out.

Local cleanup and OpenAI's confirmation are separate. The row labels what's left here **On this
computer**, and a session OpenAI hasn't confirmed as ended **At OpenAI**. You can also disconnect the
app in ChatGPT settings.

Your sign-in is held in the system credential store, never in the settings file. Development
builds use their own account storage, separate from an installed copy.

## Turning off Claude Code

Kumochi looks for an installed Claude Code when it starts. To stop that, add this to
`config.toml` in `%APPDATA%\Kumochi` and restart Kumochi:

```toml
[claude_code]
enabled = false
```

Turning it off doesn't start a sign-out or deletion. If a previous Disconnect is still waiting
to delete Kumochi's Claude Code folder, Kumochi still tries to finish that cleanup at startup.

## Claude Code

Connections shows Claude Code as **Claude plan**. It isn't available on macOS. **Connect…** becomes
available only after an installation is found and signed out. **Look again** retries discovery. An installation Kumochi can't use is shown with its
reason. If Claude Code doesn't start correctly, the question says so; update Claude Code or try
again.

Choose **Connect…** to review the guidance without starting sign-in. Kumochi shows this notice:
your Team or Enterprise organization's server-managed Claude Code settings, and any managed
settings files on this PC, apply to Kumochi's questions too. Kumochi can't see those settings.
Personal plans have no organization-managed settings.

Then choose **Connect Claude Code** to open Claude Code's own window. If it asks how to sign in,
choose **Claude account with subscription**, not the Anthropic Console API option. If your
browser doesn't open, open the link shown in that window yourself, sign in and authorize access.
Copy the code from the page,
paste it into the Claude Code window, and press Enter. This paste-code fallback is the expected
path for now (OSC-244); Kumochi never reads or relays the link or code. During sign-in, Claude
Code runs with your own Windows profile folders so it can open your browser, so it may leave its
own logs or cache there, for example under `%LOCALAPPDATA%`. Disconnect removes only Kumochi's
Claude Code folder.

A Console or API-key sign-in chosen in Claude Code's window also works.

Kumochi points Claude Code's sign-in stores at its own Claude Code folder, and Disconnect removes
that folder. Some Claude Code versions keep a sign-in in Windows Credential Manager instead,
which Disconnect doesn't remove. Disconnect never signs out with Anthropic, and an API key Claude
Code created stays valid in the Console until you delete it there.

Sign-in stops after five minutes. **Cancel** stops it sooner; if a sign-in was already saved,
Cancel does not sign it out. **Disconnect** asks for confirmation and removes
Kumochi's Claude Code folder, with the sign-in kept there. Your other apps' sign-ins are not
changed.

If removing the folder doesn't finish, choose **Disconnect** again to retry it; Kumochi also retries
at startup.

If another Kumochi session is using Claude Code, close that session, then choose **Look again**. If
the row says Claude Code is unavailable, restart Kumochi before trying again.

## Pictures with Claude Code

Kumochi works with any version of Claude Code you have installed, and every Claude Code model it
lists can take pictures. With **Kumo can see what you see** on in **Settings → Privacy**,
releasing a screen hold sends a picture of the display under your pointer with your words to the
Claude Code model you chose. If your version of Claude Code can't take it, that question fails;
update Claude Code or try again.

The picture goes through Claude Code, a local process on your computer. Kumochi passes it on
standard input, not on the command line, and doesn't save it in chat history. Claude Code may keep
a copy in the question's private temporary folder, which Kumochi tries to remove once the process
stops; that cleanup can be delayed or fail. Kumochi can't guarantee what copies Claude Code or its
provider keep.

## Anthropic API key

In Welcome or **Settings → Connections**, type or paste a workspace-scoped API key from
the Anthropic Console. The eye shows only what you entered, never a saved key. Escape
clears your draft. Press Enter or choose **Submit** to check it with Anthropic.
**Kumochi checks the key before saving it.** If Anthropic refuses the new key or the
check can't finish, your previous key stays in place.
Escape or closing Connections cancels a check in progress. Switching to another app
while the panel is open also cancels the check. Once saving starts, closing the panel
won't undo the save.

Kumochi stores the key in Windows Credential Manager or the macOS Keychain and checks it
again at startup. Dots stand for a saved key; **Verified** means it passed the check.
If a saved key fails its check, choose **Check connection** to try again.
“Kumochi can't accept a key right now.” means the app can't reach its background
process or can't protect the key on the way to it. Wait for it to reconnect or restart Kumochi.
Anthropic bills your account for model usage.

Once Anthropic accepts the key, the row says so and the key's models that Kumochi knows how to
use appear in the model picker, under **Chat** in **Settings → Models**. A model Kumochi doesn't know yet isn't listed,
so if Anthropic offers none Kumochi knows, the key still shows as connected and
the picker offers no Anthropic model to choose. A new model is added in a Kumochi update; this
version knows Fable 5.2, Opus 5.6, Sonnet 5.6, Fable 5.1, Opus 5.5, Sonnet 5.5 and Haiku 5.5. A
saved default the key doesn't offer stays your default, and replies that would use it are refused.
Choosing a listed model makes it the default for Kumo and every task without a model of its own,
and their messages go to Anthropic with that key. Screen sharing is on by default. When you
release a screen hold, Kumochi sends a picture of the display under your pointer with your words
to the Anthropic model you chose, if the key's current model list says it accepts pictures.
To stop holds sharing screenshots, turn off **Kumo can see what you see** in **Settings → Privacy**.
If a hold's picture can't be included, Kumochi can still send the words on their own.
A message you type sends your screen only when you include it. If that picture can't be taken,
nothing is sent and your words are kept.
If the reply uses tools, Kumochi sends the picture again in each follow-up round, up to eight
pictured rounds in all. Anthropic bills for the picture each time it's sent.

Fable 5.2, Opus 5.6 and Fable 5.1 work only where Anthropic keeps your prompts and its replies for at
least 30 days. An ordinary Anthropic account already allows that. If your organization or workspace
has zero data retention, those three refuse every message unless Anthropic has exempted you, and
Kumochi says why; the other models on this list don't need it. Anthropic explains this on its
[data retention page](https://platform.claude.com/docs/en/manage-claude/api-and-data-retention).

Kumochi refuses some entries before contacting Anthropic, and the row says why: a Claude subscription
token, an admin key or text
that isn't an Anthropic API key. If Anthropic declines a saved key when it checks it, for example
a key that needs a workspace header, the row says that instead.

One reply makes at most 17 requests to Anthropic, counting its tool rounds, any shortening of a
long conversation and the follow-up work after it. The 17th request can still finish the reply; a
reply that needs another one stops with an error instead. Follow-up work that would go past the
limit, such as naming the task or shortening its history, is skipped. Nothing retries it: a later
reply can run it if that reply leaves room, so until then a task can keep the title taken from
its first words and its history can stay unshortened.

**Disconnect** asks first. Confirming removes the key from Kumochi; it doesn't revoke the key at
Anthropic. Removing the key or replacing it stops a reply that is still using it. Tasks and
their history stay.

## Clear Kumo's chat

**Clear Kumo's chat**, under Settings → Privacy → Your data, deletes every message in Kumo's
chat. Tasks stay, and so does anything you've typed but not sent. It asks first, with Cancel
selected. What you already sent to a model stays with that service. If Kumo is
still busy, nothing is cleared and the row says to try again once that work has finished.
Old copies may stay on this computer until cleanup can run.

## Delete everything

**Delete everything** removes this profile's chats, tasks, saved connections, settings and logs
from this computer. It's in Settings → Privacy → **Your data**: choose **Delete…**. The
confirmation asks first, with Cancel selected. **Also remove downloaded voice models** starts
unchecked, which keeps fully installed voice models. Kumochi restarts into a window that shows
the deletion. You can't use the profile until deletion finishes. Closing that window, Alt+F4
included, quits Kumochi; the deletion continues the next time you open Kumochi. If it can't
finish, the window lists what's still to clear and offers **Try again**.

Stop any answer that's still running first. While one is, nothing is deleted, and Kumochi says so;
stop it, then reopen Kumochi and delete again.

When it's done, Welcome's first step opens with a receipt: "This profile's local data was
deleted." To sign out of a provider yourself, use its portal to review or end your
sessions with that provider. If saved sign-ins that this profile didn't create were left in
Windows Credential Manager or the macOS Keychain, it also says how many
([below](#if-delete-everything-leaves-connections-behind)).

Delete everything doesn't remove what you already sent to a provider, issues filed on GitHub,
files you saved outside Kumochi's folders, or your provider accounts and API keys. It doesn't sign
out with providers or revoke keys; manage those keys with their providers. A Claude Code sign-in
that some versions keep in Credential Manager stays, and so do files Claude Code wrote in your own
folders (see [Claude Code](#claude-code)).

Downloaded voice models can be kept only while the settings file can be read, since it lists
them. If it can't, a request to keep them changes nothing and Kumochi says so; reopen Kumochi and
choose **Also remove downloaded voice models**. If a deletion can't finish because of that, check the same option
beside **Try again**.

## If a profile is too old to erase

A profile made by an older version of Kumochi can't use Delete everything. Every copy of that
profile's folder holds the same records of its saved sign-ins, so Kumochi can't tell this copy's
sign-ins from another copy's. It deletes nothing and says the profile is too old to erase. Uninstalling
can't remove those saved sign-ins either and lists them as left, but it does remove Kumochi's Claude Code
sign-in folder.

To start over, start a fresh profile:

1. If Claude Code is connected, choose its **Disconnect** and wait until it shows as
   not connected. This removes a sign-in kept in the profile's Claude Code folder first; one
   Claude Code kept in Credential Manager stays, and a new profile in the same place may find it.
2. Quit Kumochi.
3. Rename the `Kumochi` folders in `%APPDATA%` and `%LOCALAPPDATA%` where they are, for example
   to `Kumochi old`. Don't move or copy them to another drive or a synced folder.

The next start makes a new profile, which Delete everything can erase. The old profile's other
saved sign-ins stay in Credential Manager, and the new profile's Delete everything reports them
as connections left behind. If you know they're yours, the next section says how to remove them.

## If Delete everything leaves connections behind

Delete everything removes only the sign-ins this profile has a record of. A saved sign-in it has
no record for stays in place, and it reports that connections were left behind. That sign-in may
be one an older version saved, one left from before this profile's data was lost or moved, or
one that belongs to another Kumochi profile on this computer. Kumochi can't tell which,
so it can't tell you whose it is either.

If another saved Kumochi profile on this computer, for example one you renamed to start over, still
has connections you want to keep, leave the entries as they are: Delete everything still finishes
and says how many it left, and nothing of the other profile's is lost. That count covers only
saved connections whose names start with `Kumochi/gen/`; the other names below are never counted.

On macOS, the remaining entries stay in the Keychain. If you can still open the profile that
saved a sign-in, remove it from that profile. If you can't, you can manage the session or key
with the provider.

On Windows, if you know the remaining sign-ins are yours, for example because this is the only Kumochi
profile you've used on this Windows account, you can remove them yourself:

1. Quit Kumochi.
2. Open Control Panel → Credential Manager → Windows Credentials.
3. Under **Generic Credentials**, find entries with exactly one of these name forms:
   - `Kumochi/gen/`, then a kind, 32 letters and digits and a number, such as
     `Kumochi/gen/anthropic/0123456789abcdef0123456789abcdef/0`
   - `Kumochi/host` or `Kumochi/signout`
   - `Kumochi/chatgpt` or `Kumochi/revoke`, alone or followed by more, such as
     `Kumochi/chatgpt/0/3`
   - `anthropic-key.Kumochi` or `anthropic-key-staged.Kumochi`
4. Expand each one and choose **Remove**. Leave every other entry alone.
5. Start Kumochi. If its deletion was still waiting on these sign-ins, it finishes now.
