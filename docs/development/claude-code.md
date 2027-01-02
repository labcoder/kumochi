# Claude Code

Kumochi runs Claude Code through its installed `claude.exe`, headless, with `stream-json` on
stdin and stdout. Kumochi's own tools reach it as an MCP server named in `--mcp-config`. That
server is a mode of the brain's own executable, the bridge.

The lane and supervisor own queueing, deadlines, admission and teardown order. They use
`platform::process` for the contained child, stdio and explicit environment, and the platform's
protected-folder and peer-checked pipe adapters for each launch. Startup selects the native host
before it can run any of that work.

The macOS adapter can verify an install and start a pinned image through a
[one-shot group guard](processes.md#containment-tiers). `MAC_CLAUDE` in
`platform/runtime_admission.rs` keeps **both** parent-bound attachment and bridge entry off,
even with Claude Code enabled in config. Only tests start a stand-in. The Mac's launch
environment, its sign-in through the guard and the removal of the keychain entries a sign-in
makes are written and stay behind that switch. The real host still needs a trial from a signed
build.
Unlike a Windows job, the guard cannot reach children that leave the group.

## The bridge

Native bridge connections require a private local transport and checks on both processes.
On Windows the client distinguishes native I/O errors from a server image mismatch, and the
listener holds a handle to the checked client through the session. On macOS the client reports
connection errors as I/O errors but treats any failed peer check as `NotOurBrain`. In-memory
tests exercise the same framing without standing in for those native checks.

`kumochid --mcp-bridge <launch>` is a stdio MCP server. Claude Code starts it, and it connects
back to the brain on Windows at `\\.\pipe\<prefix>-<session>-claude-bridge-<launch>`, where `<launch>` is 32
lowercase hex digits drawn for that launch. The bridge decides nothing about tools: it checks each
JSON-RPC line's envelope and id, relays requests, and writes the brain's answers back under the
original id. It logs no message body.

```mermaid
sequenceDiagram
    participant C as claude.exe
    participant B as kumochid --mcp-bridge
    participant K as kumochid (brain)
    B->>K: connect, check the pipe's server is kumochid
    K-->>B: Hello { remaining_ms }
    C->>B: {"id":7,"method":"tools/call",...}
    B->>K: Request { key "m:n:7", method, params in chunks }
    K-->>B: Reply { key, body in chunks, error? }
    B->>C: {"jsonrpc":"2.0","id":7,"result":body}
```

- **Squatting fails closed.** Right after connecting, the bridge asks for the pipe's server process
  (`GetNamedPipeServerProcessId`) and requires its image to be the bridge's own executable.
  Otherwise it sends nothing and exits 1.
- **Lines.** A stdin line holds at most 512 KiB. A longer one gets `-32600` with a null id, and the
  rest of it is discarded up to the next newline. Batches, a missing or wrong `jsonrpc`, and an id
  that is null, an object, a float, past `i64`, or a string over 29 bytes are `-32600`, and so
  is a request whose `params` are present but neither an object nor an array; an unknown method
  is `-32601`; bad JSON is `-32700`. A notification is never answered, whatever its params.
- **Ids** go back by value: a number as itself, a string re-escaped from its decoded value. On the
  pipe a call is keyed `m:n:<number>` or `m:s:<hex of the string's bytes>`, so the two never
  collide.
- **Methods.** `ping` is answered locally. `initialize`, `tools/list` and `tools/call` go to the
  brain. `notifications/initialized` is forwarded; other notifications are dropped.
- **One call at a time.** A second request while one is in flight gets `-32600`. A call Claude
  Code cancelled keeps the bridge busy until the brain answers it or the launch ends.
- **Chunks.** Both directions travel in chunks under the data pipe's frame cap. A reply over 3 MiB
  becomes `-32603` for its call. The brain's side (C4b) reassembles a request up to 512 KiB.
- **Bodies.** The brain sends a result or error body, which must be valid JSON; the bridge splices
  it into the envelope unparsed.
- **Hello first.** The brain must send `Hello` within 5 seconds of the connect, before anything
  else; otherwise the bridge exits 1 without forwarding a line.
- **Ending.** stdin's end, or the pipe's, ends the bridge with exit 0, without reconnecting. When
  the deadline in `Hello` passes, the call in flight gets `-32603` and the bridge exits 1. Every
  wait counts against that deadline, pipe writes included: a brain that stops reading can't hold
  the bridge past it, and a write it cut short ends the connection rather than being retried.
- **stdin's end wins over waiting.** The stdin thread raises a flag the moment a read sees EOF,
  before it queues its last lines, and the `Hello` wait, every pipe write and every wait for
  stdout space end on it. Lines still queued then are dropped: nobody is left to read their
  replies. The exit is 0, or 1 when stdout can't take its last lines within the flush wait. The
  guarantee covers only an end the reader has seen: a reader blocked on a full line queue (16
  lines behind a stalled write) can't read the EOF, and the deadline ends that case.
- **Stdout is bounded.** At most four lines wait for stdout. When a reader stops reading, the
  relay waits instead of queueing, and at the end the bridge gives stdout one second to take its
  last lines before it exits 1.
- **Debug prints no content.** Lines, params, bodies, ids and call keys format as their kind and
  length only.
- **Logging never stops it.** If its log file can't open, the bridge runs anyway, with the panic
  hook installed.
- **Threads.** stdin and stdout run on their own threads. The pipe runs on a current-thread tokio
  runtime, because synchronous Windows pipe I/O serializes reads and writes on one file object.

## The listener

The brain's end of a launch's pipe (`bridge::listener`). C5a creates it for each launch, before it
writes `mcp.json`, under a fresh `LaunchId`; it's never recreated for the same launch.

- **One instance, one client.** The pipe is owner-only, refuses remote clients, and is created as
  the first and only instance of its name (`Instance::Only`, an OS maximum of one), so a taken
  name fails the launch and nobody can add a second server instance. `serve` consumes the
  listener: the first connection uses up the session, refusals included.
- **The client checks**, on one process handle opened from the pid the pipe reports, before any
  byte is written: the process hasn't exited, it runs the brain's executable, and it's inside this
  launch's own run job. Any failure ends the session with no `Hello`, and C5a fails the launch.
- **What the checks prove** (owner's ruling, 2026-11-05). The DACL admits only the owner's
  account, and code running as that account can already read its Credential Manager entries and
  open Kumochi's processes. So the checks turn away stray and unrelated connections (another app,
  an earlier launch's bridge, another executable, a process outside the launch's job); they aren't
  a defence against same-user code. They don't prove the connection's opener is the process the
  pid now names: the opener can exit and its pid be reused, or hand its pipe handle to another
  process. Job membership proves a process came from the run, not that it's the one bridge, so
  execution stays gated by the start check, the bind and revocation.
- **Requests.** One at a time, every read and write raced against the launch's deadline. A
  request's first chunk fixes its key, which must be one the bridge makes (`m:n:<i64>` or
  `m:s:<hex>` of at most 29 bytes), and its method; a chunk that doesn't continue it, an
  `initialized` inside it, or the pipe's end inside it ends the session `Broken`. A request over
  512 KiB gets one `-32603` when its last chunk arrives, and the session goes on.
- **Methods.** `initialize` echoes a protocol version it knows, or offers `2025-06-18`.
  `tools/list` gives the launch's frozen tools whatever the gate says, so init can list them.
  `tools/call` takes named params only (`name`, `arguments`, `_meta`), each once; anything
  else, `arguments` that isn't an object (`null` included), or a tool outside the frozen set, is
  `-32602` with fixed text. Omitted `arguments` are `{}`. The bridge relays `params` as the client
  wrote them and refuses a line that repeats `jsonrpc`, `id`, `method` or `params`, so the
  dispatcher weighs and checks the original argument bytes, whitespace, escapes and repeated keys
  included.
- **Admission.** For a well-formed call, the listener reads the launch's `Binding` (set once,
  when the core answers the bind, to the build whose calls it carries and its effective deadline,
  the earliest of the launch's, its question's and its build's, or to none), checks that
  deadline, then loads C3's `AuditGate`, with no wait in between. That load is
  the instant of admission: a `fail()` before it refuses the call, and one after it doesn't undo it.
  A refused call gets an error result and is dropped, never held for a later bind. Revocation
  (C5a: Disconnect, the route turned off, thread deletion) must fail the gate before it ends the
  launch, since killing the job doesn't stop input already in the pipe.
- **Calls go to the brain.** An admitted call goes, with its origin (`McpOrigin { build, launch,
  key }`), its tool and its original argument bytes, into the Claude Code core's one-slot
  mailbox, and the listener waits for its one reply; both waits end at the effective deadline or
  when the gate fails, both checked before the work at every wake, and a revoked launch's
  listener is aborted. A reply the brain lets go is the error result "This
  call ended before it finished." See [MCP calls](#mcp-calls).
- **Release.** A tool's content leaves only while the gate passes and the effective deadline is
  ahead: checked when the answer is read, and again before every write to the pipe, the deadline
  first, then the gate, so a pipe that turns writable just as either ends takes nothing more. A
  failed gate wakes a blocked write at once. Either ends the session on the frame as it stands,
  unfinished (`SessionEnd::Deadline` or `Withheld`), rather than complete it. Bytes the OS
  already accepted aren't recalled: the bridge may already have read part of the unfinished
  frame.
- **Nothing the client sent is printed.** Error bodies are fixed; `McpOrigin`, `McpCall`,
  `McpReply` and `SessionEnd` print kinds, ids and lengths only.

### macOS bridge (stand-ins only)

Bridge entry needs the host's build admission. It doesn't start a detached brain or open a
profile or file log. It installs the location-only panic hook so a panic payload can't reach
Claude Code's stderr. Admission to the bridge session still requires the live peer checks below.

The same listener and relay use a Unix stream socket. Before writing `mcp.json` or starting
the program, the brain checks the system's per-user temporary directory (owner, 0700, no ACL,
trusted local chain), checks that `<launch>.sock` fits the socket address and binds exclusively.
No home directory or environment variable enters the name. The first accept, even a refusal,
closes the listener and removes the socket file. Cancellation and timeout also remove it. A crash
can leave an entry behind; the next launch draws a new name and never removes an old one.

Both ends check effective user and `LOCAL_PEERTOKEN`. Security checks the peer by audit token
against our designated requirement. It checks both running processes against our own code
hash, without hashing the whole executable on the async thread. An update can't admit a new
build to an old brain: different hashes or a failure to validate either image mean refusal.

Before `Hello` the brain waits for the guard's resume acknowledgement, checks the peer's
session and process group against the CLI leader, then checks the peer's live identity again.
Exit or exec of the guard or leader since before resume also denies admission. A helper in a
different group or session gets no `Hello` and a warning with no process or message data.

The token names the last process to use the other end of the socket, not necessarily the
opener or the next writer. These checks turn away unrelated connections, not same-user code.
A matching executable in the run could connect first or pass on its descriptor. Another
process could also keep a copy and borrow that executable's identity by having it poll the
socket. The shared start check, binding, consent and reply checks still apply.

## What a launch gets

`engines/claude_code/policy.rs` holds one list of models for every version, `MODELS`, with
`DEFAULT_MODEL`, and every alias takes text and pictures. Any version whose `--version` parses is
run: there's no list of versions.

- **Arguments.** `--version`, `auth status --json` and `auth login` get only their
  subcommand. A question gets P0's argv: `-p --restricted --strict-mcp-config --mcp-config <file>
  --disable-slash-commands --tools "" --no-session-persistence --allowedTools <tools>
  --input-format stream-json --output-format stream-json --verbose --include-partial-messages
  --max-turns 8 --exclude-dynamic-system-prompt-sections --model <model>`, then `--effort` when the
  snapshot names one. `--allowedTools` takes every value up to the next switch, so it never comes
  last. Claude Code's docs fix the order its blocks arrive in, a block's stop before the next
  block's start ([Message flow](https://code.claude.com/docs/en/agent-sdk/streaming-output)), so
  the text guard closes on any stop without reading the block index.
- **Environment, built and never inherited.** `CLAUDE_CONFIG_DIR`, `USERPROFILE`, `HOME`,
  `APPDATA`, `LOCALAPPDATA`, `TEMP`, `TMP` and `CLAUDE_CODE_TMPDIR` point at Kumochi's own
  folders, except that `auth login` gets the user's own `USERPROFILE`, `APPDATA`,
  `LOCALAPPDATA`, `TEMP` and `TMP` (see Connect below). `ANTHROPIC_CONFIG_DIR` is `appdata\Anthropic` in
  Kumochi's folder for every entry point, `auth login` included: a Console sign-in without an
  API key keeps an Anthropic profile there instead of `.credentials.json`, and by default that
  store is the user's own `%APPDATA%\Anthropic`, which the `ant` CLI shares. Seven documented switches are `1`: `DISABLE_AUTOUPDATER`, `DISABLE_TELEMETRY`,
  `DISABLE_ERROR_REPORTING`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`,
  `CLAUDE_CODE_SKIP_PROMPT_HISTORY`, `CLAUDE_CODE_DISABLE_AUTO_MEMORY` and
  `CLAUDE_CODE_DISABLE_CLAUDE_MDS`, and
  `ENABLE_CLAUDEAI_MCP_SERVERS` is `false`, so a claude.ai sign-in's connectors are never fetched
  and `--strict-mcp-config` with Kumochi's `mcp.json` offers only Kumochi's server; whatever
  else applies, the start check refuses an init whose tools aren't exactly the launch's set.
  Every version found is run, so these switches are passed but not verified: an older Claude
  Code may ignore some of them, and the exact-tool-set start check still refuses extra tools.
  `CLAUDE_CODE_DISABLE_CLAUDE_MDS` keeps `CLAUDE.md` files out of a question: Claude Code reads
  them from its working folder and every folder above it but the drive's root
  ([How CLAUDE.md files load](https://code.claude.com/docs/en/memory#how-claude-md-files-load)),
  and above Kumochi's folder is the person's own user folder. From 2.1.277 it reads `AGENTS.md`
  there too when it finds no `CLAUDE.md`. `--restricted` is documented to ignore settings files,
  not these, and the variable's documentation gives no first version. Seen on the macOS builds
  of 2.1.248, the first that takes `--restricted`, and 2.1.358, with a marker in a file one
  folder above the working folder and the request read at a local stand-in for the API: with
  this launch's arguments neither file reached the request, with the variable or without it;
  without `--restricted`, `CLAUDE.md` did, and `AGENTS.md` at 2.1.358, and the variable alone
  kept both out. So each stops them, and the variable is the documented one. The Windows builds
  weren't run.
  `MCP_TOOL_TIMEOUT` is `300000`, above `MAX_LAUNCH`, which
  bounds every wait a call has, and `CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT` is `0`, which turns the
  idle check off (v2.1.187 and later): Claude Code can't time a call out while its launch lives, so
  it never repeats one under a new id after a timeout. `CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH` is
  `16384`, so `draw`'s whole description reaches the model from the MCP list, the only place
  it's offered. Versions before 2.1.280 ignore it and cut a description at 4096 characters, which
  keeps `draw`'s screen marking and first example and loses the rest. Kumochi still runs them. `SystemRoot`,
  `SystemDrive` and `PATH` come from the OS (`platform::system_env`): `PATH` is the system folder
  then the Windows folder, never the brain's own `PATH`, and there's no `PATHEXT`. The Windows
  test sets a known parent `PATH` in an isolated test process rather than relying on Cargo's
  test-executable layout. `auth login` gets the same values, and Kumochi sets no `BROWSER`:
  Claude Code opens the sign-in page itself, with `rundll32 url,OpenURL` on Windows, as a child of
  the launch. A browser that was closed inherits this environment.
- **Environment on macOS (dormant).** The same builder, with the Mac's names. Every entry point,
  a sign-in included, gets the person's real `HOME`, read from the user database
  (`kumochi_storage::account_home`) and never from the brain's environment: Claude Code keeps
  its sign-in in the login keychain and reaches it through the home folder. Everything else is
  Kumochi's. `CLAUDE_CONFIG_DIR`, `ANTHROPIC_CONFIG_DIR` and `CLAUDE_CODE_TMPDIR` are as on
  Windows, `TMPDIR` is `tmp`, `XDG_CONFIG_HOME` and `XDG_DATA_HOME` are `appdata`, and
  `XDG_CACHE_HOME` and `XDG_STATE_HOME` are `local`. The switches are the same list. The one
  system value is `PATH`, fixed at `/usr/bin:/bin:/usr/sbin:/sbin`: Claude Code finds
  `security` there for its keychain entry. No `USER`, `SHELL` or `LANG` is passed.
  Seen on the macOS builds of 2.1.248 and 2.1.319 with this environment, a scratch home and a
  local stand-in for the API, signed out: no shell file in the home was sourced, no hook,
  agent, skill or MCP server of the home's ran or was listed, and no `CLAUDE.md` or
  `AGENTS.md` there reached the request. That run gave each XDG name its own folder and all
  four stayed empty. With the real home a question leaves one MCP log under
  `~/Library/Caches/claude-cli-nodejs/`, in a folder named after the launch's working folder,
  which neither `CLAUDE_CONFIG_DIR` nor `XDG_CACHE_HOME` moves. Each launch has its own
  working folder, so each leaves its own log folder. Its name was seen, on both builds, to be
  the working folder's path with every character but an ASCII letter or digit as `-`, while
  that path is ASCII and no longer than 200 characters; a longer one is cut and given an
  ending Kumochi can't derive. Kumochi deletes that one folder by that exact name, never by
  listing or a pattern, and only when a real folder is there: at the launch's teardown, in
  the sweep before a leftover launch folder goes, and before a Disconnect, Delete everything
  or an uninstall deletes Kumochi's folder. The log always goes first, because the launch
  folder's name is the only key to it; a log that can't be deleted keeps its launch folder
  for the next try, and Kumochi's folder with it. Where the name can't be derived (a path
  with a letter outside ASCII, or too long), nothing starts and the view is
  `FolderUnavailable`: no question is asked whose log couldn't be removed. The same goes
  where the deletion couldn't hold `~/Library/Caches/claude-cli-nodejs` from the root: a link
  on the way, or a folder there that others may write to, belongs to another account, grants
  access by ACL or is on another volume. Not there yet is fine. One that turns so later
  leaves the clean-up owed. Accepted: a home folder renamed while a launch is left over
  changes the name that launch's log would be derived by, so that log stays.
- **Ownership.** Calls and questions borrow `LaunchData` into `platform::Launch` and use
  `platform::claude::Run` to start, wait and end under the account lock. Windows nests the
  run job in the brain job, except a sign-in's (see Connect below), and keeps the process handle
  private. The listener shares only
  the job for its peer check. The Mac adapter owns a guard instead of a job. A guard
  that couldn't start the program reports that nothing ran, so the lane can retry.
  The Mac host stays off. Only stand-ins use the Mac bridge in tests.

## Discovery and the lane

`engines/claude_code/lane.rs` is the only code that starts `claude`. It runs one call at a time on
its own thread; `runtime/claude.rs` asks it for work and turns the results into
`ClaudeCodeView`.

Linux has no protected-path adapter. On macOS the brain uses kumochi-storage's markers,
plain-file checks and tree deletion. The Mac lane is still dormant:

- Only Normal on a parent-bound Dev or Release build with Group containment can attach it,
  never a replay or fixture. It borrows the instance lock behind the opened profile, not a
  second lookup of Application Support. The lane checks that custody and the account worker's
  vault flag even if it already holds the Claude lock. A missing or moved profile is a plain
  failure, not a Claude folder refusal or a pending deletion. The guard grant requires
  another check of the held profile. Custody is checked again before the guard is spawned,
  before the suspended root is resumed, before each leftover the sweep deletes and before a
  launch's folder is deleted at its teardown: lost at any of them, nothing more is started or
  deleted. A profile opened for history alone has no vault to hold, so no lane is attached
  and the view is `Unavailable`.
- `hold_local_chain` holds the base from `/` and refuses a dataless folder or a marked iCloud
  sync root. This is a check of the OS flags, not proof that no other software copies files.
  A descriptor holds the object, not its name. The checks assume cooperating writers.
  Disconnect and its retry use the ordinary protected chain: a later sync-root flag must
  stop a start, not trap the sign-in there.
- Before each start, `private_tree` checks the whole tree. Directories must be 0700, files 0600
  with one link, all owned by the user with no ACL. The walk refuses links, marked sync roots
  and dataless entries. It opens files read-only for metadata and never reads their contents.
  Kumochi must take no POSIX record locks on those inodes, even by another name: closing a
  descriptor can release this process's locks. Keep SQLite files outside the tree.
- The lane takes an exclusive `flock` on the checked sibling `claude-code.lock`. Unlike a
  session lock, it closes without unlocking, so an inherited copy keeps erase and another
  lane out until the last holder closes. A new lane waits up to five seconds before returning
  `Busy`. Shutdown, a superseded call or a withdrawn or expired question ends the wait early.
  Erase uses its own handle and never lends it.
- The bridge config is created exclusively at 0600. The guard sets umask 077 before spawn.
  No Mac host starts the CLI or signs in. A real-account check of isolated sign-in and removal
  is required before enabling one.
- **Sign-in (dormant)** runs `auth login` like Version and Status: the same guard and group,
  three pipes, the lock and the environment above, in Kumochi's working folder. There is no
  console. The lane closes its input at once, keeps nothing it prints and clears its read
  buffer after each read, so the link and any prompt reach no one: the person finishes in the
  browser Claude Code opens. A sign-in that
  asks for a pasted code can't get one; it ends or runs to the five-minute limit, and the
  Status after it says signed out. The view is then `SignInUnfinished`, which every shell
  treats as `SignedOut`; the Mac's row also says the sign-in didn't finish, until Connect is
  reviewed again or another look finds it plainly signed out. Windows sends the same view
  and shows nothing more: its console is there to answer, and closing it is the person's own
  act. An open Connect review stays open through this view, as through `SignedOut`; only the
  Mac closes it, once as the sign-in ends, so its line can show. Whether the browser stays open after Cancel ends the group hasn't been seen from a
  signed build.
- **The sign-in's keychain entries (dormant).** Claude Code on the Mac saves a sign-in in the
  login keychain, which deleting Kumochi's folder doesn't touch. Seen on the macOS builds of
  2.1.248 and 2.1.319, it asks for two names, `Claude Code-credentials-<ending>` and
  `Claude Code-<ending>`, where the ending is the first eight hex digits of the SHA-256 of
  `CLAUDE_CONFIG_DIR` as given; whether anything is ever saved under the second isn't known.
  `policy::keychain_names` is the only maker of a `KeychainName`, so every name carries its
  folder's ending and `Claude Code-credentials` alone, the person's own entry, can't be one.
  Claude Code composes other letters before it hashes, so a config path that isn't ASCII from
  `/` gets no names. Nothing starts there: the check before every start already refuses a
  folder whose log couldn't be named, which is every path that isn't all ASCII, and the view is
  `FolderUnavailable`.
  - Only a build that admits the Mac host has a keychain to ask (`platform::claude::keychain`).
    While `MAC_CLAUDE` is off, no lane, Delete everything or uninstall calls it. The brain's
    unit tests and a build with the `test-support` feature, which the other test programs
    link, never have one: the lane's, the erase's and the uninstaller's tests use a stand-in.
  - The adapter (`platform/macos/claude_keychain.rs`) first asks the person's default keychain
    for its status, then searches the keychains on their search list for one exact name, as a
    reference with none of its data, and with none there the default keychain itself, which
    need not be on that list. It deletes that reference and repeats until both say "item not
    found", so an entry goes wherever it is and however many accounts share its name: Apple's
    `security` tool, through which Claude Code saves, adds to the default keychain but finds
    an entry in any keychain on the list. It never lists entries, matches a pattern, reads a
    secret or prompts. It uses the file keychain calls, because `SecItemDelete` leaves such an
    entry in place when its access list names other programs.
  - Only "item not found" after the default keychain answered unlocked and readable means
    absent. A locked or missing default keychain and every other answer is a refusal, which is
    never taken for "not there". A keychain that is neither on the search list nor the default is
    out of reach, and Apple's search skips one it can't open.
  - Whether keychain prompts are allowed is one setting for the whole process. The adapter
    turns it off for each call, one caller at a time, and puts back what it found on every
    path. The brain's other keychain calls are its own credential store, which asks for no
    prompt through its own query, and certificate trust, which asks for no secret.
  - A sign-in deletes both names once nothing else can stop its start, so an entry found
    afterwards is the one that sign-in made. A Status that says signed in must then find the
    first name, or Claude Code's own sign-in file in Kumochi's folder, which it falls back to.
    With neither, the sign-in is somewhere Kumochi couldn't remove it from: the view is
    `Unsupported(SignInStore)`, never `Ready`, and nothing is deleted. That row offers
    Disconnect beside Look again, which removes the folder and any entry at the two names.
  - Disconnect deletes both names before the logs and the folder, inside the marked deletion.
    A refusal leaves the folder, the marker and `CleanupPending`. Delete everything and the
    uninstaller do the same under the Claude Code lock, whether or not the folder is still
    there. A refusal there keeps the folder and the marker and reports Claude Code's sign-in
    as remaining, but only while one of the two is there: with neither, nothing says a sign-in
    was ever kept, and a locked keychain doesn't hold up the erase of someone who never used
    Claude Code. Accepted: after a folder deleted by hand, an entry can then stay unreported.
  - A home folder renamed after a sign-in changes the config path, so the old names can't be
    made and that entry stays. Not yet seen: the deletion from a signed brain, which may be
    refused by the entry's access list. The adapter's own test puts a keychain of its
    own on the account's search list and makes another the default while it runs, so it is
    ignored and runs only in the hosted Mac workflow.

A scratch directory does not stand in for native ownership and handle checks, and there is no
native Claude Code lane on the Linux test host. The lane and launch supervisor compile
everywhere, but only Windows enables a host. The
offline tests still exercise the shared connection policy, bounded stdio and in-memory bridge
session.

```mermaid
sequenceDiagram
    participant R as runtime (Claude)
    participant L as lane thread
    participant C as claude.exe
    R->>L: Version (generation n)
    Note over L: fence, find, guard, owned folders
    L->>C: --version
    C-->>L: 2.1.306 (Claude Code)
    L-->>R: Done(n, Version)
    R->>L: Status (generation n)
    Note over L: fence, owned folders
    L->>C: auth status --json
    C-->>L: loggedIn, configDirectory
    L-->>R: Done(n, Status)
```

- **Finding on Windows.** Only `CLAUDE_CODE_PATHS` under the user's profile, never `PATH`. A path that isn't
  a native `.exe`, or that runs through `node_modules`, is `Unsupported::Shim` before anything is
  looked at. The version is `--version`'s first word; any version that parses is run, and the
  view shows it. Kumochi pins the model alias it requests, not the backend the CLI resolves on an
  internal retry.
- **Finding on macOS (dormant).** Only `.local/bin/claude` under the OS account home, never
  `HOME` or `PATH`.
  The last name may be a single link to `.local/share/claude/versions/<major.minor.patch>`,
  absolute or relative to `bin`. The adapter checks that spelling, then opens the expected
  directories without following links. It checks a single-link owner-executable file and a
  bounded thin 64-bit Mach-O executable header for the current architecture. Universal images
  are not supported yet. Discovery checks that candidate offline against the Apple Developer ID
  chain, team `Q6L2SF6YDW` and identifier `com.anthropic.claude-code`. It pins the resolved
  file identity, change time and signed code hash. If that pin changes or disappears before
  launch, the connection withdraws `Ready` and asks once for a new Version and Status. This
  also applies to a sign-in or status check; it never repeats a login or question. The failed
  question offers **Retry** and sends no input to the replacement. A failed signature or
  another pin change during rediscovery leaves `Failed` with **Look again**, not a loop.
  A full queue after Version defers just Status, preserving the failed question's Retry reason.
  No Mac startup path searches for the CLI.
- **Before every Windows start.** Kumochi's `claude-code` folder sits in the brain's local root: the
  Known Folder in an ordinary build, never `LOCALAPPDATA`, and the override pair's local half in
  Gate and debug builds, so a gate run's lock and Claude Code folder land in that run's own
  folder. The lane needs this brain's own lock on `claude-code.lock`, beside the
  vault's, and takes it on its first call only while the account worker reports the vault lock
  held. Organization-managed Claude Code
  settings aren't looked for: they apply to Kumochi's questions as they do to the user's own
  Claude Code, and the Connect screen says so. Kumochi's folders under `claude-code` are made owner-only and
  held from the volume root. Each of those seven folders, and only those, must pass the held-path
  checks (a trusted owner, and no one untrusted may change it or its security), no one but the
  user and SYSTEM may read it, and through an inheritable entry no one untrusted may read,
  write, delete or change the security of what's made in it. One that fails is refused, never re-secured. What's
  inside isn't walked: Claude Code's sign-in file is private because its folder makes it so by
  inheritance, and a browser that sign-in opened may leave files that grant its sandbox (an
  AppContainer capability) access, which must not stop Claude Code. A refusal starts nothing; a
  lock refusal also makes no folder, but the check runs after missing standard folders
  are made, so they stay. When another brain
  holds the lock, or this one doesn't hold the vault's, the view is `InUse`.
- **Folder refusal.** If the privacy check refuses Kumochi's Claude Code folder,
  Connections shows `FolderUnavailable`. A question that couldn't start gives
  `ClaudeCodeFolder` with Open Settings. A late report from a superseded launch cannot
  replace a newer discovery. A refusal during a provider recheck changes Connections, not
  the question's provider error; so does a Mac sign-in the recheck can't find. A refused or missing profile, or an ordinary create
  or write error, never suggests Disconnect. The Mac check includes every file, even a 0644 `.DS_Store`;
  it neither skips the file nor changes its permissions.
- **Signed in.** `auth status --json` must exit 0 or 1 and print a JSON object with a boolean
  `loggedIn` field, not a positional array. `configDirectory` must name exactly Kumochi's `config`
  folder, byte for byte: any other folder is `OtherFolder`, and a `null` or mistyped one is
  malformed, both failing closed. It's printed from 2.1.268
  (`PRINTS_FOLDER`), so only a version found below that may leave it out; from 2.1.268 a status
  without it is malformed, which keeps the check that Claude Code read Kumochi's own sign-in.
  Whatever sign-in the user
  chose in Claude Code's own window counts: `authMethod` and `apiProvider` aren't judged, and the
  Connect text names both a Claude subscription and Anthropic Console. On the Mac it must also be
  one Kumochi can find, and the Connect text names only the subscription.
- **One job per process,** nested in the brain job except for a sign-in's. A call ends only when its job is terminated and
  confirmed empty, its root has finished exiting (up to `PIPE_GRACE`, 1 s, so its handles on its
  working folder are closed before the next job can delete the folder), and both pipes have ended.
  A root still closing after that grace doesn't stick the lane, since an empty job runs nothing.
  If the job can't be confirmed empty the lane is stuck: it refuses everything, never lets the lock go, and shows `Unavailable`,
  whose reason is `ClaudeCodeUnavailable` with Open Settings. A question a stuck or closing lane
  refuses fails with that reason too.
- **Bounds.** The queue holds 4 jobs and refuses more without waiting. A job it refuses leaves
  nothing out and shows `Busy`: Settings says "Claude Code is still finishing an earlier
  question. Try again in a moment." and its reason is `ClaudeCodeBusy` with Retry. The queue
  drains by itself, and the core finds again as soon as the lane takes a job off it, so a Retry
  after that is answered; Settings' Find tries at once. An op the drained lane takes reads
  `Finding` until it settles, never the stuck lane's `Unavailable`. stdout is capped at 4 KiB for
  Version and 64 KiB for Status, stderr at 64 KiB; one byte more fails the call. The lane reads
  stderr to its end and keeps none of it, and keeps none of a sign-in's stdout either.
  A read that fails before a pipe's end fails the call, whatever it read first; an interrupted
  read is retried.
- **Time.** Version and Status each get 10 seconds [guess] to start and exit, including the
  wait for the spawn lock. A timeout there allows Look again. Ending a call is bounded but
  separate: up to 5 seconds for its job to be confirmed empty, then about a second for each pipe
  to end. The lock stays held throughout, so a call can take up to about 17 seconds.
- **The fence.** Each job carries the generation it was queued under, and a job from an older
  generation does nothing. A call running when a newer generation starts is ended, and its
  result is dropped before it's sent. Finds asked for while one runs coalesce into one more.
- **Close.** `Brain::quit` and `Brain::close` close the lane before the accounts: no more work, the
  running call's processes end, queued jobs are dropped, and the lock goes only once every job was
  confirmed empty.
- **The sign-in store** is option a (owner call 1, 2026-11-05), so `SIGN_IN` ships
  `FileWithDacl`. It's the one exception to keeping secrets only in Credential Manager: Claude Code's own files that hold its sign-in may exist only inside Kumochi's Claude Code folder, readable by the user and SYSTEM only (owner-widened 2026-12-09): `config\.credentials.json`, `config\.claude.json` (the legacy route's Console API key) and the profile store in `appdata\Anthropic`, which `ANTHROPIC_CONFIG_DIR` pins there. Kumochi never reads, copies or relays their contents. It opens handles only to check their metadata and permissions, and to delete them. Disconnect and the erase remove them with the folder.
  Connect, Cancel and Disconnect work as "Signing in and out" below describes. `Undecided`, the
  off position, stays for tests: Connect, Cancel and Disconnect do nothing, a signed-out install
  shows `Unsupported(SignInStore)`, and a sign-in found in the owned folder is shown but never
  used, because C5a's question path checks the store, not only Ready.
- **One view.** The key's half of `ConnectionsView` belongs to the account worker and Claude Code's
  half to `runtime/claude.rs`; every Connections frame is put together from both when it's sent.

### Signing in and out

The Settings wire view distinguishes `Disconnecting` (the lane admitted cleanup) from
`CleanupPending` (it didn't finish). The portable Connections section shows only the latter
as a failure. It does not repurpose `FindClaudeCode` as Check: discovery can first complete a
previously marked deletion.

```mermaid
stateDiagram-v2
    SignedOut --> Finding: Look again, Version admitted
    Finding --> SignedOut: Version and Status finish, signed out
    Finding --> Ready: Version and Status finish, signed in
    Finding --> NotFound: install not found
    Finding --> Unsupported: unsupported install or version
    Finding --> Failed: discovery failed
    Ready --> Failed: Look again fails verification
    Ready --> Finding: pinned install changed
    SigningIn --> Finding: pinned install changed
    Finding --> FolderUnavailable: folder refused
    Ready --> FolderUnavailable: question's folder refused
    FolderUnavailable --> Finding: Look again
    FolderUnavailable --> Disconnecting: confirmed Disconnect
    Finding --> Unavailable: work cannot finish
    SignedOut --> SigningIn: Connect
    SigningIn --> FolderUnavailable: folder refused
    SigningIn --> Disconnecting: Cancel, then a Status not signed in or failing
    SigningIn --> Ready: login ends, or Cancel after it saved a sign-in, then Status
    SigningIn --> SignInUnfinished: login ends by itself, then a Status not signed in
    SignInUnfinished --> SigningIn: Connect
    SignInUnfinished --> Finding: Look again
    Ready --> Disconnecting: Disconnect
    SigningIn --> Disconnecting: Disconnect
    Disconnecting --> SignedOut: folder and marker gone, then Version and Status
    Disconnecting --> CleanupPending: cleanup cannot finish
    CleanupPending --> Disconnecting: retry cleanup
    SigningIn --> Unavailable: a call's processes can't be confirmed ended
    Ready --> Unavailable: a call's processes can't be confirmed ended
```

- **Connect** gives `auth login` up to 5 minutes, including the wait to start. It runs in its
  own job in a console the user answers, then Status checks the result. That job
  (`Job::root_only`) holds only Claude Code: what it starts runs outside every job of Kumochi's,
  because a browser that was closed is started by it and belongs to the user. Claude Code ends
  with the call, with Cancel and with the brain; the browser stays, and so would anything else
  `auth login` starts. The job isn't nested in the brain job, which would hold the browser until
  Kumochi quits. Only this call gets
  the user's own `USERPROFILE`, `APPDATA` and `LOCALAPPDATA`,
  from the profile, roaming and local application data Known Folders, never the brain's
  environment, so the browser it opens uses the user's real profile instead of making one in
  Kumochi's folder. Its `TEMP` and `TMP` are always `Temp` in that local folder, even if the user's own
  variables name another, and its working folder is the Windows folder. So a browser it opens
  inherits no working folder of Kumochi's, which would keep Disconnect from deleting the folder,
  and no `TEMP` of Kumochi's. Its environment still names four of Kumochi's folders: `HOME`,
  `CLAUDE_CONFIG_DIR`, `ANTHROPIC_CONFIG_DIR` and `CLAUDE_CODE_TMPDIR`, which Claude Code
  documents for its own temporary files. A program that opens a file in one of them can still leave
  Disconnect unfinished. The switches stay Kumochi's too, so the stores Claude Code documents are Kumochi's: `.credentials.json`
  in `config`, an Anthropic profile in `appdata\Anthropic`, or, for the legacy route that creates
  a Console API key, Claude Code's own `config\.claude.json`. All three are Claude Code's own
  files holding its sign-in, under the exemption above: Kumochi never reads them, and Disconnect
  and the erase delete them with the folder. Kumochi doesn't control where a given version keeps
  a sign-in, though: Claude Code can also keep one in Windows Credential Manager, under a name
  keyed to `CLAUDE_CONFIG_DIR`, which Disconnect doesn't remove. If a Known Folder can't be read, nothing starts
  and the call fails as a spawn failure. So during sign-in Claude Code may leave its own logs or
  cache in the user's folders (for example under `%LOCALAPPDATA%`), and Disconnect removes only
  Kumochi's Claude Code folder, not those. The Accounts screen shows the managed-policy notice and manual paste-code guidance
  before the command is admitted. Discovery publishes `Finding` only after a Version round is
  admitted. An ordinary **Look again** preserves `Ready`; a changed pin does not. A missing
  lane stays `NotFound`. The shell disables Connect
  during Finding, and the brain independently refuses it while work is outstanding.
  A second Connect while one runs is ignored. **Cancel** and **Disconnect** start a
  new generation; the running call sees it at its next 20 ms poll, its job is terminated within the
  bounds above, and its late result is dropped. Cancel only stops the sign-in: if Claude Code had
  already saved one, the Status after it shows Ready, and only Disconnect removes it. If that
  Status isn't signed in, or it or the Version before it fails, the brain removes Kumochi's
  Claude Code folder without a logout (Disconnect's deletion) and finds again, because a job
  ended part way through Claude Code's save may have left a sign-in file no view would offer to
  remove. Busy and Refused defer the decision. On Mac a changed pin passes it to the
  replacement check. Another change or a failed signature deletes nothing. The running
  brain remembers the Cancel across these refusals: on **Look again**, a saved sign-in
  still wins and a signed-out Status still cleans up the partial save. A new sign-in
  never inherits a previous Cancel. A second Cancel while the first's Status is out
  is ignored. If no browser opens, the user opens the link
  the console prints, signs in, and pastes a code into the console only if Claude Code asks for one. Kumochi
  never reads or relays that link or code.
- **Disconnect** holds the chain from the volume root, then makes `claude-code.deleting` beside the
  folder as a new file, never truncating or following what's at that name; one an earlier
  Disconnect left is taken only if it's a plain file with no other name that passes the folder
  checks through its handle. It flushes the marker and deletes the folder, then the marker. On the
  Mac the sign-in's keychain entries and each launch folder's log go before the folder. If the
  marker can't be made or taken, nothing is deleted. The wire view is `Disconnecting` while
  cleanup runs, and `CleanupPending` if it can't finish. A second Disconnect while one is
  pending is ignored; one the lane can't queue marks nothing and may be asked again.
  Delete everything removes Kumochi's whole Claude Code folder during maintenance while holding
  the Claude Code lock, even when the feature is off. It and the uninstaller first delete, on
  the Mac, the sign-in's keychain entries and then the log of each launch folder still there,
  as a Disconnect does, and report Claude Code's sign-in as remaining while one can't go. Neither route invokes `auth logout`: a
  copied config can be signed in, and neither a trusted folder nor the CLI's status proves
  custody of the provider session.
- **While `claude-code.deleting` stands,** every call that would start `claude` first tries the deletion, and
  if it can't finish, starts nothing and answers `CleanupPending`. A marker is taken only through
  the same checks Disconnect uses, with the chain held, and removed through that handle; anything
  else at its name asks for no deletion and starts nothing either. So a brain that stopped part
  way finishes the deletion before its first discovery. A Find while it's pending retries the
  deletion alone. With the config switch off, an unmarked folder is left alone: no lock
  creation, sweep or discovery. A marker is checked again under the lock before deletion.
- **The deletion** holds the chain from the volume root, then opens each entry in Kumochi's folder
  without following it, checks through that handle that it's the object its path names, and
  deletes it through that handle. Who else may change an entry isn't checked: deleting it reaches
  nothing outside the tree, so a browser's sandboxed files go too. A reparse point (a junction, a
  symbolic link or a placeholder) is deleted as the link itself, never listed or followed, so its
  target stays and Disconnect still finishes. Each folder stays open while its entries are listed
  through a second handle shown to be the same folder, so its name can't be rebound mid-walk. An
  entry whose path now resolves elsewhere, because a folder above it became a junction, stops the
  deletion, leaving the marker down.
- **What each open asks for.** The deletion opens every entry, file or folder, for read-control,
  read-attributes and DELETE only: enough for the reparse and final path checks, and never the
  read-data bit, so no handle to Claude Code's sign-in file could read it. Only once an entry is
  known to be a folder is it opened a second time, with list-directory alone, by its name with a trailing
  separator, which opens only a folder. That handle is used only if its volume and file ID match
  the checked handle's, so nothing put at the name between the two opens is listed. The checked
  handle stays open while the folder is listed and, in the deletion, its entries are deleted.
  The marker's name and the folder are constants, never a path from input.
- shortcut: a pending deletion is retried at each start and each Find, not on a timer; add one if
  locked files turn out to outlive a session.

## Launches

`engines/claude_code/supervisor.rs` runs a question: a `claude -p ...` process in its own run job,
with its own owner-only folder `claude-code\engine\<32 hex>\{work,tmp}` and its own bridge pipe
(`work\mcp.json` names the brain exe and `--mcp-bridge <hex>`, no secret). A launch is a second
kind of item in the lane's queue, so it shares the lane's lock, checks and stuck state, and runs
one at a time. A run whose choice names Claude Code starts one through `Claude::question` (see
[A question](#a-question)).

- **Admission.** `Claude::launch` admits only while the view is `Ready`, `SIGN_IN` is
  `FileWithDacl`, the lane finds and isn't cleaning, and the lifetime
  is at most `MAX_LAUNCH` (150 s). Normal questions and their warm attempts use the configured
  `claude_launch_s`, which can only shorten that lifetime. Admission fixes the id, deadline,
  binding and gate, and `Launch` reads them (`id()`, `deadline()`, `binding()`, `gate()`), so the
  core knows them before the lane's turn. An id that can't be drawn is `Identity`, and a full lane
  queue (`LANE_QUEUE`, 4) is `Busy`; nothing is queued then, and the core only ever `try_send`s.
  `Run` retains the lane lock through teardown. After setup a question rechecks revocation,
  shutdown and its remaining budget at the spawn lock. Calls check their generation there too.
- **The lease.** The run holds a `RunLease`; revoking or dropping it ends the launch. One atomic
  word decides stdin: the pump admits each chunk by compare-exchange `Open → Writing` before its
  write, and `revoke()` swaps `Open → Revoked` (`Idle`: no write admitted after that instant,
  none in flight) or `Writing → RevokedWriting` (`WriteInFlight`: that one write settles before
  the folder is deleted). `revoke()` fails the gate and wakes stdin, and never waits.
- **Pipes.** stdin and stdout are bounded channels of `PIPE_QUEUE` (4) chunks. stdout's chunks
  are at most `CHUNK` (64 KiB). stdout never parks in a blocking send: on a full channel it retries every
  `POLL`, and once the round lets go it drops what it reads until EOF. stderr is drained and
  dropped. The stdout and stderr read buffers and stdout's chunks are zeroed when they drop.
  Queuing a chunk and taking it off the queue move the same allocation and wipe nothing. A chunk
  is zeroed when the pump discards it after a release or a closed queue, when the queue drops it
  still queued, or when the round drops it after copying it into the framer. A read buffer is
  zeroed only when its pump returns, so a read blocked in the pipe may keep bytes after a
  release. A release or cancellation isn't proof that every drop has run. The framer grows lazily, doubling up to `MAX_LINE` plus
  one `CHUNK` (bigger only for a bigger push), by copying into a zeroed replacement and dropping
  the old allocation, which zeroes it. Compaction clears the bytes it vacates; consumed lines stay
  until the next push or the framer's drop.
- **The stdin writer.** The start task and the round write stdin only through the launch's one
  `StdinWriter` (`Pipes::writer()` gives it once): the start task its control lines, the round
  the seed. The two control lines and every `mcp_status` asked again share `MAX_CONTROL` (4 KiB).
  The one seed is checked whole against `MAX_SEED` (16 MiB, the encoded line and its newline)
  before its first chunk, and asking for it uses it up, refused or not. Each chunk is at most
  `CHUNK`: the writer reserves a slot under the deadline, then sends a copy of the borrowed slice,
  so at most 256 KiB of payload waits in the queue (the seed itself, the pump's buffer and the OS
  pipe come on top). A wait for room ends with `Deadline`, or `Revoked` once the revoked
  launch's pump lets go.
- **Picture path.** Every build turns the Claude Code route's picture fact on, and every alias
  takes pictures on every version; a CLI that refuses a picture fails that question. The seed
  encoder budgets each validated capture's
  JPEG and dimensions together (2 MiB and 1280×720), the encoded text-only line including LF
  (512 KiB), and the pictured line
  (`MAX_SEED`, 16 MiB). A borrowed size precheck rejects oversized input before constructing text blocks.
  The images go after the newest user text in their order, each after a block naming it when there are
  several, directly into exact-sized zeroing storage; the
  ordinary prompt and tool text copies made while formatting are not zeroed. Only a foreground
  build with the held picture grant can queue that seed. The stdin pump reserves the grant for
  one pipe call, then checks Stop, observed stdout EOF and the deadline before marking the held
  lease and writing. The reader publishes EOF or a terminal read error before cleaning up its
  pipe. Every chunk, short-write remainder and interrupted retry needs a fresh
  reservation. Stop closes the question's picture grant before scheduling cancellation.
  Turning off Show Screen closes its grant and ends the active question that was granted
  that screen picture, even if the child already read it and could retry with it. This happens
  at receipt, before settings are saved, and the connected shell gets the failed run state and
  run-end frames on their own pipes. If close wins, there is no new admission; if admission wins,
  that one write may still begin or finish after close returns. Only confirmed teardown proves
  the child and pumps have stopped. A first attempt counts even if the pipe accepted no bytes;
  control writes don't count.
  Picture chunks are zeroed on drop, including queued chunks the
  pump discards. A request that carries a protected drawing digest but no picture is written
  through the same granted chunks, so closing its grant stops any chunk not yet admitted, and
  turning showing the screen off ends the run, because the launch resends a written digest on
  every native turn.
  Stdin is the only picture sink: never argv, environment, files or chat history. A structured
  picture echo or oversized stdout fails closed without forwarding its contents. The read buffers,
  stdout's chunks and the framer zero their own storage as described under Pipes, but the
  parser's copies (JSON values, strings and errors), memory
  other code already freed, and the child's and the OS's pipe buffers are not wiped, so echoed
  picture bytes are still not fully wiped. The owner-only launch
  folder is removed best effort after confirmed teardown, not securely erased. This is not a
  sandbox or a guarantee about what the CLI or provider retains.
  A string where a pictured user message's `content` belongs fails as `Mistyped` with a type
  error that names only the kind, so serde_json doesn't copy the string into it. The pictured
  check reads every block before it judges an image. Other type errors, serde_json's
  scratch and the child's or OS's copies can still hold echoed text.
  **Show screen**'s help (`nsh-show-screen-help`) is the same for every model, and says that Claude
  Code's local process handles the image and may keep a copy. The history icon's text is
  route-neutral: a stored turn doesn't record its route, so it says only that the picture may
  have been sent and that Kumochi doesn't save the image in chat history.
- **The held send.** The round moves its seed's `SendLease` into the launch (`hold_send`) before
  the first seed chunk, and asks for it with `SendGate::ask_held`, whose deadline is the launch's
  lifetime plus `SETTLE` (15 s [guess]). Claude Code sends the user message again on each native
  turn while any of its processes lives, so the lease covers the whole job, not just the write.
  Stopping seals the slot first, and the worker drops the lease, which settles it, only at
  Settled. A `Stuck` teardown abandons it unsettled (`SendLease::abandon` sends nothing), so its
  deletes stay held until the coordinator's deadline fails them closed, whatever happens to the
  lane afterwards. A lease offered to a revoked or stopping launch is handed back unused.
- **Who revokes.** Stop or Esc (the lease drops with the round), a finished run, Disconnect
  (before local deletion), a settled view that isn't `Ready` (`Finding` and rounds in progress never
  revoke), deleting the launch's thread, and closing the lane.

```mermaid
stateDiagram-v2
    [*] --> Queued: Claude::launch fixes the deadline
    Queued --> Ended: revoked, expired or closing at dequeue (no spawn)
    Queued --> Starting: its turn
    Starting --> Stopping: a step fails after the listener or the job exists
    Starting --> Ended: a step fails before either exists
    Starting --> Live: pipes sent
    Live --> Stopping: revoked, closing, deadline, or the process exited
    Stopping --> Stuck: job not confirmed empty, or a pump didn't end
    Stopping --> Settled: job empty and all three pumps ended
    Settled --> FolderLeft: deletion still failing after a grace (swept later, under the lock)
    Settled --> Ended: folder deleted (Done)
```

Stopping always goes in this order: revoke, abort the listener and wait up to `PIPE_GRACE` (1 s)
for its task to end, terminate the run job and confirm it empty, wait up to `PIPE_GRACE` for
Claude Code's own process to finish exiting (the same step a lane call ends with), then wait up
to `PIPE_GRACE` for each pump. A pump still running after that gets the round's stdout let go and up to `PIPE_GRACE`
again, so each pump can take up to two graces. A failed termination, a pump that doesn't end or a
listener task that didn't end is `Stuck`: the job is still terminated, but the lane goes stuck,
keeps the lock and the folder, and refuses the next call. Only a settled launch drops its
folder's handles and deletes it. Windows counts a process out of its job before it closes the
process's handles, its working folder among them, which is why the exit is waited for first. A delete that fails
with an I/O error, as on a file still in use, is retried every 20 ms until one more `PIPE_GRACE`
has passed, and none starts after it, since another process the launch started, such as the
bridge, may close its handles after Claude Code; any other failure, or one that lasts past that
grace, is `FolderLeft`. A pump thread that can't start fails the launch as `Spawn` through the
same stop.

**The folder is the crash record.** Every launch process sits in the kill-on-close brain job, so a
crash leaves only files under `engine\`, which is reserved for launch folders, and on the Mac
each of those launches' logs under the real home (above). `settle()` takes
the account lock first on every call, then pins the chain to `engine\` with `hold_chain` and
deletes each leftover with `remove_tree`, so a second lane or brain never sweeps a live launch,
and a reparse point anywhere on the way is refused rather than followed. A leftover that won't
delete doesn't fail the call.

The same sweep empties two folders Claude Code fills on each launch inside Kumochi's folder:
`config\sessions\`, where it writes a `<pid>.json` record that only a clean exit removes, so a
Stop or a deadline leaves one behind; and `local\claude-cli-nodejs\Cache\`, where its MCP logs
record each session's id, its working folder, the tools it called and their timings. Only those
two folders' children go, through the same `hold_chain` and `remove_tree`: nothing at the root of
`config\` (the sign-in file is there), nothing else under `local\`, and not `config\backups\`.
Nothing is opened for reading, and no name, size or content is logged. A failed delete is left for
the next sweep, as `engine\` leftovers are.
- shortcut: a locked leftover is retried only before each lane call and at brain start, not on a
  timer, so it can stay for an idle session; add a timer if that turns out to matter.

What the sweep leaves, and why it stays small (seen on the reference machine by name and size only):

- `local\Kumochi Dev\logs\kumochi-bridge.<date>.log`: the bridge's own log, which rotates daily
  and keeps seven files (`logging::init`), each seen empty;
- `config.lock\`, `config\.oauth_refresh.lock\` and `config\.claude.json.lock\`: Claude Code's lock
  folders, at most one each, seen empty or absent;
- `config\.claude.json` and `config\backups\.claude.json.backup.<ms>`: Claude Code's config and its
  backups, four files after nine days of use; Claude Code's own, not proven bounded. They stay:
  removing them could turn a damaged `.claude.json` into a reset.

## A question

`engines/claude_code/launch.rs` runs one question on one launch. `runtime/claude.rs` owns the
attempts. The runtime's `Brain::owned_engine` calls `Claude::question` for a run's round. No
Claude Code sign-in starts a title or summary job after a run. Admission requires an exact
model and level from the catalog. The launcher checks the same pair against `MODELS` before
passing the alias as `--model` and mapping the level to its CLI word (`low`, `medium`, `high`,
`xhigh`, `max`). It fixes the snapshot's tool offer and takes a fresh attempt. A
refusal becomes a round that fails at once through `Unserved`: with Claude Code's own reason while
no launch would be admitted, and otherwise with the refusal's: `ModelUnavailable` with Open
Settings for an unlisted alias or effort, `ClaudeCodeBusy` with Retry while the lane's queue is
full, and `RequestRefused` for a launch id that couldn't be drawn or a lifetime past the bound.
Never `Access(None)`, which reads as a `ChatGPT` sign-in. Nothing warms yet, so `Claude::warm`
still has no production caller.

The models and their supported efforts reach the shell as `Models` for `ClaudeCode`, from
`MODELS`, in its order (Sonnet, Opus, Haiku, Fable), while a launch would be admitted. The
2.1.306 and 2.1.332 `initialize` probes listed all five efforts for each of those aliases; it
isn't rerun to decide each question. The shell receives an empty list once a launch wouldn't be admitted.
`Brain::claude_reported` records the
list after every op and wake, and the shell hears it only when it changes. A shell that connects
hears the current list if it isn't empty, and nothing before Claude Code's first report.

- **The snapshot.** A `LaunchSnapshot` fixes the thread, model, effort, Claude Code's connection
  generation, the tools it offers (`Offer::Nothing`, or `Offer::Mcp` with the authorized tools:
  `Offer::authorized` keeps those of the built request's tools that the origin may also call over
  MCP) and the version. A foreground build can call `draw` and `draft_issue`
  with title and body only, each when the build offers it. Tool-free builds, including
  inline compaction, offer `Nothing`. The same trusted schemas supply the listener's list and the
  start check's expected names. Model-only history schemas aren't
  offered. Tool-shaped text in instructions, user text, history or stdout grants no authority.
  `Claude::snapshot` makes one only while the view is `Ready`. A snapshot is current only while
  the view is `Ready` at its version and its generation is Claude Code's current one; `warm`,
  `take` and every reuse of the warm attempt check that first. A stale snapshot is refused as
  `NotReady`, and an equal warm attempt is revoked rather than reused for it. Its `Debug` shows
  the model and effort by length only.
- **The warm slot.** `warm(snapshot)` admits a launch before the question is asked. Its start
  task starts the process straight away. A repeat for an equal snapshot keeps the slot and its
  expiry, and another snapshot replaces it. The slot expires `WARM` (30 s) after it's filled. The
  core's own wait then revokes it, so an unused launch never holds the lane, which runs one launch
  at a time.
- **Taking.** `take(snapshot)` hands over the warm attempt if its snapshot is equal and current,
  its launch is neither revoked nor torn down, and the clock is before its expiry, whether or not
  its process has started. A repeat `warm` keeps the slot on the same terms. Otherwise it drops
  the warm attempt and admits a fresh one with no expiry.
  It returns a `ClaudeQuestion`, an `Engine` whose one round owns the attempt; a second start
  fails at once.
- **The start task.** It waits for the launch's process, then writes the two control lines and
  reads stdout through the launch's one `LineFramer` until [the server wait](#the-start-check)
  ends, within `SERVER_WAIT` (3 s) of the control lines and before the launch's deadline. Once
  Kumochi's server is connected it hands the pipes, the writer, the framer, the mapper and the
  attempt's `Report` over through `ready`; the framer keeps any bytes after the last control
  answer, so nothing is read twice. It reports its own failures: `Refused` from a stuck or
  closing lane, `Launch` for a launch that never ran or a control line it couldn't write, and
  `Start` for every other end of the wait: a server that failed or is still `pending`, a bad
  answer or stream line, an ended stdout, or the time running out. A launch Kumochi withdrew
  itself (the round or the core was done with it) is `Launch` instead, not a start failure.
  Dropping the attempt aborts the task.
- **The round.** In order, it:
  1. waits for `ready`;
  2. rechecks the warm expiry. A warm attempt that's ready only after its expiry is dropped, and
     one `Refresh` asks the core for a fresh attempt;
  3. binds the run, which fixes the question's deadline: `QUESTION` (120 s) from the bind, or
     the launch's deadline if that's sooner. The ask, the seed and the read all end at it, and
     at it the launch is revoked and the attempt reports `Deadline`, or `Start` once seeded if
     no init has passed yet. A Grant or stdin room that's
     ready only once it has passed is refused the same way, since a timeout polls its work first;
  4. asks with `ask_held` for the launch's deadline plus `SETTLE` (a `Rebuild` writes nothing
     and spends no question);
  5. reserves one question from `KUMOCHI_CLAUDE_QUESTIONS` (debug builds only; out means
     `ClaudeCodeBudget` and the lease goes back unused). Every seeded launch reserves one, not
     every user turn: if the run needs to rewrite an existing summary before answering, that
     counts too, so a cap of 1 can be spent before the answer starts;
  6. moves the lease into the launch, and seeds.

  Then every `system:init` gets [the start check](#the-start-check). The gate passes at the first
  one that passes; an init that fails it, or a text or end line before one passed, fails the
  question with `ClaudeCodeFailed`. So do an ended stdout, a stream failure and the deadline
  before one passed: Claude Code didn't start correctly however it ended, so they report
  `Start`, not a truncation or a stream failure. So does a send or seed refused before the seed
  once Claude Code's stdout has ended. A launch Kumochi withdrew itself reports `Launch`
  instead: the control's withdrawn flag tells it from a teardown that followed the process's
  end. A seed refused under a closed picture grant stays `Launch` even if the refusal's teardown
  has already closed stdout. Text is forwarded, and at the end the round closes stdin, then sends
  `Usage` and `Finished`.
- **One report per attempt.** `take` and `warm` make each attempt's one `Report`. The start
  task reports its own failures; otherwise the `Report` moves into the round, which reports
  everything after. If nobody reports, the guard's drop sends `Clean`. The core keeps an
  attempt's entry until both its teardown has ended and its report has arrived, so the order the
  two reach the core doesn't matter. A failed start check fails only its question: the view stays
  `Ready`, so the next question launches again. A report from an attempt that was replaced
  changes nothing, and a find leaves launches alone, so an attempt can outlive its generation.
- **Provider failure is not a sign-out verdict.** A failed result can carry forward the last
  top-level `assistant.error` code for authentication, account access, billing, throttling,
  overload or invalid input. A new message replaces it; a successful result ignores it.
  Neither assistant text, result prose nor a rate-limit event is a diagnosis. For both named
  and unnamed provider failures, record the failure before waiting for usage delivery, then
  retire its launch and ask the same lane for one `auth status --json`. The lane
  uses the earlier of the question and its owning build or job's deadline, and
  stops on cancellation or Quit. The same deadline bounds the Windows process-start
  lock's wait, and the lane rechecks admission inside it. A confirmed signed-out
  result for the current connection generation settles the account like ordinary
  status, even if delivered late. It does not run the cleanup reserved for a
  cancelled sign-in. Only the still-current question within its deadline can be
  reclassified as `ClaudeCodeSignedOut`. Otherwise its provider failure stands,
  including at the turn deadline. If the shell is full when the terminal is sent,
  sign-out still clears the offered models before reconnect. A new Find or
  Disconnect supersedes the recheck. The question is never retried. Start-check failures,
  transport failures and turn-cap results do not recheck.

```mermaid
sequenceDiagram
    participant Core as Claude (core)
    participant Start as start task
    participant Round as ClaudeQuestion round
    participant Child as claude -p
    Core->>Start: warm or take admits a launch
    Start->>Child: initialize, mcp_status (again while pending)
    Child-->>Start: control answers
    Start-->>Round: ready (pipes, framer, Report)
    Round->>Round: expiry recheck, bind, ask_held, reserve
    Round->>Child: the seed
    Child-->>Round: init (the start check), text, result
    Round-->>Core: the one Report
```

## The start check

`engines/claude_code/audit.rs` decides whether a launch started correctly from what C6's mapper
parsed, in two steps: Kumochi's server connected before the seed, and `system:init` after it.

```mermaid
sequenceDiagram
    participant B as brain (C5b)
    participant C as claude.exe
    B->>C: control_request initialize, mcp_status
    C-->>B: control answers (mcp_status asked again while pending)
    Note over B: ServerWait: Ready or the plain error
    B->>C: the seed (one user message)
    C-->>B: system:init
    Note over B: started passes, then AuditGate::pass
    Note over B: tools/call is admitted only while the gate is Passed
```

- **The server wait, before stdin:** both control answers must be `success` for their own ids.
  `ServerWait` reads only the ids and the servers `mcp_status` lists; an `initialize` answer's
  account and everything else is skipped unread. 2.1.306 starts connecting the server at
  start-up and answers `pending` until it has, so while every `kumochi` entry reads `pending` the
  task asks `mcp_status` again every `ASK_AGAIN` (100 ms), each time with a fresh id
  (`k-mcp-status-1`, `-2`, …), and only the latest ask's answer counts. A server still `pending`
  at `SERVER_WAIT`, a late, mistyped or error answer, an unknown or repeated id, a stream line,
  an ended stdout, no `kumochi` entry, or one neither `connected` nor `pending` fails the
  question with the plain error, unseeded. Nothing but `mcp_status` reaches
  stdin before the wait ends.
- **The check, after the seed:** `started` passes when init lists at least one server named
  exactly `kumochi`, every such entry `connected`, and exactly the `mcp__kumochi__*` names the
  launch allows: any other tool, built-in or from another server, refuses it. `InitFacts` keeps
  only init's `tools` and `mcp_servers`, and a missing one reads as empty, so agents, plugins,
  skills, commands, the key source and analytics may change from version to version without
  refusing anything, and a missing or mistyped field (`status: null`) gets the plain error. Every
  init gets the check; one that fails, a text or end line before one passed, or a control line
  at any time after the seed fails the question with the plain `ClaudeCodeFailed` ("Claude Code
  didn't start correctly. Update Claude Code or try again."). Nothing is remembered about the
  version: the next question launches again.
- **The gate** is pending, passed or failed, each read as one load. It starts pending, and only
  a passed start check passes it. Failure is terminal, so a pass that races a failure loses, and
  it wakes every wait on `AuditGate::failed`, which registers before it reads the state so no
  failure is missed. A tool already admitted isn't undone; a call still waiting for admission is
  refused. Failing it neither kills the child nor reports an error.
- **The stated limit:** the seed can reach the chosen model before init is checked, but no tool
  runs before the check.
- **The log:** a launch that didn't start correctly before its seed, and a failed check, are each logged as one fixed
  warning, with nothing Claude Code sent. So is a question that ends early any other way (its
  outcome's kind: `Deadline`, `Eof`, `Launch`, `Refused` or the stream failure's kind) and an
  error result line.
- **Every failure has a reason:** a question that ends on an error result, a broken stream or
  an early end without its own reason tells the shell `ClaudeCodeFailed`. The turn cap, and a run
  the coordinator ends itself (its deadline or its own limits), keep their own handling.

## MCP calls

A question's launch reaches Kumochi's tools only through its listener, and the brain decides every
call on its own loop (`runtime/claude/mcp.rs`). Claude Code's stdout never runs a tool.

1. **Authorize before the seed.** A round whose launch offers tools binds the launch to its
   `BuildKey` and sends `Note::Bind` with its frozen offer and the earlier of the launch's and the
   question's deadlines. The brain answers, with the effective deadline it also caps at the
   build's, only for a live launch of the
   connection's generation the lane holds and hasn't bound, and the run's current admitted build
   for that launch's thread and origin that offers every tool the launch does and has no launch yet
   (`Coordinator::mcp_bound`). Only then does the round ask for its send. A refused bind ends the round as a rebuild, and no answer
   by the launch's deadline fails it. A tool-free launch, a job's included, is bound to no build
   and takes no call.
2. **Dispatch.** The listener admitted the call before the mailbox, so the core checks again when
   the brain takes it out: a call nobody waits for starts nothing, and `Coordinator::mcp_call`
   refuses one whose launch lost its authority (below) as ended, and a tool the launch doesn't
   offer as not here, before anything is charged or replayed. Only then does a new key cost one of
   the run's 16 calls, and the call goes out as `Caller::Mcp`, whose build control the dispatcher
   checks again before the ledger sees the key. A refusal is answered at once. Arguments over
   16 KiB never reach the mailbox: the bridge and listener carry them only within the transport's
   512 KiB bound, the call carries `None`, and the dispatcher refuses it as `TooLarge` and keeps
   the key refused. Nothing over the cap reaches the core, the tool parser or a tool.
3. **Reply once.** A dispatched call waits; after every coordinator transition the brain takes its
   settled answer (`Coordinator::take_mcp_answer`), which for a write comes only with the store's
   acknowledgement. Text goes back as a text result, a `ToolError` as an error result. A call whose
   launch lost its authority, or whose listener stopped waiting, is let go unanswered, and an
   immediate answer, a ledger replay's included, leaves only while it's still authorized.
4. **One authority, one revocation.** A bound launch stands one of three ways: callable, pending
   or revoked. It's revoked unless it's the run's bound one for its current admitted build, its
   effective deadline is ahead, the build's control is live, the run isn't finishing and no source
   of the build is deleted or voided; otherwise it's as its gate says. Pending (bound, its start
   check still to pass) refuses work and replies as ended, charges nothing, records nothing and keeps the
   binding. `Coordinator::mcp_authorized(build, launch, tool)` is the one check, made wherever MCP
   work starts or content leaves the core: at dispatch, before the charge and the ledger, at
   settlement and on every reply. It holds only while callable and the tool is among those frozen
   at bind. Revocation is `revoke_mcp`: dropping the authority fails the launch's gate, so the
   listener releases nothing more, and that launch's own draws are interrupted by their host call
   ids. A step already issued settles; nothing more of theirs is submitted, and their answers can't
   reach the next launch. The core raises it in the transition that ends the binding: a new build
   or rebuild, a delete that voids a source, the run finishing, a `SetModel` or other input that
   cancels a held run, and every way the run leaves, before it's detached. `fence_mcp`, before
   every coordinator input and at dispatch, revokes for causes outside the core: a gate failed by
   the start check, a withdrawal, replacement or teardown, and the deadline. A revoked launch's waiter
   is let go by `settle_mcp`, which runs right after `Brain::handle`, `mcp_call` and
   `claude_reported`. ChatGPT's availability report (`availability_changed`) is the one direct
   coordinator input that doesn't, so a waiter revoked there goes at the next of those. Its gate
   failed already, so the listener releases nothing of it meanwhile.

```mermaid
sequenceDiagram
    participant L as listener
    participant B as brain loop
    participant C as coordinator
    participant S as store
    L->>B: McpCall { origin, tool, args, reply }
    B->>C: mcp_call(build, launch, key, tool, args)
    C-->>B: Committing (CommitCall to the store)
    S-->>B: CallCommitted
    B->>C: handle, then take_mcp_answer
    B-->>L: McpReply { text, error }
```

- **One schema set.** The foreground offer builds the trusted tool schemas once. The launch's
  listener and start check read that same immutable set; binding still checks the offered tool
  names against the admitted build. The seed never lists the tools: its first block is the
  instructions and one rule, that tools work only when called and records written in a reply are
  never drawn and end the answer. A pasted copy, with `draw`'s records examples under a name the
  model can't call, led Haiku to write drawings out as reply text.
- **The same draw.** The MCP list offers the model routes' `draw` schema and prompt, the screen
  surface and box targets included. A screen scene is stamped with the run's own picture, as a
  direct call's is, and the drawing system refuses it when the run sent no picture.
- **Bridge loss.** The listener keeps reading the authenticated pipe while a request waits for
  dispatch, a store acknowledgement, or a reply write. End of pipe fails the launch's existing
  audit gate, so the coordinator revokes its tool binding before handling the next input. An
  already issued drawing write can settle, but no later step or tool reply comes from that call.
  That covers a screen mark too: it was stamped with the run's own picture while the binding was
  live, and Show Screen off, a withdrawn picture or another display still clear it.
- **Stopped draws.** A draw that stopped part way answers with its committed steps and its typed
  failure as text, with `isError` true. The ledger keeps that per call key, so a replay of the
  key answers the same way.
