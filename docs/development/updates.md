# Updates

Kumochi will learn of a newer version from one signed file, the **update answer**, and install it
only when the person restarts or at the next start. This page grows with each part. So far it has
the answer's format, the rule for reading one, and the task that makes and checks one. Nothing in
the app fetches an answer yet, and Kumochi has no update keys yet, so no answer is Kumochi's.

The code is `crates/protocol/src/update.rs` (the format and the rule) and
`xtask/src/update_answer.rs` (the task).

## The answer

One file, the same for every copy. Its first line is an Ed25519 signature in 128 lowercase hex
digits. Everything after the first newline is the body, in JSON:

| Field | What it holds |
|---|---|
| `product` | The edition it is for, by its display name: `Kumochi`, or `Kumochi Gate` in a rehearsal |
| `serial` | A number that goes up with every answer published, also when only the model list changed |
| `version` | The newest release, as [SemVer](https://semver.org): `1.0.0-beta.2` comes before `1.0.0` |
| `notes` | The page that says what changed |
| `files` | For each system (`windows-x86_64`, `macos-aarch64`): the download's `url`, its exact `size` in bytes and its `sha256` in lowercase hex |
| `claude_models` | The exact Claude model IDs reviewed for the requests this version sends |

A later release may add a field and never changes one. Every installed copy keeps reading the same
address, so a reader ignores a field it doesn't know.

The key signs the bytes `kumochi-update-1`, a zero byte, then the body exactly as served. The
prefix keeps a signature over an answer from being valid as anything else.

## Reading one

A copy acts only on an answer that `Answer::open` returned: that one is signed for this edition
and isn't a replay. `Answer` is also the plain document the task writes, so one made any other
way proves nothing. `open` makes no system call and holds no cryptography: the caller brings the
bytes and the Ed25519 check.

```mermaid
flowchart TD
  F[the file] --> S{at most 64 KiB?}
  S -- no --> R1[TooLarge]
  S -- yes --> L{a first line of 128 hex digits?}
  L -- no --> R2[Unsigned]
  L -- yes --> K{did one of the edition's keys sign the prefix and the body?}
  K -- no --> R3[Signature]
  K -- yes --> J{is the body an answer, each system once, each hash 64 hex digits?}
  J -- no --> R4[Malformed]
  J -- yes --> P{for this edition?}
  P -- no --> R5[Product]
  P -- yes --> N{serial at least the highest this profile accepted?}
  N -- no --> R6[Replayed]
  N -- yes --> A[Answer]
```

- **Nothing in the body is read before the signature passes.** A body that isn't JSON at all is
  refused as `Signature` when no key signed it.
- **The keys are the edition's**, in `ProductIdentity::update_keys`: two, so a lost key strands no
  copy, and either one signs. Kumochi's list is empty until its keys exist. Dev and Gate builds
  trust two stand-in keys, the public keys of RFC 8032's first two Ed25519 test vectors. Their
  secret halves are printed in that RFC, so they prove nothing outside a rehearsal.
- **A system is listed once.** A body that lists one twice is `Malformed`, so no two readers can
  differ on which file it names.
- **A lower serial is a replay.** That is what keeps an old file from bringing back a model that
  was withdrawn. The same serial reads again, so it must be the same answer: whoever publishes
  gives a changed answer a higher serial, whichever of the two keys signs it. A reader can't
  tell two answers with one serial apart, so that rule is the publishing step's to keep.
- **`Answer::newer`** gives the download for a copy, and only when the answer's version is higher
  than the running one and lists that copy's system. So an old answer can't take a copy back to
  an older version, even on a profile that has accepted nothing yet. Build metadata (`+…`)
  makes no version higher, as SemVer says: `1.0.0+2` isn't offered to `1.0.0`.
- There is no expiry date. A withheld answer can hide a newer version but can't install anything,
  and an expiry would silence every copy if a signing date were missed.
- 64 KiB is the format's own bound, which the task keeps too, so it isn't a tuning key.

## What a release owes the copies before it

An answer names one version, and every copy below it is offered that version directly: a copy
that missed 1.1 goes straight to 1.2. The answer has no "only from this version on" field, and
one added later would be ignored by the copies already installed. So the rule is the release's:
from the first beta on, a published release opens the profile of every release that can update
to it, betas included, not only the one before it.

The install's own check will be the safety net. Before anything is replaced, the new programs
are started once with `--check`, and they can refuse a profile they don't know. The same check
covers a computer whose system is too old for the new version. A copy that is refused stays as
it is.

## Making and checking one

```console
cargo xtask update-answer make --rehearsal <new-file> <version> <serial> <notes-url>
                               [--models <file>] [<system>=<file>=<url>]...
cargo xtask update-answer check [--rehearsal] <answer> <running-version> [<system>=<file>]...
```

`make` measures each file's size and SHA-256, takes the model IDs from a file with one ID a line,
signs, reads its own answer back and writes it as a new file. It refuses an address that isn't
`https://` with a host, a system listed twice, an answer over 64 KiB and an output that exists. Until the
release keys exist it signs only with `--rehearsal`: for `Kumochi Gate`, with the first stand-in
key.

`check` reads an answer as a fresh profile would: for Kumochi, or for Kumochi Gate with
`--rehearsal`. It prints the version, the serial, the number of models and, for each system,
whether a copy running `<running-version>` would be offered the file. It fails when no key of
that edition signed the answer, and when a file given isn't the one the answer names.

The task is the release's: it is what writes the answer that goes out with a version, and what
the installer check will use to rehearse an update.
