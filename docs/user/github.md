# GitHub and issues

Ask Kumochi to draft a GitHub issue and it saves it on this computer for you to review. Nothing is
filed until you confirm, and no screenshot or attachment is sent.

**Not yet:** an installed copy can't connect to GitHub, so it can't file. **Settings → Connections**
says connecting is unavailable until this build has a registered GitHub App. Kumochi never uses a
browser's sign-in, `gh`, another app's credentials or a pasted token instead.

## Connect

In a build that can connect, choose **Connect** under **Settings → Connections**, then **Copy code**
and **Open GitHub verification**, and authorize Kumochi's App in your browser. Pick a **Default
repository** for new drafts; **Refresh** reads the list again. The sign-in is saved only in the
system credential store. **Disconnect** removes it; **Sign in again** starts over if GitHub refuses
it.

## Draft and file

Drafting works with ChatGPT and Claude Code; Anthropic key models can't yet. Check your repository
list in Connections first: a draft made before Kumochi knows the account and repository isn't moved
to them later.

The saved card shows the title, body, repository and account. **Review to file…** shows exactly
what will be filed, and **File issue** files it. GitHub reads mentions, links and Markdown in it.
**Dismiss** drops a draft without deleting anything on GitHub.

| The card says | What it means |
|---|---|
| **Draft** | Saved on this computer, not filed |
| **Not filed** | This attempt created no issue |
| **Filed** | The issue's number and who confirmed it |
| **Outcome unknown** | An issue may already exist. **Check again** looks for it and never sends it again |

Nothing is retried by itself. If Kumochi says the outcome couldn't be saved, don't file it again.
