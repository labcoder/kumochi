# Esc

Desktop annotations are taken at the first press, except by an Esc from another app that stops a
spoken reply (see below). If their answer is still running, that
press also stops it. A press that cancels held input belongs to that hold and does not clear
an unrelated ordinary drawing. Annotation expiry after 60 seconds does not apply to contained
drawings.

In NativeShell, while a drawing from history is coming or shown again (**Show drawing**), Esc
takes it down and does nothing else: it doesn't stop an answer, clear a drawing or close the
panel. One press is not the drawing's: an Esc from another app while a spoken reply plays stops
that speech, as below, and the drawing stays. One that couldn't be shown takes no press, and the
window's Stop or Clear for Esc stays away while such a drawing would take the press; use its
row's **Cancel** or **Hide drawing**.

In NativeShell, while you're [carrying Kumo](dock.md#put-kumo-on-an-app), Esc only ends that: he goes
back to where you took him from. It also cancels a hold to talk that is under way.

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
3. Otherwise, it cancels an active inline rename, Settings field edit or
   [onboarding](onboarding.md) name edit, without saving. Stopping work or clearing a drawing
   leaves the edit intact.
4. Otherwise, it closes the focused typing box, Tasks or Settings panel, or the onboarding
   window until you next start Kumochi. After cancelling an edit, another Esc closes the panel.

Esc doesn't close [an answer shown in the peek](voice.md#when-the-answer-isnt-read-aloud): it
closes by itself, and Esc stays with your app.

Switching to another window also hides the typing box and keeps your draft, without bringing
the previous app back. Esc and the box's close request still return focus to the previous app
only if the box still has it.

Kumochi takes Esc from other apps while held speech is active or while a drawing is on screen,
including steps shown in the open typing box. It also takes Esc while a spoken reply is playing, and
that press stops the speech, with the rest of the answer if it's still being written, leaving
annotations in place. Cancelling held speech consumes that press without also dismissing the
typing box. With a few [shortcuts of your own](shortcut.md#your-own-shortcut), the app in front gets
that press too.
If Windows won't give Kumochi the Esc key when it needs it, the dock's panel opens and stays open
with a Stop button that does the same thing. The typing panel shows Stop too while it's open. If
no panel opens, hover over the dock: while a drawing is on screen, its card shows Stop or Clear in
place of its second line.
