# Tasks

A task is a separate conversation, kept apart from your chat with Kumo. Open the **Tasks** tab to
find one: they're grouped as **Needs you**, **Working**, **Done** and **Earlier**, and **Show
sleeping** adds the sleeping ones. **Search** matches a phrase in stored messages. In a wide window
the groups sit side by side.

- **New task** starts one, named from its first message. Kumochi may later ask the task's model for
  a shorter title; **Rename** sets your own, which is never replaced. With Claude Code, a task
  keeps its first-message title unless you rename it or later use a model on another connection
  that can title it.
- Open a task and what you type and say goes to it, until you choose **All tasks** or another tab.
  Under **Needs you**, you can reply without opening it. **Next** goes to the next one that needs you.
- Ask Kumo to take you to a task, or to start one and go there, and your next message goes to it. If
  Kumochi is closed it stays closed, and your next message still goes to the task. Kumo leaves you
  where you are if you've since sent something else, changed tabs or pressed Esc.
- Each keeps its own unsent words.
- A task starts on the **Chat** model in Settings → Models. Once started, the model chip changes
  only that task.
- When a long chat or task fills its history window on ChatGPT or an Anthropic API key,
  Kumochi asks the model after an answer to summarize older messages; with an API key, you pay
  for that request.
  When you use Claude Code, Kumochi doesn’t ask it to summarize older messages in the background.
  A long chat or task may stop sending older messages to the model, but they stay in your history.
  If a saved summary needs to be shortened to fit, that can take an extra question while Kumochi
  answers.

## One works at a time

One task works at a time. If a task is working when you send to Kumo or another task, Kumo asks
first: Not now keeps your words, and so does changing them; Send and stop it sends them and stops the task. Holding to talk
while a task works doesn't ask: the peek says "Asking now stops <task> · Esc cancels", and the
task stops only once your words are sent. Esc, or a hold with no words, leaves it working. A
stopped task waits under Needs you; open it to see why it stopped, and choose **Carry on** to
send it "Carry on." as a new message. If another task is working by then, Kumo asks first.

## Delete a task

Choose **Delete…** on the open task and confirm. It's marked **Deleting…** until it's gone. Old
copies may stay on this computer until cleanup can run; **Settings → Privacy → Your data** says when
some are waiting. Kumo keeps a note that a task was deleted, and what he already said about it stays
in his conversation. Issues you filed on GitHub and what your provider keeps aren't removed. Kumo's
own chat can't be deleted this way; see [Clear Kumo's chat](accounts.md#clear-kumos-chat).

Kumo can list, search and read your tasks. A task can read only its own conversation.
