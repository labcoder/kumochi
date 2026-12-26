# Tasks

Click the dock, then **Tasks…**, to find an earlier conversation. Choose a task to read its
messages without changing where your next message goes. The list loads more tasks as you
scroll, and Older messages loads earlier history.
Page Up and Page Down scroll the focused messages area.

Search matches a phrase in stored message text. Clear the search to return to recent tasks.
When a search has too many matches to list, Tasks says so and asks you to add words to it.
A shortened message is labelled; reading the rest of that one message isn't supported yet.

Kumo is the assistant's conversation, pinned first in the recent list and never deletable. It
uses the assistant's current name. Input starts in Kumo each time you launch Kumochi.
Pressing a task under **Needs you** in the typing panel's Tasks tab opens a reply field; until
the task takes a reply sent from it, holding to talk goes to that task, not Kumo. **Open the
task** under the field, or pressing any other task, opens it in the panel: what you type and say
goes to it until you choose **All tasks** or another tab. **Next** goes to the following task
that needs you. **New task** starts a separate conversation, saved and named from its first
message. Each one keeps its own unsent words, so words you typed to Kumo stay with Kumo.
On a small display, or with large text, a task shows one line of its title and at most two of its last
message until you press it. On the smallest, search and **New task** scroll away with the list.

In a window at least 720 points wide, Tasks shows Needs you, Working and Done side by side, with
Earlier under Done and each column's count on top; **Show sleeping** adds Sleeping as a fourth
column. Pressing any card there opens its task, which brings in a sidebar listing every task by
state, with **Overview** on top to go back. A narrower window shows Tasks as the panel does.

To continue the task you're reading, choose **Switch to this task**. Double-tap the
[shortcut](shortcut.md) to type; the typing panel names the task you're in. **Back to Kumo** returns input to
the assistant's conversation and shows its history. **New task** opens
the typing panel for a separate conversation, created only when you send its first message.
Closing the tasks panel doesn't erase anything or change where input goes. A switch affects
future messages, never a message already sent.

A task starts on Settings › Models › Chat and follows it. Before its first message, its chip
still edits **Models › Chat**, which moves Kumo too. Once it has started, in NativeShell, picking
a model or level on its chip changes only that task, from its next message, and **Use the
default** makes it follow **Models › Chat** again.

If you send again before a new task's first message is acknowledged, the second message stays
in the typing box with a busy notice. Retry once the task is ready to continue it, or choose
**New task** again to start a separate conversation.

Choose **Rename** on the task you're viewing to edit its name inline. Enter sends the edit; invalid
text shows an error beside the field. Task titles must be one line, 1–80 characters after
trimming, with no control characters. The displayed title changes only after the saved title
is read back. A new task starts with the first words of its first message as its title. After
one of its runs finishes, Kumochi may ask the task's model for a short title to replace those
words; if that fails, the first words stay, and a name you set yourself is never replaced.
The title is asked at the lowest effort. When a task gets long, Kumochi also asks the task's
model, at the task's own effort, to summarize its oldest messages; on Claude Code each of these is
one more question on your plan. Renaming Kumo
changes the assistant's name instead: it has the same rules with a 1–24-character limit, and
the displayed name waits for confirmation from the background
process. A name update keeps your draft and doesn't switch tasks or move keyboard focus.

Esc stops work first, clears a drawing next, then cancels an active rename before it can
dismiss the focused panel. Stopping or clearing doesn't cancel the edit; another Esc does.
Switching away hides the panel. It reloads after reconnecting to the background process. If a
new task hadn't been confirmed as stored when that process restarted, input returns to Kumo.

One task works at a time. If a task is working when you send to Kumo or another task, Kumo asks
first: Not now keeps your words, and so does changing them; Send and stop it sends them and stops the task. Holding to talk
while a task works doesn't ask: the peek says "Asking now stops <task> · Esc cancels", and the
task stops only once your words are sent. Esc, or a hold with no words, leaves it working. A
stopped task waits under Needs you; open it to see why it stopped, and choose **Carry on** to
send it "Carry on." as a new message. If another task is working by then, Kumo asks first.

To delete the open task, choose **Delete** and confirm. It stays in the list, marked
Deleting…, until it's removed. If it was your input target, input immediately returns to Kumo;
deleting a task you were only reading doesn't change the target. The copy on disk is removed
when cleanup can run; if it can't yet, it stays on this computer. Settings → Privacy → Your data
says when cleanup is still pending. Kumo keeps a note that a task was deleted. The assistant's own words
in Kumo's conversation stay, including names it used. Kumochi can't remove issues you already filed on GitHub, or what your
model provider keeps under its own terms. If deleting fails, the task stays and you can try
again; input doesn't automatically switch back to it.

Kumo can list, search and read your live tasks. A task can search and read only its own
conversation. Deleting a task removes its quoted source text from later model requests;
the assistant's own earlier words about it stay in the conversation.

The confirmation starts with **Cancel** focused. Enter on Cancel or Escape closes it
without deleting. To confirm with the keyboard, Tab to **Delete**, then press Enter or
Space; clicking Delete also confirms. Holding Enter as the confirmation opens does not
delete the task.

## A task linked to an app

In NativeShell, [put Kumo on an app's window](dock.md#put-kumo-on-an-app), then double-tap the
[shortcut](shortcut.md). **New task** opens with "Linked to" and the app's name over the box.
Holding to talk from that box starts the linked task too.

- **What the link is.** The app's name, such as Notes, and nothing else: not the window's title,
  and nothing from inside the app. It is saved with the task, and sent to the task's model.
- **Before you send,** **Remove link** takes the link off and keeps your words.
- **After you send,** the open task shows the app's name, and the link can't be taken off. Only
  deleting the task removes it.
- **Once for each drop.** The next double tap opens Kumo's chat as usual. So does one after that app
  has closed. Drop him on an app again to link another task.
- **No name, no link.** If Kumochi can't tell the app's name, New task opens without a link. A
  program that runs on a shared runtime, such as Java, can show the runtime's name.
