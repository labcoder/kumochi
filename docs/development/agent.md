# Agent rules

`crates/brain/src/agent/` makes decisions without a store, a clock or a connection.
Chat still uses [the dispatcher](tools.md). No new tool is sent to a model.

## What may be suggested

`ability.rs` lists the short instruction, arguments, effect, evidence and undo for
each tool. A menu selects an ordered subset and the contract for each entry.
The brain supplies the full descriptions and schemas from the existing parsers.
In particular, a Claude Code draft cannot name a repository, and a local model
gets compact drawing only if it qualified and the request can still carry it.
An admitted request may narrow a menu, never widen it.

The short form of `draw` is the **subject**, not scene data. A thinking model
gets that subject and its existing drawing contract. The scene validator and
paint acknowledgement still decide what was drawn.

## One check

The brain keeps one `Slot` per errand, step and view revision. Replace it when
the request or screen changes. The first matching answer spends it, even on
refusal. `check` takes that suggestion, current rights and remembered grants.
There is no input for who suggested it or how confident they were.

- **No:** wrong view, offer or short form, or a missing, extra or unauthorized
  folder identity or reader. All three history tools require a named reader.
- **Ask:** keep the returned question. Drop it on refusal. On approval consume
  it and check again with fresh rights, not a replacement step.
- **Go / Save:** consume the permit once. Save means record the attempt before
  acting. Drafting an issue or creating an empty task saves without asking;
  filing the issue still asks. Keep grants only for that tool, folder and reader.
  Omit revoked grants on the next check. Folder access lets the tool look again.
  Every new list of file changes still asks, even there. Lasting changes,
  sending, paying and permanent deletion never return a reusable grant.

The host owns approval UI, storage, path checks and execution. None is wired to
these rules yet.

## Sums

`sums.rs` translates a complete question into arithmetic for `fend-core`.
Never pass the original text to fend. It gets validated numbers, operators and
listed units only, in a fresh context without rates, randomness or saved names.
The front accepts English number words, mixed fractions, money, percentages,
`sqrt`, `mod`, factorials through 100, single powers through 128 and common
conversions. It stops at 512 UTF-8 bytes, 16 nested groups or percentage bases,
48 operations and 4,096 interrupt checks per evaluation. Failure means no answer.

`1200/12` is arithmetic. Date-like pairs such as `9/11` and `7-11` need
`calculate`. A number alone or “what’s 5 percent?” falls through. A bare
percentage after plus or minus adjusts the running amount; two percentages
add as points. `tip on` and `discount off` give the share; `off` gives the balance.

Keep the fraction until display. Scale its magnitude before rounding to a whole
number: fend’s `round` uses floating point and its decimal-place formatter can
carry past a zero. Show cents for money, normally four places otherwise. Use
the caller's “about” label for rounded values and inexact roots.

`cargo test -p kumochi-brain --test agent` compiles the rules outside the brain's
module tree and exercises them directly. `cargo test -p kumochi-brain --lib agent_parity`
compares ordered names, full descriptions and parameter JSON byte for byte with
real request builds and Claude Code's authorized launch, without connecting.
