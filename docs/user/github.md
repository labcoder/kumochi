# GitHub and issues

Ask Kumochi to draft a GitHub issue and it saves it on this computer for you to review. Nothing is
filed until you confirm. Kumochi sends no screenshots or attachments to GitHub.

## Connect

When you install [Kumochi App](https://github.com/apps/kumochi-app) on GitHub, you choose which
repositories it can access. GitHub asks for more permissions than Kumochi uses today. This version
checks your account, lists the repositories where the app is installed and files only issues you
confirm. It also reads recent issues you opened in the selected repository to check for a match
before filing and when you choose **Check again**.

In **Settings → Connections**, choose **Connect**, then **Copy code** and **Open GitHub verification**.
Enter the code and authorize **Kumochi App** in your browser. Kumochi never uses your browser's
sign-in, `gh`, another app's credentials or a pasted token instead.

Pick a **Default repository** for new drafts; **Refresh** reads the list again. The sign-in is
saved only in the system credential store. **Disconnect** removes it; **Sign in again** starts
over if GitHub refuses it.

## Draft and file

ChatGPT and models using your Anthropic API key can draft an issue's title and body for your
approval. On Windows, Claude Code can too. Check your repository list in Connections first:
a draft made before Kumochi knows the account and repository isn't moved to them later.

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
