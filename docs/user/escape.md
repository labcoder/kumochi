# Esc

Desktop annotations are taken at the first press, except by an Esc from another app that stops a
spoken reply (see below). If their answer is still running, that
press also stops it. A press that cancels held input belongs to that hold and does not clear
an unrelated ordinary drawing. Annotation expiry after 60 seconds does not apply to contained
drawings.

While a drawing from history is coming or shown again (**Show drawing**), Esc
takes it down and does nothing else: it doesn't stop an answer, clear a drawing or close the
panel. Two presses are not the drawing's, and it stays. While your spoken question waits for its
answer, Esc cancels the question first. While a spoken reply plays, an Esc from another app stops
that speech, as below. A drawing that couldn't be shown takes no press, and the
window's Stop or Clear for Esc stays away while such a drawing would take the press; use its
row's **Cancel** or **Hide drawing**.

Otherwise, Esc does one thing at a time, in this order:

1. If held speech is preparing, recording, transcribing or waiting for its reply to start, it
   cancels that input first.
   Otherwise, if Kumochi is working or speaking, it stops at once. Everything of the answer it had
   received shows and stays, including text Kumo hadn't said yet. That
   includes a message you just sent that it hasn't started answering: its answer never shows.
   If the answer is already fully written and Kumo is only reading it aloud, just the voice stops:
   a drawing that was following it finishes at its own pace, and another Esc stops the drawing too.
   With no drawing left to finish, that Esc does the next thing below.
2. Otherwise, if a drawing is on screen, it clears. The answer's text stays. That includes
   drawings still coming back after a reconnect: they don't come back.
3. Otherwise, it closes the panel, or [Welcome](onboarding.md) until you next start Kumochi.

In a Settings name or **How Kumo should help** you're editing, Esc first puts the saved text back, and
the next one follows the order above. To leave a task's **Rename**, choose **Cancel**. In a text
field, only Esc on its own does any of this: Shift+Esc does nothing in Kumochi.

Esc doesn't close [an answer shown in the peek](voice.md#when-the-answer-isnt-read-aloud): it
closes by itself, and Esc stays with your app.

Switching to another window also hides the panel and keeps your draft, without bringing the previous
app back. Esc returns focus to the previous app only if the panel still has it.

From letting go of the talk keys until the answer begins, Esc cancels your question from any app.
Kumochi takes Esc from other apps while held speech is active or while a drawing is on screen,
including steps shown while Chat is open. It also takes Esc while a spoken reply is playing, and
that press stops the speech, with the rest of the answer if it's still being written, leaving
annotations in place. Cancelling held speech consumes that press without also closing the
panel. With a few [shortcuts of your own](shortcut.md#your-own-shortcut), the app in front gets
that press too.
If the system won't give Kumochi the Esc key while your question waits or a drawing is on screen,
hover over the dock: its card shows **Stop** or **Clear** in place of its second line, and so does
the tray menu. For a waiting question, **Stop** also takes the place of the line that says asking now
stops another task.
