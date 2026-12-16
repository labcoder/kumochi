# Permissions

Some features need the system's permission first: Input Monitoring for the talk shortcut on the
Mac, and later the microphone and Screen Recording. One machine in shell-core,
`grants.rs`, owns every ask. It is plain state with no I/O, no text and no timers. The pump will
own the one instance and carry out its effects, and a platform backend will do the reads and asks.
Neither the pump nor the backend is wired yet.

## Three facts per permission

| Fact | Question | Owner |
| --- | --- | --- |
| Capability | Can this build use the permission at all? | The feature's own build fact, which decides whether a row exists |
| Access | What does the system say for this process now? | The system, read without prompting; the machine keeps the last answer |
| Consumer | Is the feature switched on and working? | The feature's owner (the keys role, the microphone gate, the screen policy) |

None stands in for another. The machine knows only access. It never says whether a feature may
run, and a row never turns a feature on.

## The machine

`Grants::new` takes the grants this build can use, once each. A row keeps the last accepted read
(`Seen`: `Access` and the `Offer` the backend last saw), whether the last read failed, whether
this launch has used the system's prompt, and a revision. `RowState` is what a view draws, and
its revision rises whenever any of it changes.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Checking: press, at the row's revision
    Checking --> Idle: the read says on (Allowed)
    Checking --> Idle: the page or session went (Invalid)
    Checking --> Launching: the read says off or fails, Ask
    Launching --> Question: asked Prompt
    Launching --> Idle: asked Handed, or refused
    Launching --> Idle: a read says on or the dialog answers first
    Launching --> Settings: asked Settings, Follow and Helper
    Question --> Idle: answered (Allowed or Answered)
    Settings --> Settings: a read says off, a drop, Show, Ask macOS instead
    Settings --> Idle: a read says on (Allowed)
    Checking --> Idle: end
    Launching --> Idle: end
    Question --> Idle: end
    Settings --> Idle: end (Not now, Dismissed, Invalid, Gone, Quit)
```

The rules, each held by a test in `grants/tests.rs`:

- **Only a press asks.** `refresh` reads every row and nothing else.
- **One attempt across all rows.** While one is open, the only presses taken are its own row's
  Show System Settings and Ask macOS instead, once System Settings is open. A press carries the
  revision it was drawn at, and one from an older drawing is dropped.
- **One read in flight per row, accepted by id.** A read wanted meanwhile reads once more when the
  one in flight lands, so a drop, a focus change and a refresh collapse into one more read. A press
  takes a new id, which retires the read before it, and the dialog's answer retires any read
  started before it. A late answer can't overwrite a newer one or finish another attempt.
- **Valid until dispatch.** The pump checks the pressing page and session at the press, and again
  as `Page` when the check read lands. Once `Ask` is out, the handoff stands.
- **Every attempt ends by name.** `Effect::Release` carries the `End`: Allowed, Answered,
  Handed, Refused (with why), Not now, Dismissed, Invalid, Gone or Quit. A read that says off
  never ends a handoff. A gone Settings window is never success: the row is read once more.
- **An early answer counts.** A read that says on, or the dialog's answer, may arrive before the
  backend reports where the ask led. The late report is dropped.
- **The last truth stays.** A failed read keeps the last `Seen` and sets `failed`. A failed
  check still asks.
- **The prompt budget isn't status.** An ask that could prompt uses this launch's prompt as it
  goes out, so no order of reports, endings and reads can lose it. Only a live report that nothing
  prompted gives it back: System Settings opened, or the ask was refused as unopened, unprepared or
  inactive, Ask macOS instead during a handoff included. A report with no ask out, before the ask
  or after its report, does nothing. A `Spent` refusal keeps it used, and no read or refresh gives it back. Once it's used,
  a main press goes out as `How::Settings` and Ask macOS instead is refused.
- **Cancel is state first.** `RowState::open` carries the attempt's `AttemptId` from the press
  on, so Not now can end it while its check is still out. `end` clears the attempt and retires
  its row's read and any read wanted meanwhile, then releases it. A late read for that row and
  every callback for the dead id do nothing, so they can't change the row, read again, ask, show a
  helper or announce. Gone then reads the row afresh.
- **The microphone is never guided to the list.** Its pane has no Add button, so a `List` guide
  becomes `Switch`.

The machine has no timers and no deadlines on the person. Not now is drawn in the row whenever
`RowState::open` is set, helper or not, and ends the attempt by the ticket drawn with it. A press
raises the revision, so the pump compares a check's admission against the revision drawn after the
press.
