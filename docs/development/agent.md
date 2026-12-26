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

- **No:** wrong view, offer, short form, folder identity or result reader. An
  absent recipient keeps the result here. Paths are not folder identities.
- **Ask:** keep the returned question. Drop it on refusal. On approval consume
  it and check again with fresh rights, not a replacement step.
- **Go / Save:** consume the permit once. Save means record the attempt before
  acting. Keep only the grant it returns, for that tool, folder and reader.
  Omit revoked grants on the next check. Sending, paying, permanent deletion
  and lasting changes after outside reading never return a reusable grant.

The host owns approval UI, storage, path checks and execution. None is wired to
these rules yet.

## Sums

The exact-command menu takes English number words or digits, parentheses, the
four operations, percentages (`of` and `off`), dollars and cents, £ and €.
It requires a complete expression within 512 UTF-8 bytes and 16 nested groups
or percentage bases. Mixed currencies, zero divisors and malformed input fail.
`BigRational` keeps intermediates exact, even across division. Results that
need more than 18 decimal places stay fractions. No rounding to cents is implied.

`cargo test -p kumochi-brain --test agent` compiles the rules outside the brain's
module tree and exercises them directly. `cargo test -p kumochi-brain --lib agent_parity`
compares ordered names, full descriptions and parameter JSON byte for byte with
real request builds and Claude Code's authorized launch, without connecting.
