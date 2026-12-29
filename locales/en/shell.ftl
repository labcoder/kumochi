# The shell's text. Product names come from the constants file, never from here.

# Shell

status-connecting = Starting…
status-connected = Ready
status-reconnecting = Reconnecting…
status-failed = Can't reach Kumochi's background process.
status-output-unavailable = Couldn't confirm that speech stopped. Restart the app to reconnect.
status-store-full = No room in { $store }. Clear entries, then choose Retry.
status-busy = Your history is open in another session or program. Close it, then choose Retry.
credential-store-windows = Credential Manager
credential-store-macos = your keychain
credential-store-other = your key store
tray-menu-windows = the notification area menu
tray-menu-macos = the { $app } menu in the menu bar
tray-menu-other = the { $app } tray menu
action-retry = Retry
row-action = { $row }, { $action }
notice-pair = { $notice } { $detail }
action-stop = Stop
action-clear = Clear
action-quit = Quit
action-open-app = Open { $app }
action-quit-app = Quit { $app }
quit-question = Quit { $app }?
quit-working = Kumo is still working on a task. Quitting stops it, and the task shows as Interrupted. You can ask Kumo to carry on next time.
quit-suppress = Don't show this again
quit-cancel = Cancel
quit-save-failed = Couldn't save the preference. You can still quit.
update-question = Restart { $app } to update?
update-working = Kumo is still working on a task. Restarting stops it, and the task shows as Interrupted. You can ask Kumo to carry on once it's back.
update-unsent = A message you haven't sent won't be kept.
update-later = Later
update-restart = Restart
action-chat = Chat…

# Dock

dock-position = Dock position
dock-tooltip = { $app } · { $state }
# The position grid and tray reuse these captions for the nearest named position.
position-top-left = Top left
position-top-center = Top center
position-top-right = Top right
position-middle-left = Middle left
position-center = Center
position-middle-right = Middle right
position-bottom-left = Bottom left
position-bottom-center = Bottom center
position-bottom-right = Bottom right
dock-error = Check settings
dock-brain-error = Needs attention
kumo-ready = Ready
kumo-listening = Listening
kumo-speaking = Speaking
kumo-thinking = Thinking
kumo-working = Working
kumo-done = Done
kumo-needs-you = Needs you
kumo-failed = Something failed
kumo-no-speech = No speech detected
kumo-offline = Offline
kumo-quiet = Quiet
peek-voice-off = Voice off
peek-voice-configured = Voice on
peek-voice-not-installed = Voice not installed
peek-voice-unavailable = Voice unavailable
peek-hint = Hold { $keys } to speak, double tap to write
peek-hint-hold = Hold { $keys } to speak
peek-hint-write = Double tap { $keys } to write
keycap-ctrl = Ctrl
keycap-right-ctrl = Right Ctrl
keycap-alt = Alt
keycap-shift = Shift
keycap-right-shift = Right Shift
keycap-win = Win
keycap-right-win = Right Win
keycap-control = Control
keycap-right-control = Right Control
keycap-option = Option
keycap-command = Command
keycap-right-command = Right Command
keycap-join = +
keycap-function = F{ $number }
peek-shortcut-failed = { $app } can’t hear your shortcut.
peek-shortcut-not-granted = { $app } needs Input Monitoring.
peek-check-shortcut = Check your shortcut settings.
peek-check-connections = Check your connections.
peek-keyboard-open = Double-tap the shortcut, or choose Open { $app } in { $tray }.
peek-menu-open = Choose Open { $app } in { $tray }.
peek-keyboard-retry = Choose Retry in { $tray }.
peek-keyboard-escape = Choose Stop or Clear in { $tray }.
peek-speaking-escape = Speaking · Esc to stop
peek-store-full = No room in { $store }.
peek-busy = Your history is open in another session or program.
peek-failed-folder = Check your data folder's permissions.
# Windows, where the folder that stops the start is known. No closing period: a path ends them.
peek-failed-folder-rights = Check the permissions of { $folder }
peek-failed-folder-link = { $app } can't use a linked folder: { $folder }
peek-failed-store-retired = Keep the history folder and move it aside.
peek-failed-erase-owed = Finish erasing with a compatible build.
peek-reply-failed = The reply failed.
peek-reply-empty = No answer came back.
peek-reply-more = Click for the rest in Chat
peek-chatgpt-signed-out = ChatGPT is signed out.
peek-chatgpt-limit = Your ChatGPT plan is used up for now.
peek-anthropic-key-rejected = Anthropic turned my key down.
peek-anthropic-retention = This model needs 30-day data retention on.
peek-claude-signed-out = Claude Code is signed out.
peek-model-unavailable = This conversation’s model is unavailable.
peek-connection-needed = I need a connected model to answer.
peek-local-answering = { $model } on this computer is answering.
peek-task-running = Task still running
peek-hold-stops = Asking now stops { $task } · Esc cancels
peek-hold-stops-unnamed = Asking now stops the working task · Esc cancels
peek-example-task = Example task
peek-example-model = Example model
peek-pair = { $lead } · { $detail }
carry-perch-on = Drop on { $app }
carry-perch-untitled = Drop on this app

# Turns

recovery-sign-in = Sign in
dismiss-notice = Dismiss
chat-live-cut = Earlier streamed text isn't shown here.
chat-empty = Start a conversation.
chat-greeting-howto = Type below, or hold { $keys } to speak
chat-greeting-typing = Type a message below.
chat-fixture-engine = Fixture mode
chat-loading = Loading messages…
chat-history-failed = Couldn't load messages. Try again.
chat-loading-older = Loading earlier messages…
chat-loading-newer = Loading newer messages…
chat-page-failed = Couldn't load messages.
chat-older-failed = Couldn't load earlier messages.
chat-newer-failed = Couldn't load newer messages.
chat-try-again = Try again
chat-try-again-without-image = Try again without images
chat-ask-again = Ask again
chat-ask-again-without-image = Ask again without images
chat-sending = Sending…
chat-asked-again-below = Asked again below
chat-try-again-written-for-local = You wrote this for the model on this computer. Press Try again to send it to { $model }.
chat-ask-again-written-for-local = You wrote this for the model on this computer. Press Ask again to send it to { $model }.
chat-try-again-fell-back = I moved this one to the model on this computer. Press Try again to send it to { $model }.
chat-ask-again-fell-back = I moved this one to the model on this computer. Press Ask again to send it to { $model }.
chat-repeat-busy = Couldn't send this again. Try again in a moment.
chat-repeat-superseded = A newer message went first.
chat-repeat-refused = This one can't be sent again.
chat-repeat-model-unavailable = This thread's model isn't available. Pick another in Settings.
chat-unavailable = Conversation history is unavailable.
chat-latest = Latest ↓
chat-answering-latest = { $assistant } is answering ↓
chat-conversation = Conversation with { $assistant }
chat-ai-notice = Kumo is an AI and can make mistakes.
chat-today = Today
chat-yesterday = Yesterday
chat-message = { $speaker }: { $body }
chat-not-sent = Not sent
chat-not-delivered = Not delivered
chat-unknown-delivery = Something went wrong. { $assistant } may already have started on this.
chat-broke-off = The answer broke off.
chat-stopped = Stopped
chat-issue = Saved issue
chat-screen = Screen sharing note
chat-copy = Copy
chat-copy-code = Copy code
chat-diagram = Diagram
chat-show-code = Show code
chat-show-picture = Show picture
chat-expand = Expand
chat-collapse = Close
chat-video-play = Play video
chat-video-pause = Pause
chat-video-position = Position in the video
chat-video-missing = That file isn't there.
chat-video-not-a-file = Kumochi can't open that. The path is a folder or goes through a link.
chat-video-cant-play = Kumochi can't play that file. It may be damaged, or in a format this computer can't play.
chat-copied = Copied
chat-copy-failed = Couldn't copy
chat-copied-mark = ✓
chat-copy-mine = Copy your message
chat-copy-assistant = Copy { $assistant }’s message
chat-cause-chatgpt-signed-out = I’ve been signed out of ChatGPT.
chat-cause-chatgpt-unreachable = I couldn’t reach ChatGPT.
chat-cause-anthropic-unreachable = I couldn’t reach Anthropic.
chat-cause-claude-signed-out = I’ve been signed out of Claude Code.
chat-cause-live-budget-spent = I ran out of model requests for this run.
chat-open-connections = Open Connections
chat-no-model-title = I need a model to think with
chat-no-model-body = Connect a plan or a key and I’m good to go.
chat-plan-used-up-title = Your ChatGPT plan is used up for now
chat-plan-used-up-body = Wait for it to reset, or pick a model from another connection.
chat-pick-another-model = Pick another model
chat-open-link = Open link
chat-copy-link = Copy link
chat-load-preview = Load preview
chat-loading-preview = Loading preview…
chat-preview-unavailable = Preview unavailable
chat-link-refused = Only web and email links open from here.
chat-open-failed = Couldn't open the link.
chat-picture = Picture
chat-picture-described = Picture: { $description }

# The activity row: a turn's work, collapsed under its reply. It has no title (owner, 2 Dec);
# it names a call while it runs and counts what happened once it ends.
work-steps = { $count ->
    [one] 1 drawing step
   *[other] { $count } drawing steps
}
work-steps-unfinished = { $count ->
    [one] 1 drawing step, unfinished
   *[other] { $count } drawing steps, unfinished
}
work-calls = { $count ->
    [one] 1 tool call
   *[other] { $count } tool calls
}
work-errors = { $count ->
    [one] 1 ended in an error
   *[other] { $count } ended in an error
}
work-stopped = { $count ->
    [one] 1 stopped
   *[other] { $count } stopped
}
work-notes = { $count ->
    [one] 1 note
   *[other] { $count } notes
}
work-separator = {" · "}
work-draw = Drawing
work-draft-issue = Drafting an issue
work-search-history = Searching your chats
work-read-history = Reading your chats
work-list-tasks = Checking your tasks
work-other = Working
work-call = { $tool }: { $outcome }
work-running = running
work-done = done
work-error = ended in an error
work-call-stopped = stopped
turn-busy = Still answering earlier messages. Try again in a moment.
turn-not-sent = Not sent. Try again.
turn-not-sent-pictured = { turn-not-sent } { picture-not-kept }
turn-unsent-kept = Not sent. Your message is kept.
turn-delivery-unknown = Delivery unknown; check history.
turn-unsent-restore = Restore
turn-unsent-held = Restore the unsent message before sending another.
turn-already-sent = Already sent. Change it to send again.
turn-written-for-local = You wrote this for the model on this computer. Press Send again to send it to { $model }.
another-task-working = Another task is working. Wait for it to finish or stop it first.
turn-offline = Not sent: the background process isn't connected.
turn-too-long = That message is too long to send.
typed-screen-failed = Your screen couldn't be included. Nothing was sent.
typed-screen-working = Stop the task first to include your screen.
typed-screen-model = Your screen can't go to this model right now.
typed-screen-not-ready = Your screen isn't ready to include yet.
typed-screen-setting = Your screen can't be included until your screen setting is saved.
typed-screen-window = Your screen can't be included while Chat is open as a window.
typed-screen-image = Remove the image first to include your screen.
typed-screen-images = Remove the images first to include your screen.
typed-screen-recording = Your screen can't be included until you allow Screen Recording in Settings.
typed-screen-keys = Your screen can't be included until you allow Input Monitoring in Settings.
typed-screen-reopen = Your screen can't be included until you quit and reopen { $app }.
typed-screen-other = Your screen was added or removed as you sent. Check it, then send again. Nothing was sent.
typed-screen-removed = Your screen was removed from this message. To send it, include it again.
# The screen button by what it does, and its chip. Its note and a screen reader say the -ready line.
typed-screen-include = Include your screen
typed-screen-include-refused = Include your screen. macOS didn't allow the last screenshot.
typed-screen-chip = Your screen
typed-screen-remove = Don't include your screen
typed-screen-ready = When you send this message, one screenshot of your screen goes to { $model } with it.
typed-screen-ready-unsure = When you send this message, one screenshot of your screen goes with it.
# A press while the box holds attached images that can't go with it.
attach-not-ready = What you attached isn't ready to send yet. Nothing was sent.
attach-picking = Finish choosing an image first. Nothing was sent.
attach-choose = Choose an image, or continue without what's missing. Nothing was sent.
attach-other = What you attached changed as you sent. Check it, then send again. Nothing was sent.
attach-in-task = What you attached is waiting in this task. Open the task to send or remove it.
attach-working = Stop the task first to send what you attached.
# Why the box holds no image though one was attached. It stays until the user chooses.
attach-too-large = That image is over 25 MB. Choose a smaller one.
attach-not-an-image = That file isn't an image I can use. Choose a PNG, JPEG, GIF or WebP.
attach-too-many-pixels = That image has too many pixels. Choose one under 16 megapixels and 8,192 pixels a side.
attach-damaged = That image couldn't be read. It may be damaged. Choose another.
attach-missing = That file isn't there any more. Choose another.
attach-not-here = That file isn't stored on this computer. Download it or copy it here first.
attach-in-use = Another app is using that file. Close it there, then try again.
attach-denied = You don't have permission to open that file.
attach-busy = Another image is still being read. Try again in a moment.
attach-failed = The image couldn't be attached. Try again, or choose another.
attach-removed-changed = Image removed: a model or account changed. Choose it again to send it.
attach-removed-reconnected = Image removed: the background process disconnected. Choose it again to send it.
attach-removed-came-back = The image isn't attached any more. Choose it again to send it.
attach-several-removed-changed = Images removed: a model or account changed. Choose them again to send them.
attach-several-removed-reconnected = Images removed: the background process disconnected. Choose them again to send them.
attach-several-removed-came-back = The images aren't attached any more. Choose them again to send them.
# Which of several images couldn't be attached.
attach-file-why = { $file }: { $why }
attach-others-kept = The rest stayed attached.
# The picture button, by what it does or why it's off.
attach-open = Attach an image…
attach-another = Attach another image…
attach-off-offline = Attach an image, unavailable while the background process isn't connected
attach-off-model-unknown = Attach an image, unavailable until this chat's model is known
attach-off-no-model = Attach an image, unavailable until this chat has a model
attach-off-text-only = Attach an image, unavailable because images can't be sent to { $model }
attach-off-preparing = Attach an image, unavailable while an image is being prepared
attach-off-capturing = Attach an image, unavailable while a screenshot is being taken
attach-off-picking = Attach an image, unavailable while a file window is open
attach-off-screen = Attach an image, unavailable while this message includes your screen
attach-off-full = Attach an image, unavailable because a message can have up to { $count } images
# More files were chosen than the message has room for.
attach-cut = A message can have up to { $max } images. Only the first { $count } you chose were added.
# The system's file window: its title, for one image or several, and the name of its file types.
attach-window-title = Choose an image
attach-window-title-several = Choose images
attach-window-types = Images
attach-preparing = Preparing the image…
attach-remove = Remove { $file }
attach-stop = Stop preparing { $file }
attach-choose-again = Choose an image…
attach-continue = Continue without it
attach-continue-several = Continue without them
attach-hint = Write a message to send
# What a screen reader hears of the row of images, and of each one.
attach-images = Attached images
attach-ready = Image attached: { $file }. It goes to { $model } with your next typed message.
attach-ready-unsure = Image attached: { $file }. It goes with your next typed message.
attach-ready-several = Image { $at } of { $count } attached: { $file }. It goes to { $model } with your next typed message.
attach-ready-several-unsure = Image { $at } of { $count } attached: { $file }. It goes with your next typed message.
message-send = Send
message-send-asking = Send, unavailable until you answer the question above
message-send-picking = Send, unavailable while you choose an image
message-send-preparing = Send, unavailable until the image is ready
message-send-choose = Send, unavailable until you choose an image or continue without what's missing
message-send-model-unknown = Send, unavailable until this chat's model is known
message-send-no-words = Send, unavailable until you write a message
message-send-offline = Send, unavailable while the background process isn't connected
message-stop = Stop
message-offline = Not connected to the background process. Your message stays here.
message-hint = Message Kumo
# The message box's name and placeholder while a task is open, and while a new one is.
message-hint-task = Message { $task }
message-hint-new = Start a task
# Kumo's state word while a task is open: "Listening · Clouds deck".
kumo-state-task = { $state } · { $task }
message-talk-keys = Hold { $keys } to speak
task-replace-ask = { $task } is working. Sending this stops it.
task-replace-ask-unnamed = A task is working. Sending this stops it.
task-replace-not-now = Not now
task-replace-confirm = Send and stop it
task-carry-on = Carry on
task-carry-on-words = Carry on.
task-stopped = Stopped before it finished.
task-stopped-for-chat = Stopped when you asked in chat.
task-stopped-for-task = Stopped when you sent to { $task }.
# Kumo's line in its chat when the user's turn there stopped a working task: the task's title now,
# or the unnamed line once the task is deleted or not listed.
chat-task-stopped = { $task } stopped so I could answer.
chat-task-stopped-unnamed = A task stopped so I could answer.
# Only while the task's latest run is still the one that turn stopped.
chat-task-stopped-waiting = It's waiting in Tasks.
# Carry on's name for a screen reader when the task is named.
chat-task-stopped-carry-on = Carry on { $task }

# Tasks

threads-title = Tasks
action-threads = Tasks…
action-new-thread = New task
threads-search = Search tasks
threads-empty = No tasks yet. Start a new task.
threads-search-empty = No matching tasks.
thread-gone = This task is no longer available.
thread-select = Select a task to read its messages.
thread-cut = This message was shortened.
thread-older = Older messages
threads-close = Close
thread-user = You
thread-assistant = { $assistant }
thread-no-visual = I made a drawing here.
thread-drawing-shown = Drawing shown on screen
# A stored drawing shown again from a work row: one button per drawing, numbered when it has several.
thread-drawing-show = { $count ->
    [0] Show drawing
   *[other] Show drawing { $count }
}
thread-drawing-asking = Getting the drawing…
thread-drawing-cancel = Cancel
thread-drawing-hide = Hide drawing
thread-drawing-unavailable = Couldn't show that drawing.
thread-issue-title = Issue: { $title }

# Saved issue states never authorize a send without explicit confirmation.
issue-loading = Loading saved issue
issue-unavailable = Saved issue unavailable
issue-details-loading = Loading saved details…
issue-details-unavailable = The saved details aren't available in this view.
issue-read-only = Saved details stay unchanged. Filing requires your explicit confirmation.
issue-consent-title = File this issue on GitHub?
issue-consent-open = Review to file…
issue-dismiss = Dismiss
issue-check-again = Check again
issue-replacement = This saved destination or approval isn't usable. Dismiss this draft and ask for a replacement after connecting the intended account and repository. This draft won't be retargeted.
issue-list-repositories = Open GitHub in Settings and select Refresh to check this repository.
issue-connect-github = Connect GitHub in Settings to continue with this issue.
issue-sign-in-github = Sign in to GitHub again in Settings to continue with this issue.
issue-pending = Waiting for this action's result…
issue-queue-failed = The action wasn't queued. Try again when connected.
issue-action-unavailable = This action couldn't be completed. Review the saved details before trying again.
issue-review-pending = Saving a fresh review…
issue-review-not-saved = The review couldn't be saved. Nothing was sent to GitHub. Restore storage, then explicitly review again.
issue-review-capacity = Other reviews are open or finishing. Finish or cancel one, then review again.
issue-attempt-not-saved = The confirmed outcome couldn't be saved. GitHub may have received this issue. Do not file it again.
issue-refusal =
    { $reason ->
        [approval] The approval changed. Review the current saved details before trying again.
        [content] The saved details changed. Review them before trying again.
        [connection] GitHub isn't connected. Reconnect before trying again.
        [account] This draft belongs to another account. Dismiss it and ask for a replacement; it won't be retargeted.
        [repository] This draft's repository isn't available. Dismiss it and ask for a replacement; it won't be retargeted.
        [busy] This action isn't available right now. Try again after the current work finishes.
        [thread] This draft's thread is no longer available.
       *[unresolved] An earlier matching draft has an uncertain outcome. Resolve that draft before filing a replacement.
    }
issue-consent-consequence = Confirming asks to file this exact saved issue using the bound GitHub account and repository. GitHub will interpret mentions, links and Markdown in this text. A queued decision does not mean an issue was filed.
issue-consent-cancel = Cancel
issue-consent-confirm = File issue
issue-duplicate = More than one issue may exist on GitHub.
issue-repository-unbound = Not selected
issue-account-unbound = Not bound
issue-details =
    Repository: { $repo }
    Bound account: { $account }

    { $body }
issue-status-draft = Draft
issue-status-sending = Preparing or sending
issue-status-filed =
    Filed #{ $number }
    { $confirmation ->
        [user] Confirmed by you.
       *[remote] Confirmed by GitHub.
    }
    { $url }
issue-status-failed =
    Not filed. No issue was created by this attempt.
    { $reason ->
        [connection] GitHub wasn't connected.
        [permission] The account didn't have permission.
        [repository] The repository wasn't found.
        [content] GitHub refused the issue's content.
        [rate] GitHub required a wait before another attempt.
        [network] The connection failed before sending.
        [preflight] The check before sending couldn't complete safely.
        [interrupted] The attempt was interrupted before sending.
       *[rejected] GitHub refused the attempt.
    }
issue-status-unknown =
    Outcome unknown. An issue may already exist on GitHub.
    { $lookup ->
        [none] No matching issue was visible; it may still exist.
        [several] More than one issue matched.
        [failed] The lookup failed or was incomplete.
        [unplaced] Candidate #{ $number } is not confirmed as this issue.
            { $url }
       *[pending] No completed lookup is available.
    }
issue-status-discarded =
    { $risk ->
        [possible] Dismissed. An issue may already exist on GitHub.
       *[none] Dismissed
    }
threads-offline = Reconnect to load tasks.
threads-search-too-long = That search is too long to send.
threads-failed = Couldn't load tasks. Close this panel and open it again to retry.
tasks-loading = Loading tasks…
tasks-more = More tasks
tasks-previous = Previous tasks
tasks-page-failed = Couldn't load that page.
tasks-none = No tasks yet
tasks-none-line = Start one for anything you'd like kept apart from our chat.
tasks-no-match = Nothing matches “{ $words }”.
tasks-narrow = Too many matches. Add words to narrow the search.
# The Tasks tab's name while tasks need you, as a screen reader says it.
tasks-need-you = { $count ->
    [one] Tasks, 1 needs you
   *[other] Tasks, { $count } need you
}
tasks-group-needs-you = Needs you
tasks-group-working = Working
tasks-group-done = Done
tasks-group-earlier = Earlier
tasks-group-sleeping = Sleeping
tasks-one-at-a-time = One task works at a time.
tasks-thinking = Thinking
tasks-answering = Answering
tasks-show-sleeping = Show sleeping · { $count }
tasks-hide-sleeping = Hide
# At the list's foot while Sleeping is shown and this page holds none.
tasks-hide-sleeping-all = Hide sleeping
# The Tasks search field's placeholder; its accessible name is threads-search.
tasks-search = Search
# A Needs you card's reply field, named for its task.
tasks-reply = Reply to { $task }
# A task card's accessible name: its title, its state, then the line it shows.
tasks-card = { $task }, { $state }
tasks-card-line = { $task }, { $state }, { $line }
# A task open: back to the overview, and on to the next task that needs you.
tasks-all = All tasks
tasks-next = Next: { $task } ›
# Beside the open task's name and Rename; it asks first.
tasks-delete = Delete…
# Under an open task's state: the app it was started from. Over a new task's box: the app it will be
# linked to, beside the button that removes the link.
tasks-linked = Linked to { $app }
tasks-unlink = Remove link
# Under a Needs you card's reply field.
tasks-open-task = Open the task
# In a wide window: a card's cue that it opens its task, the sidebar's way back, and a count
# tile's accessible name.
tasks-open = Open
tasks-overview = Overview
tasks-tile = { $count }, { $state }
# A new task, before its first message names it.
tasks-new-ask = What's this one about?
tasks-new-line = I'll name it from your first message.
# A card's time: how long ago its task last moved.
tasks-ago-now = Now
tasks-ago-minutes = { $count } min
tasks-ago-hours = { $count } h
tasks-ago-days = { $count ->
    [one] Yesterday
   *[other] { $count } days
}
tasks-ago-weeks = { $count ->
    [one] 1 week
   *[other] { $count } weeks
}
thread-delete = Delete
thread-delete-title = Delete this task?
thread-delete-body = This removes the task and its drawings from Kumochi. Old copies may stay on this computer until cleanup can run. It can't remove issues you already filed on GitHub, or what your model provider keeps under its own terms.
thread-delete-cancel = Cancel
thread-deleting = Deleting…
thread-delete-failed = Couldn't delete the task. It's still here; try again.
# Beside a refused delete; it asks again.
thread-delete-again = Try again
thread-deletes-full = Wait for the other deletes to finish.
thread-delete-kumo = { $assistant } keeps a note that a task was deleted. Anything already in { $assistant }'s conversation stays, including names it used.
thread-delete-confirmation = { thread-delete-body } { thread-delete-kumo }
thread-deleted = You deleted a task.
action-back-to-kumo = Back to { $assistant }
action-switch-task = Switch to this task
action-rename-task = Rename
action-save-rename = Save
action-cancel-rename = Cancel
rename-empty = Enter a name.
rename-task-too-long = Use 80 characters or fewer.
rename-name-too-long = Use 24 characters or fewer.
rename-one-line = Use one line without control characters.
task-fallback = a task
task-focus = You're in: { $task }

# The panel's header

panel-chat = Chat
panel-sections = Sections
open-as-window = Open as window
back-to-dock = Back to the dock

# Settings

settings-title = Settings
action-settings = Settings…
settings-close = Close
settings-general = General
settings-accounts = Accounts
settings-connections = Connections
settings-models = Models
settings-models-chat = Chat
settings-models-chat-help = Kumo, and new tasks
settings-models-note = Kumo uses the Chat model, and every new task starts with it.
settings-local = On this computer
settings-local-note = Download a model through Ollama, or pick one from a server on this computer.
settings-local-address = Server address
settings-local-address-hint = On this computer only, like 127.0.0.1:11434
settings-local-address-wrong = Type an address on this computer, like 127.0.0.1:11434.
settings-local-find = Find models
settings-local-finding = Looking for models…
ollama-looking = Looking for Ollama…
ollama-unknown = Couldn’t confirm Ollama at this address.
ollama-install = Open Ollama. If you don’t have it, install it first.
ollama-get = Get Ollama
ollama-update = Update Ollama and try again.
ollama-update-for-downloads = Update Ollama to download models here.
ollama-stores = Ollama downloads and stores these models.
ollama-light = About 1.5 GB. Commercial use has limits.
ollama-license = LFM license
ollama-balanced = About 8 GB.
ollama-unavailable = { $app } can’t download this one yet.
ollama-untried = { $app } hasn’t tried this version.
ollama-download = Download
ollama-downloaded = Downloaded
ollama-use = Use for Chat
ollama-keep-open = You can close Settings. Keep { $app } open.
ollama-busy = One download at a time.
ollama-starting = Starting download…
ollama-progress = Downloading · { $words }%
ollama-checking = Checking model…
ollama-cancel = Cancel
ollama-cancelling = Cancelling…
ollama-cancelled = Cancelled
ollama-disk = Ollama ran out of disk space. Free up space and try again.
ollama-stopped = Ollama stopped answering. Open it and try again.
ollama-offline = Check your internet connection.
ollama-interrupted = The download stopped partway.
ollama-failed = The download couldn’t start.
ollama-lost = { $app } lost its connection. Look again to see if the download finished.
settings-local-pick = Pick a model to finish.
settings-local-no-models = That server lists no models. Add one to it, then try again.
settings-local-checking = Checking…
settings-local-ready = Ready
settings-local-gone = Your server doesn’t list this model now. Add it there, or pick another.
settings-local-check = Check again
settings-local-remove = Remove
settings-local-remote = Runs on Ollama’s servers, not on this computer.
settings-local-text-only = Reads text only.
settings-local-unavailable = { $model }, unavailable
settings-local-more = Your server has more models than are listed here.
settings-local-fits = Models that fit this computer’s memory
settings-local-memory-unknown = { $app } couldn’t check this computer’s memory, so it suggests the lightest model.
settings-local-best = { $model } · Recommended
settings-local-lighter = { $model } · Lighter
settings-local-light = LFM3-VL 2B
settings-local-light-used = Used about 2.7 GB of memory in our test.
settings-local-balanced = Gemma 4 12B
settings-local-balanced-used = Used about 8.3 GB of graphics memory in our test.
settings-local-strong = Inkling 2 Mini
settings-local-strong-used = Used about 13.8 GB of graphics memory in our test.
settings-local-untried-card = It fits on paper, but { $app } hasn’t tried it on a graphics card this size.
settings-local-untried-mac = It fits on paper, but { $app } hasn’t tried it on a Mac.
settings-local-not-listed = Not on your model server. Add it there to use it here.
settings-local-too-big = Bigger than this computer’s memory, so it can’t be picked here.
settings-local-too-big-saved = Bigger than this computer’s memory. It may be slow or not load.
settings-local-untested = { $app } hasn’t fully tested chat, pictures, pointing or drawing with these models.
settings-local-also = Other models
settings-local-switching = If you switch, the new model can’t read what you told the old one, and tasks you started with the old one need it back, or another model.
settings-local-use = To answer with this model, pick it next to Chat above. { $app } also uses it when your usual model can’t be reached or your plan runs out.
settings-local-pictures = Let this model see screenshots
settings-local-pictures-help = Screenshots go to this server. If you change the address or model, you’ll need to allow them again.
settings-local-pictures-text-only = This model reads text only.
settings-local-pictures-unknown = Your server hasn’t confirmed that this model can read screenshots.
settings-local-trust = { $app } can’t check which program answers at this address, or whether it passes your words on to another computer or service.
connection-chatgpt-plan = ChatGPT plan
connection-claude-plan = Via Claude Code
connection-empty = Not connected
connection-checking = Checking…
connection-connected = Connected
connection-failed = Failed
connection-check = Check connection
connection-disconnect = Disconnect
connection-disconnect-title = Disconnect this connection?
connection-disconnect-help = This connection will no longer be available here.
connection-needs-you = Settings, a connection needs you
connection-copy-failed = Couldn't copy the code. Try again.
github-waiting = GitHub connections are unavailable. Waiting for the brain.
github-signed-out = Signed out
github-removing = Removing saved sign-in…
github-removal-failed = Signed out. Couldn't remove the saved sign-in. Retry removal before connecting again.
github-not-durable = Signed out. Couldn't save the removal. Retry before restarting, or the saved sign-in may return.
github-requesting = Connecting to GitHub…
github-awaiting = Enter this code on GitHub
github-connected = Connected
github-not-installed = Install the GitHub App on your repositories, then sign out and connect again.
github-needs-sign-in = Sign in again to use this GitHub account.
github-not-verified = Saved sign-in, not verified
github-check-again = Check again
github-connect = Connect
github-sign-in-again = Sign in again
github-refresh = Refresh
github-sign-out = Sign out
github-timeout = GitHub sign-in timed out. Connect again when you're ready.
github-failure = Couldn't complete the GitHub operation. Try again.
github-offline = Couldn't reach GitHub. Check your connection, or try again later.
github-credentials = Couldn't access the saved GitHub sign-in. Try again.
github-refused = GitHub refused that operation. Check the connection and try again.
github-unavailable = GitHub connection controls aren't available in this build.
github-provider = GitHub
github-configuration = Connecting is unavailable until this build has a registered GitHub App client ID. No token or client secret can be entered here.
github-saving-default = Saving the default repository…
github-default-retained = Couldn't save the default repository. The previous default is unchanged. Try again.
github-default-repository = Default repository
github-choose-repository = Choose a repository
github-empty-repositories = No repositories are available. Refresh to check the GitHub App's repository access.
github-unlisted-repositories = Repositories haven't been listed yet. Select Refresh to check.
github-truncated-repositories = This list is incomplete. Refresh before choosing a default repository.
github-verification = Open GitHub verification
github-copy-code = Copy code
github-code-expired = This code is no longer available. Cancel and connect again for a new code.
github-canceling = Canceling GitHub sign-in…
github-refreshing = Refreshing repositories…
settings-voice = Voice
speak-answers-aloud = Speak answers aloud
speak-answers-help = Off shows answers as text
talk-back-busy = Finish or stop the current work, then try again.
settings-privacy = Privacy
settings-about = About
about-version = Version { $version }
about-help = Help
about-source = Source code
about-licenses = Licenses and notices
about-license = Kumochi
about-notices = Third-party notices
about-parakeet = Parakeet speech input
about-phonon = Phonon and Juniper voice
about-supertonic = Supertonic voice
about-lfm3-audio = LFM3-Audio voice
about-open-failed = Couldn't open that. Try again.
about-update-switch = Update automatically
about-update-switch-help = { $app } checks once a day for a newer version and downloads it. Nothing about you is sent.
about-update-check = Check for updates
about-update-retry = Try again
about-update-today = Up to date · checked today at { $when }
about-update-yesterday = Up to date · checked yesterday at { $when }
about-update-on = Up to date · checked { $when }
about-update-off = Updates are off. { $app } doesn't check or download.
about-update-get = Get the latest version ↗
update-repair = The last update didn't finish. Run Kumochi Setup again to repair it. Your chats and settings stay. Choose OK to open the download page.
about-update-failed = Couldn't check for updates
about-update-failed-help = You're offline, or the update check got no answer.
about-update-downloading = Downloading { $version } · { $percent }%
about-update-ready = { $app } { $version } is ready
about-update-ready-help = It installs the next time { $app } starts.
about-update-ready-off-help = Updates are off, so it installs only when you choose.
about-update-restart = Restart to update
about-update-install-failed = { $app } couldn't install { $version }. You're still on { $current }, and nothing of yours was changed.
about-update-install-again = It tries again the next time { $app } starts.
about-update-install-waits = It will wait for the next version.
about-update-cut = The download didn't finish. { $app } will try again tomorrow.
about-update-refused = The update didn't pass its check. { $version } wasn't installed. You're still on { $current }.
about-update-no-space = There isn't enough room on this disk to update. Free up some space; { $app } tries again the next time it starts.
about-update-no-place = { $app } can't update itself from this folder. Move it to your Applications folder and open it again, or get the latest version below.
stopped-unexpectedly = { $app } stopped unexpectedly.
report-problem = Report a problem
report-help = Opens an email draft with your { $app } version and system details. You choose whether to send it.
report-copy-address = Copy address
report-copy-details = Copy details
report-mail-failed = Couldn't open your mail app. Copy the address and details instead.
report-attach = You can attach a log or crash record yourself. Read it first.
report-subject = { $app } problem report
report-details =
    What happened?

    What did you expect?

    { $app } { $build }
    { $system ->
        [windows] Windows
        [macos] macOS
       *[other] { $system }
    } { $version } ({ $architecture })
model-search = Search models
model-choose = Choose a model
model-pick-another = Pick another
model-use-default = Use the default
model-checking = Checking this chat's model
model-thinking = Thinking
model-local = On this computer
model-changed = Now on { $model }
model-effort = { $model } · { $effort }
model-changed-default = Now on the default model
model-changed-local = Now on a model on this computer
chat-older-left-out = Your older messages don't fit any more, so Kumo answers without them. They stay here.
chat-local-slow = The model on this computer hasn't started answering yet. This can take several minutes.
chat-turns-left-out = This model can't see your earlier messages with the model on this computer. They stay here.
chat-fell-back = { $why } I moved this one to { $model } on this computer.
chat-fell-back-no-screen = { $why } I moved this one to { $model } on this computer, without your screenshot.
fell-back-sign-in-unusable = I couldn't use my ChatGPT sign-in.
fell-back-no-anthropic-key = I don't have an Anthropic key I can use.
fell-back-plan-unavailable = I can't use this ChatGPT plan right now.
fell-back-unreachable = I couldn't reach { $provider }.
fell-back-outage = { $provider } didn't take this message.
fell-back-not-working = { $provider } isn't working right now.
fell-back-unavailable = { $provider } wasn't available.
effort-low = Low
effort-medium = Medium
effort-high = High
effort-xhigh = Extra high
effort-max = Max
effort-provider-default = Provider default
privacy-stays = It all stays here
privacy-stays-help = { $app } keeps your chat, tasks and drawings on this computer. Screenshots aren't saved with them.
privacy-leaves = What leaves
privacy-leaves-help = Only what you send to the services you connected. { $app } sends a screenshot only to the model you're using.
privacy-local-screenshots = Screenshots you share with { $model } go to { $address } on this computer. The server can keep them or pass them on.
privacy-tracking = No tracking
privacy-tracking-help = { $app } sends no analytics or telemetry about you.
privacy-files = Your files
privacy-files-help = See everything { $app } has saved.
privacy-open-folder = Open folder
privacy-folder-failed = Couldn't open the folder. Try again.
voice-speech-input = Speech input
voice-spoken-replies = Spoken replies
voice-spoken-playback-unavailable = Spoken replies need an available audio output.
voice-spoken-playback-failed = Couldn't play this reply aloud.
voice-spoken-replies-model = Phonon 31M (Q8) · Juniper · 65 MB
voice-spoken-replies-install = Install spoken replies
voice-spoken-replies-install-help = The first install turns on Speak answers aloud if you haven't saved a preference. An unchecked box on its own doesn't save an Off choice.
voice-spoken-replies-install-accessible = { voice-spoken-replies-install }. Downloads about 65 MB. { voice-spoken-playback-unavailable } { voice-spoken-replies-install-help }
voice-spoken-replies-retry = Retry spoken replies setup
voice-spoken-replies-retry-accessible = { voice-spoken-replies-retry }. May download about 65 MB again. { voice-spoken-playback-unavailable } { voice-spoken-replies-install-help }
voice-spoken-replies-unknown = Spoken replies status unavailable
voice-spoken-replies-verifying = Verifying spoken replies…
voice-spoken-replies-downloading = Downloading spoken replies…
voice-spoken-replies-loading = Loading or stopping spoken replies…
voice-spoken-replies-restart-required = Spoken replies unavailable. Restart the app.
voice-spoken-replies-restart-to-hear = Spoken replies are installed. Restart Kumochi to hear answers.
voice-spoken-replies-installed-failed = Installed · spoken replies unavailable
voice-spoken-replies-not-installed-failed = Not installed · spoken replies unavailable
voice-idle-policy = Unload speech input when idle
voice-use = Use voice
voice-use-help = Off sticks to text. Downloads stay.
voice-input-unsupported = Speech input isn’t available in this build.
voice-replies-unsupported = Spoken replies aren’t available in this build.
voice-microphone-unsupported = Microphone access isn’t available in this build.
voice-saved-only = Your saved voice settings stay the same.
voice-hearing-you = Hearing you
voice-talking-back = Talking back
voice-remove-model = Remove model
# A model row's install and remove buttons in NativeShell Settings.
# Their accessible names combine the verb and the model through row-action.
voice-install = Install
voice-remove = Remove
voice-download-offline = Connect to the internet to download this model.
voice-microphone = Microphone
voice-microphone-help = Which one Kumo hears
voice-microphone-default = System default
voice-microphone-unknown = Microphone access could not be checked.
voice-microphone-unasked = Kumochi hasn’t asked for microphone access yet. You can allow it in Settings → Privacy.
voice-microphone-unavailable = No microphone available
voice-microphone-blocked = Microphone access is blocked.
voice-microphone-selected-unavailable = Not connected, so Kumo uses the default.
voice-microphone-action-failed = The microphone action could not be completed.
voice-microphone-open-windows-settings = Open Windows microphone settings
voice-microphone-open-system-settings = Open System Settings
voice-kumo = Kumo’s voice
voice-juniper = Juniper
voice-supertonic = Supertonic
voice-language = Voice language
voice-language-help = Pick the language your answers are in. This changes the voice, not the words.
voice-language-missing = Answers stay as text until you install the voice for this language.
voice-language-english = English
voice-language-spanish = Español
voice-language-french = Français
voice-language-brazilian-portuguese = Português (Brasil)
voice-other-languages = Talking back in other languages
voice-other-languages-spoken = Spanish, French and Portuguese
voice-supertonic-name = Supertonic 3 (int8)
voice-graphics-card = Graphics card voice
voice-graphics-card-does = A more natural voice
voice-graphics-card-name = LFM3-Audio 2B (Q4_K_M)
voice-runtime-package = Microsoft Visual C++ Redistributable (x64)
# The card is full, so the smaller voice speaks until there's room.
voice-graphics-card-waiting = Installed · waiting for graphics memory
voice-graphics-card-failed = Installed · not in use
# The card that ran it is gone, but its files are still here to remove.
voice-graphics-card-unfit = Can’t run on this graphics card
voice-graphics-card-restart = Graphics card voice unavailable. Restart the app.
voice-lfm3-audio = LFM3-Audio
voice-play = Play
voice-stop-preview = Stop
voice-preview-failed = The voice preview could not play.
voice-free-memory = Free memory when idle
voice-free-memory-help = Keep loaded for the fastest replies
voice-local-note = Voice runs on this computer. Only your words go to the model, as text.
voice-idle-kept = Keep loaded
voice-idle-15m = After 15 minutes
voice-idle-1h = After an hour
voice-idle-help = This preference applies when speech input is installed. It doesn't start recording or change spoken replies.
voice-status-unknown = Speech input status unavailable
voice-not-installed = Not installed
voice-verifying = Verifying speech input…
voice-downloading = Downloading speech input…
voice-loading = Loading or stopping speech input…
voice-ready = Installed · ready
voice-unloaded = Installed · unloaded
hold-preparing = Preparing speech input…
hold-to-talk = Hold to talk
hold-to-talk-help = Hold left Ctrl+Alt to speak, then release to send. Requires an installed speech input model.
hold-disabled = Hold to talk is off. Turn it on in Settings → Voice.
hold-listening = Listening…
hold-near-limit = Release soon. The microphone stops at 60 seconds.
hold-stopping = Stopping microphone…
hold-transcribing = Transcribing…
hold-thinking = Thinking…
hold-empty = No speech detected. Try again.
hold-cancelled = Speech input cancelled.
hold-unavailable = Speech input unavailable. Restart the app if the microphone stays active.
hold-microphone-unavailable = Microphone unavailable. Check microphone access and your input device, then try again.
hold-unconfirmed = Replies stay paused until the microphone is confirmed closed.
hold-failed = Speech input failed. Try again.
hold-no-connection = No account is ready to answer. Open Settings → Connections to check or connect one.
hold-lost = Not sent. Hold to try again.
hold-lost-restored = Not sent. Your words are in the box.
picture-not-kept = The picture wasn't kept.
hold-lost-pictured = { hold-lost } { picture-not-kept }
hold-lost-restored-pictured = { hold-lost-restored } { picture-not-kept }
screen-not-included-model = Screen not included: screen sharing isn't available with this model
screen-not-included-not-ready = Screen not included: the screen wasn't ready
screen-not-included-nothing-there = Screen not included: nothing under the pointer
screen-not-included-cant-share = Screen not included: that window can't be shared
screen-not-included-unreadable = Screen not included: something is drawn over the window under your pointer, so I couldn't tell which one you meant
screen-not-included-too-large = Screen not included: the window image was too large
screen-not-included-changed = Screen not included: the window changed
screen-not-included-mirrored = Screen not included: screenshots don't work on a mirrored display yet
screen-not-included-not-permitted = Screen not included: { $app } isn't allowed to record the screen
screen-not-included-turned-off = Screen not included: you turned screen sharing off
screen-history-attached = A screenshot of the window under your pointer may have been sent with this message. { $app } does not save the image in chat history.
show-screen = { $assistant } can see what you see
show-screen-save-only = The shortcut can’t take or send screenshots in this session. The setting saves your choice, which may apply after a restart.
nsh-show-screen-help = With screen sharing on, releasing the talk shortcut can send one screenshot of the display under your pointer with your words to your selected model, if it supports screenshots. If you use Claude Code, its local process handles the image and may keep a copy. The image isn’t saved in chat history.
show-screen-help = When you let go of the shortcut, { $app } sends one screenshot of the screen your pointer is on, as it is, with your words to the model you're using. It sends it nowhere else and keeps no copy once the answer is done.
# Shown instead of show-screen-help only while the screen offer goes to Claude Code.
show-screen-help-claude-code = { $app } passes the picture to Claude Code on standard input, not on the command line, and does not save the image in chat history. It gives each question a private temporary folder and tries to remove it after the process stops. Cleanup can be delayed or fail. { $app } cannot guarantee what copies Claude Code or its provider retains.
show-screen-changed = Screen not included: the display changed
screen-not-included-picture-too-large = Screen not included: the screenshot was too large
screen-history-changed = Screen not included: it changed while the screenshot was being taken
# An unavailable offer doesn't identify a model.
screen-note-cant = Hold to talk can't include a screenshot right now.
screen-note-can = At this point, holding to talk could send a screenshot to { $model }.
marks-skipped = Marks skipped: your screen may have changed
saved-drawing-rejected = A saved drawing couldn't be shown.
# macOS Screen Recording access, asked for only from a press in the app's own window.
screen-access-title = Screen Recording
screen-access-explain = When you ask to share your screen, { $app } can include one screenshot with your request. macOS needs your permission first.
screen-access-request = Request Screen Recording access
screen-access-forward = This window needs to be in front first. Press the button again once it is.
screen-access-pending = macOS asks only once each time { $app } opens, so turn on { $app } in Screen Recording settings instead. Screen capture stays off until you do. If access still doesn't show after you allow it, quit and reopen { $app }.
screen-access-open-settings = Open Screen Recording settings
screen-access-path = System Settings → Privacy & Security → Screen & System Audio Recording (or Screen Recording if that's the label shown)
screen-access-granted = macOS allows Screen Recording for this app.
# macOS shows this when the app first asks for microphone access. One plain line: the Mac bundle
# task copies it as is.
mac-microphone-usage = Kumo uses your microphone when you check it or hold to talk.
show-screen-history = A screenshot of your screen may have been sent with this message. { $app } does not save the image in chat history.
image-history = What you attached to this message may have been sent. { $app } does not save images in chat history.
voice-restart-required = Speech input unavailable. Restart the app.
voice-installed-failed = Installed · speech input unavailable
voice-not-installed-failed = Not installed · speech input unavailable
voice-default-model = Parakeet TDT 0.6B v3 · int8
voice-speech-to-text = Speech to text
# A ready model's status in its one-line Settings row.
voice-installed = Installed
voice-juniper-voice = Juniper’s voice
# The spoken replies model's name for screen readers, beside its line that gives the size.
voice-spoken-replies-name = Phonon 31M (Q8) · Juniper
# A voice model's Settings line: what it does, its status, and its download size.
voice-model-line = { $does } · { $status } · { $megabytes } MB
voice-install-model = Install model
voice-retry-model = Retry setup
voice-load-model = Load model
voice-cancel-setup = Cancel voice setup
voice-cancel-help = Applies to pending setup for all voice features. Some loading or finishing work cannot be stopped. Installed files are kept.
voice-cancel-accessible = { voice-cancel-setup }. { voice-cancel-help }
# What a voice model's Settings line says until Kumochi answers the button that was pressed.
voice-starting = Starting setup…
voice-reloading = Loading…
voice-cancelling = Cancelling…
voice-removing = Removing…
voice-request-pending = Waiting for the request answer…
settings-assistant-name = Assistant's name
settings-user-name = Your name
settings-user-name-help = Leave blank to unset.
# NativeShell's General rows, as Paper words them.
settings-kumo-name = Kumo’s name
settings-user-name-hint = Leave it blank if you like
settings-help-instructions = How { $assistant } should help
settings-help-instructions-hint = Anything you want { $assistant } to keep in mind, like a language or a tone. Chat requests only.
settings-help-count = { $count } of { $max } characters
settings-help-empty = Type something, or clear the box.
settings-help-too-long = Use { $max } characters or fewer.
settings-help-control = Use plain text, without control characters.
settings-bar-position = Bar position
settings-bar-position-help = Or drag it along any edge
settings-bar-position-custom = Custom position
settings-bar-position-nearest = Nearest: { $position }
settings-show-in-taskbar = Show in the taskbar
settings-taskbar-help = This setting doesn’t change the tray icon
settings-taskbar-unavailable = This setting is unavailable right now.
settings-save-help = Press Enter, Tab, or click outside a name field to save it.
settings-field-saved = Saved
settings-field-unsaved = Unsaved
settings-version = Version and build
settings-copy-build = Copy version and build
appearance = Appearance
appearance-look = Theme
appearance-look-help = Match system follows your system’s light or dark setting
appearance-system = Match system
appearance-dusk = Dusk
appearance-day = Day
appearance-backdrop = Backdrop
appearance-backdrop-help = What Kumo’s panels are made of
appearance-backdrop-note = Blurred softens whatever is behind Kumo. Solid lets nothing through.
appearance-blurred = Blurred
appearance-solid = Solid
appearance-glass = Glass
appearance-width = Panel width
appearance-width-help = How wide { $assistant } opens from the bar
appearance-width-small = Small
appearance-width-medium = Medium
appearance-width-large = Large
appearance-kumo-style = Kumo
appearance-kumo-current = Current
appearance-kumo-relief = Relief
appearance-kumo-solid = Solid
appearance-kumo-cotton = Cotton
appearance-kumo-cotton-outline = Cotton with outline
appearance-kumo-rate = Kumo’s frame rate
appearance-kumo-rate-help = Balanced draws every refresh when Kumo has your attention, about 30 otherwise
appearance-kumo-balanced = Balanced
appearance-kumo-uncapped = Uncapped
appearance-not-saved = The appearance change wasn't saved.
settings-position-unavailable = Couldn't move the dock.
settings-taskbar = Also show { $app } in the taskbar
taskbar-add-failed = Couldn't add to the taskbar.
taskbar-remove-failed = Couldn't remove the taskbar button.
taskbar-unconfirmed = Couldn't confirm the taskbar change.
settings-max-frame-rate = Max frame rate
settings-max-frame-rate-help = Limits how fast drawings on your screen animate. { $assistant } has his own setting.
settings-frame-rate-automatic = Automatic
settings-frame-rate-now = Drawing at { $fps } frames a second on this display.
settings-default-model = Model
settings-model-on-connection = { $model } ({ $connection })
settings-models-not-listed = No models listed yet. Connect an account to choose one.
settings-saving = Saving…
settings-working-quit-warning = Ask before quitting during a task
settings-working-quit-warning-help = Quitting interrupts the task.
# The sign-in switch speaks of the system's own setting: Startup apps on Windows, Login Items on a Mac.
settings-open-at-login-windows = Open when Windows starts
settings-open-at-login-macos = Open at login
settings-open-at-login-help = Starts { $app } when you sign in
settings-login-refused-windows = Windows said no to that one.
settings-login-refused-macos = macOS said no to that one.
settings-login-startup-apps = Turned off in Task Manager's Startup apps. Turn it back on there.
settings-login-items = Off in System Settings, under Login Items. Turn it on there.
settings-login-unread-windows = Couldn't read this from Windows.
settings-login-unread-macos = Couldn't read this from macOS.
settings-cancel-quit = Cancel Quit
settings-choose = Choose one
settings-offline = Reconnect to change settings.
rename-busy = The assistant's name is still saving. Try again in a moment.
settings-unavailable = Couldn't send that change. Try again in a moment.
settings-not-saved = Settings not saved
# In place of a row's description; the reason is in its tooltip.
settings-row-not-saved = Not saved. Try again.
error-settings-refused = Couldn't save that setting. Try again.
error-config-unreadable = Your settings file can't be read, so changes aren't saved. Repair or delete config.toml, then restart.

# Delete everything

erase-group = Your data
erase-title = Delete everything
erase-row-help = Remove this profile’s data from this computer.
erase-open = Delete…
erase-confirm-title = Delete everything in this profile?
erase-scope-history = { $assistant }’s chat, every task, and all their messages and drawings
erase-scope-connections = This profile’s saved connections, keys and Claude Code sign-in folder on this computer.
erase-scope-settings = Your settings and options, including the names you chose
erase-scope-logs = { $app }’s diagnostic logs
erase-outside = This won’t delete anything already sent to a provider, issues filed on GitHub, or exports and other files saved outside this profile. It won’t close your provider accounts or revoke your API keys.
erase-models-choice = Also remove downloaded voice models
erase-models-help = Leave unchecked to keep fully installed voice models.
erase-models-retry-help = Leave unchecked to try again with the choice you made before.
erase-warning = This can’t be undone. Deletion can continue offline. You won’t be able to use this profile again until deletion finishes. { $app } will restart. If it doesn’t reopen, open it again.
erase-cancel = Cancel
erase-offline = Connect to the background process to delete this profile.
erase-in-use = Wait for the current operation to finish before deleting this profile.
erase-local-busy = The request wasn’t sent. Wait for the current operation to finish.
erase-unsent = Couldn’t send the request to the background process.
erase-requesting = Requesting deletion…
erase-close = Close
erase-busy = Nothing was deleted, because this profile is in use. Stop any answer that’s still running, or wait for the current work to finish. Then reopen { $app } to request deletion again.
erase-failed = Couldn’t start deleting this profile. Nothing was deleted.
erase-settings-unreadable = { $app } couldn’t read this profile’s settings, so it can’t tell which voice models to keep. Nothing was deleted. Reopen { $app }, then delete again with “{ erase-models-choice }” ticked.
erase-too-old = This profile was made by an older version of { $app } and can't be erased, so nothing was deleted. Start a fresh profile instead.
erase-old-help = Starting fresh leaves the old profile and its saved sign-ins in place. Deleting the new profile can stop on those sign-ins too.
erase-old-guide = How to start a fresh profile (opens in browser)
erase-erasing = Deleting…
erase-owed = You can’t use this profile until deletion finishes. Closing this window quits { $app }, and deletion continues the next time you open it.
erase-incomplete = Couldn’t finish deleting this profile.
erase-remaining = Still to clear or verify:
erase-rem-history = Chats, tasks and drawings
erase-rem-connections = Saved connections and keys
erase-rem-claude = Claude Code sign-in folder
erase-rem-settings = Settings and names
erase-rem-logs = Diagnostic logs
erase-rem-models = Downloaded voice models
erase-rem-other = Other profile files
erase-connections-help = A saved sign-in may belong to another profile. If { $app } can’t tell, it leaves the sign-in alone. You may return to this page every time you open the app. Only remove a sign-in yourself if you know it’s yours. If you’re unsure, leave it in place.
erase-connections-guide = What to do about remaining sign-ins (opens in browser)
erase-try-again = Try again
erase-retry-pending = Requesting another deletion attempt…
erase-maint-busy = Another deletion attempt couldn’t start. This profile’s deletion is still pending.
erase-opening = Opening the new profile…
erase-complete = This profile’s local data was deleted.
clear-chat-title = Clear { $assistant }’s chat
clear-chat-open = Clear…
clear-chat-help = Deletes every message in { $assistant }’s chat. Tasks stay. Old copies may stay on this computer until cleanup can run.
clear-chat-ask = Clear { $assistant }’s chat?
clear-chat-outside = What you already sent to a model stays with that service. This can’t be undone.
clear-chat-confirm = Clear chat
clear-chat-clearing = Clearing…
clear-chat-done = { $assistant }’s chat was cleared.
clear-chat-remnants-stay = { $assistant }’s chat was cleared. Old copies stay on this computer until cleanup can run.
history-cleanup-pending = Old copies of deleted history stay on this computer until cleanup can run.
clear-chat-busy = Nothing was cleared. Try again once the current work has finished.
clear-chat-failed = Couldn’t clear the chat. Try again.
clear-chat-offline = Connect to the background process to clear the chat.
erase-others-left = { $count ->
    [one] 1 other { $app } sign-in entry was left in { $store }. This profile didn't create it, so it wasn't touched. It may belong to another copy of { $app } or an earlier install.
   *[other] { $count } other { $app } sign-in entries were left in { $store }. This profile didn't create them, so they weren't touched. They may belong to another copy of { $app } or an earlier install.
}

# Onboarding

onboarding-title = Welcome to { $app }
onboarding-language = Language
onboarding-english = English
onboarding-back = Back
onboarding-greeting = Hi, I’m { $assistant }
onboarding-greeting-help = You can give me a different name if you like.
onboarding-close = Finish later
onboarding-continue = Continue
# { $name } marks where the name input sits; text may come before or after it.
onboarding-welcome = Hi, I'm { $name }
onboarding-welcome-help = Call me something else if you like. You can change it later in Settings.
onboarding-user = What should { $assistant } call you?
onboarding-user-help = Optional. It's sent to the model you chat with, so { $assistant } can use it.
onboarding-accounts = Connect an account for { $assistant }
onboarding-accounts-help = Connect now or later in Settings.
onboarding-not-now = Not now
onboarding-plan = You're using your ChatGPT plan
# { $keys } marks where the shortcut's keys sit; text may come before or after them.
onboarding-shortcut = Double-tap { $keys } to chat with { $assistant }
onboarding-shortcut-help = Try it now: two quick presses of both keys open a typing box under the dock.
onboarding-finish = Finish
onboarding-your-name = Your name
onboarding-connect = Connect
onboarding-connect-help = Connect an account here, or continue and connect later in Settings.
onboarding-permissions = Permissions
onboarding-permissions-help = Allow what you want to use now, or change these permissions later in Settings.
onboarding-shortcut-title = Shortcut
onboarding-voice = Voice
onboarding-voice-help = Optional. Choose how you talk with { $assistant }. Voice models are set up or removed in Settings.
onboarding-voice-unavailable = You can continue with text. Voice setup isn’t available in this build.
onboarding-voice-check = Check microphone
onboarding-voice-check-help = Checks your microphone without saving or sending audio.
onboarding-voice-check-stop = Stop
onboarding-voice-heard = { $assistant } hears you
onboarding-voice-check-busy = The microphone is busy. Try again in a moment.
onboarding-ready = You’re ready
onboarding-ready-help = Open the dock to start a conversation. You can change these choices in Settings. { chat-ai-notice }
onboarding-tour = Take a short tour
# The short tour's tips, shown together on Welcome's last page.
tour-home = I live in the dock, the short line on your screen. Point at it to see me.
tour-more = My card there has Chat, Tasks and Settings.
tour-shortcut = You can check or change your shortcut in Settings.
onboarding-progress = Step { $current } of { $total }
onboarding-save-refused = Couldn't save onboarding progress. Try again.
onboarding-screen-notice = Screen sharing
onboarding-screen-privacy = You can turn screen sharing off in Settings → Privacy.
shortcut-keys = left Ctrl + left Alt
shortcut-section = Shortcut
shortcut-capture = Press to set
shortcut-try = Try it here
shortcut-save = Save shortcut
shortcut-unsaved = Not saved: { $keys }
shortcut-save-replaces = Once saved, this is your shortcut in every app. Choose Restore default to switch back.
shortcut-restore = Restore default
shortcut-pass-through = Other apps can still respond to these keys.
shortcut-instructions = Press at least two non-typing keys together, then release them. Press Esc to cancel.
shortcut-practice = Hold and release the shortcut, or tap it twice. This won’t open chat, record audio, or take a screenshot.
shortcut-refused = That combination isn’t supported. Try sided modifiers, with an optional function key pressed last.
shortcut-cancelled = Shortcut entry ended. Press the button to try again.
shortcut-unavailable = The shortcut listener is unavailable.
shortcut-not-granted = Turn on { $app } in Privacy & Security › Input Monitoring, then quit and reopen { $app }.
shortcut-allow = Allow Input Monitoring…
shortcut-show-settings = Show System Settings
shortcut-not-now = Not now

# A permission row in Settings › Privacy: the permission's name as System Settings shows it, what
# it's for, and where it lives. The path is always shown when System Settings is involved, since an
# opened link proves only that something handled it.
grant-keys = Input Monitoring
grant-keys-purpose = Lets { $app } hear the talk shortcut while you're in another app.
grant-keys-path = It's in System Settings › Privacy & Security › Input Monitoring.
# What a screen reader hears when the permission turns on while its row shows.
grant-keys-allowed = Input Monitoring allowed
grant-microphone-purpose = Lets { $app } hear you when you hold to talk or check your microphone. The check doesn’t save or send audio.
grant-microphone-path = It's in System Settings › Privacy & Security › Microphone.
grant-microphone-allowed = Microphone allowed
# The permission to read and use other apps. Nothing uses it yet, so its row has its own name, and
# its path names the pane as this version of macOS does.
grant-control = Other apps
grant-control-purpose = macOS asks before an app may read and use other apps. { $app } doesn't do that yet, so this can stay off.
grant-control-path-accessibility = It's in System Settings › Privacy & Security › Accessibility.
grant-control-path-device = It's in System Settings › Privacy & Security › Device Control and Data Access.
grant-control-path-override = It's in System Settings › Privacy & Security › System & App Protection Override.
grant-control-allowed = Access to other apps allowed
# Screen Recording, for the one screenshot a hold or a typed message can include.
grant-screen = Screen Recording
grant-screen-purpose = Lets { $app } take a screenshot when you send one with a hold or a message.
grant-screen-path = It's in System Settings › Privacy & Security › Screen & System Audio Recording.
grant-screen-allowed = Screen Recording allowed
grant-unchecked = { $app } couldn't check this.
grant-off = Off
# Off, after it was asked for since { $app } opened; off, after it was on since then; and on for
# some apps only, which a screen reader also hears when it turns on that way.
grant-asked = Requested. It's still off in System Settings.
grant-lost = Turned off while { $app } was open.
grant-limited = Limited to the apps you chose in System Settings.
grant-question = Answer macOS's question.
grant-finish = Finish in System Settings.
grant-allowed = Allowed
grant-reopen = Allowed. Quit and reopen { $app } to use it.
grant-screen-refused = macOS didn't allow the last screenshot. Turn on Screen Recording in System Settings. If it's already on, quit and reopen { $app }.
grant-allow = Allow
grant-open-settings = Open Settings
grant-check-again = Check again
grant-ask-macos = Ask macOS instead
# The helper beside System Settings, for a pane with a list Kumochi can be added to, and for one
# with a switch only.
grant-helper-list = Turn on { $app } in the list. If it isn't there, add it with +.
grant-helper-tile = Turn on { $app } in the list. If it isn't there, drag it in or add it with +.
grant-drag-app = Drag { $app }
grant-helper-switch = Turn on { $app } in the list.
# For a pane where macOS has the person add the app and then choose what it may use.
grant-helper-choose = Press +, pick { $app }, then choose which apps it may use.
grant-helper-password = macOS may ask for Touch ID or your password.
shortcut-unwired = This build of { $app } doesn’t listen for a shortcut yet.
shortcut-old-value = The saved combination isn’t supported. The profile uses the default choice.
shortcut-voice-over = VoiceOver also uses Control + Option, so these keys start VoiceOver commands while it’s on. Choose Restore default to use { $keys } instead.
shortcut-escape-start = With these keys, pressing Esc to cancel can also open Start.
shortcut-escape-force-quit = With these keys, pressing Esc to cancel can also open Force Quit.
shortcut-unverified = This profile’s shortcut couldn’t be verified. No shortcut is active.
shortcut-saving = Saving shortcut…
shortcut-not-saved = The shortcut wasn’t saved.
shortcut-held = Hold detected.
shortcut-double-tap = Double tap detected.
shortcut-tap-to-type = Double-tap to type
shortcut-left-ctrl = Left Ctrl
shortcut-right-ctrl = Right Ctrl
shortcut-left-alt = Left Alt
shortcut-left-shift = Left Shift
shortcut-right-shift = Right Shift
shortcut-left-win = Left Windows
shortcut-right-win = Right Windows
shortcut-left-control = Left Control
shortcut-right-control = Right Control
shortcut-left-option = Left Option
shortcut-left-command = Left Command
shortcut-right-command = Right Command

# ChatGPT accounts

accounts-provider = ChatGPT
accounts-waiting = Waiting for account status…
accounts-offline = Reconnect to manage your ChatGPT account.
accounts-use-plan = Use your ChatGPT plan
accounts-continue = Continue with ChatGPT
accounts-signed-out = Signed out on this computer
accounts-signing-in = Finish signing in with your browser
accounts-replace-help = Opening again replaces this sign-in attempt.
accounts-cancel = Cancel
accounts-open-again = Open again
accounts-busy = Account in use by another copy of the app
accounts-busy-help = Close the other copy of the app, then try again.
accounts-try-again = Try again
accounts-check-again = Check again
accounts-saved-sign-in-recovered = Saved sign-in recovered
accounts-load-models = Load models
accounts-load-models-help = Load models contacts ChatGPT to get the models your plan can use.
accounts-checking-saved-sign-in = Checking the saved sign-in on this computer
accounts-saved-sign-in-missing = Part of the saved sign-in wasn't found
-accounts-missing-next-step =
    You can't reconnect ChatGPT by signing in while this part is missing.
    If another account you've already connected has an available model, choose it in { settings-title } → { settings-models } to keep working.
accounts-saved-sign-in-missing-help =
    { accounts-saved-sign-in-check-help }
    { -accounts-missing-next-step }
    If Kumochi's files were copied from another computer, choose { accounts-forget } in { settings-title } → { settings-connections }, then sign in again.
accounts-saved-sign-in-missing-restart-help =
    { accounts-saved-sign-in-changed-help }
    { -accounts-missing-next-step }
accounts-saved-sign-in-malformed = The saved sign-in has an unrecognized format
accounts-saved-sign-in-unreadable = Couldn't read the saved sign-in
accounts-saved-sign-in-changed = The saved sign-in changed
accounts-saved-sign-in-changed-help = Restart Kumochi to check the current saved sign-in.
accounts-saved-sign-in-check-help = Check again only reads the saved sign-in on this computer. It doesn't open a browser or contact OpenAI.
accounts-identity = ChatGPT account
accounts-using-plan = Using ChatGPT plan
accounts-plan-off = Plan use is off
accounts-enable = Enable
accounts-unavailable = ChatGPT plan use isn't available for this account or workspace.
accounts-attention = ChatGPT needs attention
accounts-retry-help = Something temporarily failed. Retry to try the account again.
accounts-sign-in-again = Sign in again
accounts-session-ended = Sign in to ChatGPT again
accounts-manage-usage = Manage usage
accounts-sign-out = Sign out…
accounts-sign-out-title = Sign out of ChatGPT?
accounts-sign-out-body = This stops using your account and removes its saved sign-in from this profile. Kumochi only tries to end the OpenAI session and delete saved credentials when it can prove ownership. It doesn't delete your tasks.
accounts-sign-out-registration = Signing out may also remove the app registration saved on this computer. If it does, signing in again registers the app anew.
accounts-sign-out-confirm = Sign out
accounts-forget = Forget saved sign-in
accounts-forget-title = Forget the saved ChatGPT sign-in?
accounts-forget-body = Part of the saved sign-in isn't on this computer, as when Kumochi's files are copied from another one. Forgetting it removes what's left here so you can sign in again. OpenAI may still list the old session. Your tasks and conversations stay, and whichever account signs in next can use them and the permissions you gave before.
accounts-forget-confirm = Forget
accounts-dialog-cancel = Cancel
accounts-signing-out = Signing out…
accounts-stopped = The app has stopped using this account.
accounts-cleanup-refused = Your saved sign-in may still be on this computer.
accounts-not-durable = Until Retry succeeds, restarting the app will sign you in again.
accounts-revocation-pending = OpenAI hasn't confirmed that the session ended yet. You can also disconnect this app in ChatGPT settings.
accounts-revocation-unconfirmed = OpenAI didn't confirm that the session ended. You can disconnect this app in ChatGPT settings.
accounts-earlier-revocation-unconfirmed = OpenAI hasn't confirmed that an earlier session ended. You can disconnect this app in ChatGPT settings.
accounts-send-failed = Couldn't send that account action. Try again.
accounts-local = On this computer
accounts-remote = At OpenAI
accounts-sign-out-needs-retry = Sign-out needs attention
accounts-sign-out-retry-title = Retry the ChatGPT sign-out?
accounts-sign-out-retry-body = Kumochi checks your saved sign-in and finishes signing out if that was still pending. Otherwise your connection stays.
accounts-retry-in-settings = { action-retry } is in { settings-title } → { settings-connections }.
accounts-cleanup-refused-help = The app stopped using this account, but { $store } refused part of the sign-out. Retry tries again now; the app also retries at each start.
accounts-not-durable-help = The app stopped using this account for now, but couldn't record the sign-out. Choose Retry to finish.
accounts-backlog-lead = Still ending earlier ChatGPT sessions. A new sign-in can't start yet.
accounts-backlog-retry = Retry tries now. The app also retries the next time it starts.
accounts-backlog-expiry = An expired session is normally removed from this list about 32 days after it was added. If this computer's clock changed, restart the app with the right time first.
accounts-backlog-recovery = You can also disconnect this app in your ChatGPT settings.
error-sign-in-timed-out = Sign-in took too long. Try again.
error-sign-in-failed = Couldn't finish signing in to ChatGPT. Try again.
error-sign-in-other-account = That's a different ChatGPT account from the one this computer signed in with. Sign in with the same account.
error-browser-unavailable = Couldn't open your browser to sign in.
error-account-offline = Can't reach ChatGPT right now. Try again.
error-credentials-unavailable = Kumochi couldn't read or save your ChatGPT sign-in.
error-trust-store-unavailable = Couldn't load your system's trusted certificates, so the app can't connect to ChatGPT safely.
error-unsupported-platform = This feature isn't supported on this platform.
error-plan-not-enabled = Plan use wasn't turned on. Enable it to use your ChatGPT plan.
error-account-misconfigured = ChatGPT didn't accept this app's sign-in. Trying again won't help.
error-sign-out-not-durable = Couldn't record the sign-out in the system's credential store. The account stays unused, but if the app restarts before Retry works, it will be signed in again.
error-session-ended = Your ChatGPT session ended. Sign in again to keep using your plan.
error-renewal-unconfirmed = ChatGPT didn't confirm your sign-in renewal. Sign in again to keep going.
error-plan-unavailable = This ChatGPT account can't use its plan in this app.
error-usage-limit = You've reached a ChatGPT usage limit for this app. Check your usage in ChatGPT settings.
error-account-refused = ChatGPT didn't accept this account for that request. Signing in again may help.
error-request-refused = That request couldn't be accepted. Trying again won't help.
error-chatgpt-plan-offline = ChatGPT can't use your plan right now. Try again later.
error-chatgpt-unsupported = ChatGPT doesn't support this kind of request in Kumochi. Try another model.
error-chatgpt-invalid = ChatGPT couldn't accept this request. Change the message or pick another model.
error-live-budget-spent = The test request budget for this session is used up. Relaunch to reset it.
error-response-unreadable = The answer couldn't be read. Try again.
error-sign-in-needed = Sign in to ChatGPT to get an answer.
error-connection-needed = Connect an account in Settings to get an answer.
error-model-unavailable = This thread's model isn't available on your account. Pick another in Settings.
error-local-off = No model on this computer is set up now. Add its server in Settings, or choose another model.
error-local-not-answering = The model server on this computer isn’t answering. Start it, then try again.
error-local-model-gone = The model chosen for this task isn't on this computer's model server now. Start that model, or choose another.
error-local-unsent = The model changed, so this wasn't sent. You wrote it for the model on this computer.
error-local-too-long = That message is too long for the model on this computer. Shorten it, attach fewer images, or start the model with a larger context.
error-local-remote = That model runs on Ollama's servers, not on this computer, so this wasn't sent.
error-local-ollama-old = Kumochi needs Ollama { $ollama } or later. Update Ollama, then try again.
error-local-unfinished = The request to the model on this computer didn’t finish.
error-local-refused = The model on this computer didn’t accept that request.
error-local-incomplete = The answer was cut short because it reached its length limit.
error-local-unreadable = The answer from the model on this computer couldn’t be read.
error-image-unreadable = I couldn't read what you attached as pictures this model can take. Attach your images again.
error-image-busy = Other images are still on their way. Attach yours again once they're done.
error-image-model-changed = This chat's model changed after you attached images, so I didn't send them. Check the model, then attach them again.
error-image-model-cant-see = This chat's model can't take images. Choose one that can, then attach your images again.
error-image-unavailable = What you attached couldn't go with your message, so I stopped it.
error-image-screen-off = Showing the screen turned off, so I stopped this answer. What you attached may already have reached the model.
error-image-stopped = I could no longer confirm that this model can take images, so I stopped this answer. What you attached may already have reached the model.
error-local-moved = This message was for a model on this computer that isn't available right now. Start that model, or choose another.
error-not-repeatable = That message can't be sent again.

# Anthropic

anthropic-title = Anthropic API key
anthropic-provider = Anthropic
anthropic-inline-intro = Use a workspace-scoped key from the Anthropic Console.
anthropic-verify-first = Kumochi checks the key with Anthropic before saving it and each time Kumochi starts.
anthropic-checking-saved = Checking saved key
anthropic-entry-unavailable = Kumochi can't accept a key right now.
anthropic-placeholder = Type or paste a key
anthropic-submit = Submit
anthropic-verified = Verified
anthropic-show-key = Show key
anthropic-try-again = Couldn’t verify this key. Try again.
anthropic-intro = Copy a workspace-scoped API key from the Anthropic Console.
anthropic-check-disclosure = Kumochi checks the key with Anthropic when you paste it and each time Kumochi starts.
anthropic-saved-key-check-disclosure = Kumochi checks saved keys with Anthropic at startup.
anthropic-billing = Anthropic bills your account for model usage.
anthropic-paste = Paste and check key
anthropic-paste-unavailable = This build can’t paste an Anthropic API key. To add or replace a key, use a build with key paste enabled.
anthropic-replace-note = Pasting replaces any saved key before Anthropic checks the new one.
anthropic-missing = No key saved
anthropic-saving = Saving key
anthropic-checking = Checking key
anthropic-saved = Key saved
anthropic-ready = Anthropic accepted the key
anthropic-rejected = Key not accepted
anthropic-unconfirmed = Couldn't confirm the key. Try again.
anthropic-check = Check again
anthropic-retry = Retry
anthropic-clipboard-invalid = Copy one API key as text, then paste it again.
anthropic-clipboard-too-long = That text is too long for an API key. Copy only the key and try again.
anthropic-save-failed = Couldn't save the key. Paste it again.
anthropic-save-unconfirmed = Couldn't confirm the save. Check the key before pasting again.
anthropic-removing = Removing key
anthropic-remove-pending = Removal not confirmed — retry
anthropic-disconnect-unconfirmed = Couldn't confirm the disconnect. Try again.
anthropic-disconnect-in-settings = Disconnect again in { settings-title } → { settings-connections }.
anthropic-remove-changed = The saved key changed. Review it before removing it.
anthropic-remove-open = Remove key…
anthropic-remove = Remove key
anthropic-remove-title = Remove this key from Kumochi?
anthropic-remove-body = This removes the key from Kumochi. It does not revoke the key at Anthropic.

anthropic-refused-reason = Anthropic didn't accept this API key.
anthropic-subscription-token-reason = This is a Claude subscription token.
anthropic-admin-key-reason = Admin keys can't send messages.
anthropic-workspace-required-reason = This key needs a workspace header.
error-anthropic-key-rejected = { anthropic-refused-reason } Check it and paste it again.
error-anthropic-key-format = That doesn't look like an Anthropic API key.
error-anthropic-key-subscription-token = { anthropic-subscription-token-reason } Paste an Anthropic API key instead.
error-anthropic-key-admin-key = { anthropic-admin-key-reason } Paste an Anthropic API key instead.
error-anthropic-key-workspace-required = { anthropic-workspace-required-reason } Paste a key scoped to a workspace instead.
error-anthropic-unreachable = Anthropic couldn't be reached. Check your connection, or try again later.
error-anthropic-rate-limited = Anthropic is limiting requests for this key. Try again in a moment.
error-anthropic-credit = You're out of API credit. Check Billing in the Claude Console.
error-anthropic-spend-limit = You've reached your Anthropic spending limit. Check Spend limits in the Claude Console.
error-anthropic-billing = Check your billing details in the Claude Console.
error-anthropic-permission = This Anthropic key can't do that. Check its workspace in the Claude Console.
error-anthropic-too-large = This message is too large for Anthropic. Send a shorter message or a smaller image.
error-anthropic-invalid = Anthropic couldn't accept this request. Change the message or pick another model.
error-anthropic-busy = Anthropic is busy. Try again later.
error-anthropic-retention = Anthropic runs this model only when 30-day data retention is on, and it's off for this key. Pick another model.
error-anthropic-answer-limit = The answer reached the limit Kumochi sets for one reply. Try asking for something shorter.

# Claude Code

error-claude-code-not-found = Claude Code isn't installed, or isn't where Kumochi looks for it.
error-claude-code-unsupported = Kumochi can't use this Claude Code install yet.
error-claude-code-signed-out = Claude Code isn't signed in. Connect it in Connections.
error-claude-code-failed = Claude Code didn't start correctly. Update Claude Code or try again.
error-claude-billing = Claude Code couldn't bill your account. Check your billing in Claude.
error-claude-auth = Claude Code couldn't use your sign-in. Check Connections.
error-claude-access = Your account can't use Claude Code here. Check with your organization.
error-claude-rate-limited = You've reached a Claude Code usage limit. Try again later.
error-claude-invalid = Claude Code couldn't accept this request. Change the message or pick another model.
error-claude-overloaded = Claude Code is busy. Try again later.
error-claude-code-budget = The Claude Code test request limit for this session is used up. Relaunch to reset it.
error-claude-code-cleanup-pending = Disconnecting Claude Code isn't finished yet. Kumochi keeps retrying.
error-claude-code-unavailable = Claude Code is unavailable. Restart Kumochi before trying again.
error-claude-code-busy = Claude Code is still finishing an earlier question. Try again in a moment.
error-claude-code-draw-as-text = The drawing came back as text instead of being drawn. Try asking again.
claude-provider = Claude Code
local-provider = This computer
claude-review = Connect…
claude-connect = Sign in…
claude-disconnect = Disconnect Claude Code
claude-find = Look again
claude-policy-notice = Your Team or Enterprise organization’s server-managed Claude Code settings, and any managed settings files on this PC, apply to Kumochi’s questions too. Kumochi can’t see those settings. Personal plans have no organization-managed settings.
claude-before = A Claude Code window will open. You can sign in with a Claude subscription or through Anthropic Console.
claude-during = Continue in the Claude Code window and choose how you want to sign in.
claude-fallback = If your browser doesn’t open, open the link shown in that window yourself, sign in and authorize access. If Claude Code asks for a code, copy it from the page, paste it into the Claude Code window and press Enter.
claude-deadline = Sign-in stops after five minutes. You can cancel it or try again afterwards.
claude-disconnect-body = This removes Kumochi’s Claude Code folder and disconnects it from this profile. It does not end the session at Anthropic or change other apps’ sign-ins.
claude-status-waiting = Waiting for Claude Code status…
claude-status-finding = Looking for Claude Code…
claude-status-not-found = Claude Code was not found.
claude-status-off = Claude Code is turned off in config.
claude-status-out = Claude Code { $version } is signed out.
claude-status-ready = Claude Code { $version } is ready.
claude-status-signing = Signing in…
claude-status-cleanup = Cleanup is pending. Choose Look again to retry removing Kumochi’s Claude Code folder.
claude-status-disconnecting = Removing Kumochi’s Claude Code sign-in…
claude-status-in-use = Another Kumochi session is using Claude Code. Close that session, then look again.
claude-status-unavailable = Claude Code is unavailable. Restart Kumochi before trying again.
claude-status-unsupported =
    { $reason ->
        [shim] This Claude Code installation is a wrapper or shim, not the native executable.
       *[store] This build cannot use Claude Code’s sign-in store.
    }

# Voice

error-voice-no-space = There isn't enough free disk space to install voice.
error-voice-download = Voice couldn't be downloaded. Check your connection, or try again later.
error-voice-corrupt = A voice file didn't match what Kumochi expected, so it wasn't used.
error-voice-storage = Kumochi couldn't read, write or delete its voice files.
error-voice-load = Voice couldn't start.
error-voice-runtime-missing = This needs the { voice-runtime-package }. Install it, then try again.
error-voice-model-path = The speech model folder goes through a link or network location, or has unsafe permissions. Use an ordinary local folder.
error-drawing-replacement-failed = The replacement couldn't be drawn. Your previous drawings were removed.
error-drawing-not-returned = No drawing came back.
error-screen-unavailable = The screen is no longer available, so this turn was stopped.
error-screen-picture-stopped = Kumochi can no longer confirm that this model can receive screenshots, so it stopped this answer. The screenshot may already have reached the model.
error-screen-connection-changed = Claude Code's connection changed during this answer, so it was stopped. The screenshot may already have reached the model.
error-screen-display-changed = Your screen couldn't be included: the display changed. Nothing was sent.
error-screen-mirrored = Your screen couldn't be included: screenshots don't work on a mirrored display yet. Nothing was sent.
error-screen-not-permitted = Your screen couldn't be included: macOS didn't allow the screenshot. Nothing was sent.
error-voice-unavailable = Voice can't be installed, loaded or removed right now.
dismiss-one = Dismiss one…
dismiss-instructions = Point to a drawing or screen mark and activate Dismiss at pointer, or choose one from the list below.
dismiss-point = Dismiss at pointer
dismiss-card = Dismiss drawing { $words }
# The marks around the title keep a right-to-left one from turning the words beside it.
dismiss-titled = Dismiss “{ "\u2068" }{ $words }{ "\u2069" }”
dismiss-mark = Dismiss screen mark { $words }
dismiss-choice-position = { $choice } { $position }
dismiss-place = ({ $place })
dismiss-place-more = { $first }, { $second }
dismiss-left = left
dismiss-middle = middle
dismiss-right = right
dismiss-upper = upper
dismiss-lower = lower
dismiss-cancel = Cancel
dismiss-checking = Checking what’s on screen…
dismiss-unavailable = There’s no drawing or mark ready to dismiss.
dismiss-moving = Pointing doesn’t work while something Kumochi drew is moving or changing. Choose it from the list below.
dismiss-changed = What’s on screen changed, so nothing was dismissed. Choose again from the list below.
