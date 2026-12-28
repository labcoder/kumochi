# Voice

Voice runs on your computer: you hold the [shortcut](shortcut.md) to talk, and Kumo can read his
answers aloud. Your voice stays on your computer: your words go to the model as text, with a
screenshot of your screen if [that setting](screen.md#when-you-hold-to-talk) is on.

**Not yet on Windows:** a copy installed with Setup can't run speech input (holding to talk), so
don't press **Install** for it, even though Settings → Voice offers it. Replies in Spanish, French and
Portuguese aren't offered there yet.

## Install the voices

Each part is a separate download. In **Settings → Voice**, press **Install** on its row, and
**Remove** to delete it.

| Row | Model | Installed size |
|---|---|---|
| **Speech to text** | Parakeet TDT 0.6B v3, int8 | 670 MB |
| **Talking back** (English) | Phonon 31M (Q8), Juniper's voice | 65 MB |
| [Talking back in other languages](#other-languages) | Supertonic 3 (int8) | 145 MB |
| [Graphics card voice](#graphics-card-voice) | LFM3-Audio 2B (Q4_K_M) and the libraries that run it | 1,479 MB |

Files come from pinned revisions on Hugging Face, and the graphics card voice's libraries from
llama.cpp's release on GitHub, without an account. Kumochi checks each file's size and SHA-256 when
it installs it. A download needs free space for what's left plus 10%. A cancelled or interrupted
one keeps its partial files and never resumes by itself. **Cancel voice setup** applies to all
voice setup still pending.

The first spoken replies install turns on **Speak answers aloud**, unless you've already set it.
**Play**, under **Kumo's voice**, lets you hear him. If the page says to restart Kumochi to hear
answers, restart it.

**Microphone** picks which one Kumo hears; **System default** follows your system. If the one you
chose isn't connected, he uses the default. If Windows blocks the microphone, the page links to its
settings. On a Mac, allow the microphone in **Settings → Privacy**. **Free memory when idle** keeps
speech input loaded, or unloads it after 15 minutes or an hour.

## Holding to talk

Hold the [shortcut](shortcut.md), wait for **Listening**, speak, and release either key. Your words
are turned into text on this computer and sent like a typed message, to Kumo or to the
[task you opened](tasks.md). The answer goes to Chat without opening it or taking focus from your
app.

- **Use voice** in Settings → Voice turns holding to talk on and off. It starts on.
- It needs speech input installed and a [connection](accounts.md) or
  [local model](local-chat.md) that's ready. The shortcut never downloads anything.
- The peek warns you after 55 seconds; the microphone stops at 60.
- Releasing before **Listening** cancels. So does pressing another key or Esc while you hold.
- If ChatGPT's list of models can't be loaded after a start, or your model isn't on it, the dock
  says "Not sent. Your words are in the box." unless a model on your computer can answer instead.
- Recognized words become chat history you can delete. The audio isn't saved.
- A hold can also send a [screenshot](screen.md#when-you-hold-to-talk).

## When the answer is read aloud

If you held to talk and Chat is closed, the peek shows the words Kumo is saying, a sentence at a
time, with "Speaking · Esc to stop" underneath. If there isn't room for both, the peek keeps
"Speaking · Esc to stop" and the words are in Chat. Typed answers show their words in Chat, not
in the peek. A drawing's spoken sentence is also in Chat, even if the sound fails. Sending a
message can interrupt him.

## When the answer isn't read aloud

If you held to talk and Chat is closed, the peek writes the answer out, two lines at most. After
the last word it stays for 6 to 12 seconds, and as long as the pointer is on it. Click it to open
Chat with the whole answer. A screen reader hears the whole answer once, when it's complete,
unless you opened Chat, a task or the window first.

## Other languages

On Windows (x64) and in [some Mac builds](README.md#on-a-mac), Kumo can speak its answers in Spanish,
French or Brazilian Portuguese too:

1. In **Settings → Voice**, choose the language under **Voice language**.
2. Press **Install** beside **Talking back in other languages**. One download of 145 MB covers all three.

**Voice language** changes the voice, not the words, so pick the language your answers are in. It
applies from the next answer. Until the voice for the chosen language is installed, answers stay as
text: English needs **Talking back**, and the other three need this one. If Kumochi can't offer this
voice, **Voice language** isn't shown and answers use the English voice, even if you saved another
language; your choice stays saved for when it can. This voice takes longer to start than the English
one, so an answer's words often show before you hear them.
Each drawing step shows as Kumo says its sentence, in every voice language.

Supertonic 3's license doesn't allow some uses, such as giving medical advice or impersonating
someone without their consent. Read it under **Settings → About → Licenses and notices**.

## Graphics card voice

On Windows (x64), Kumo can answer in a more natural voice that runs on your graphics
card. It speaks all four languages and needs a card with at least 2.25 GiB of its own memory. It works
beside the installed voice for your **Voice language**, so install that first: **Settings → Voice** then
shows a **Graphics card voice** row if your card is big enough. **Install** downloads about 1.4 GB.

If the row asks for the [Microsoft Visual C++ Redistributable (x64)](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170),
install it from Microsoft, then press **Retry setup**.

While it's loaded, the voice uses about 1.9 GB of the card's memory. **Free memory when idle** doesn't
change that. Ten seconds after it stops speaking, Kumochi checks the card once. If other
programs have filled it, the voice unloads, and loads again for a later answer once there's room.

Each answer is heard in one voice. Kumo uses the other voice, Juniper for English and Supertonic for
the rest, when the graphics card voice isn't loaded, or fails or is too slow before it makes a sound.
If it fails later in an answer, the speech stops there and the text stays. The row says how it's doing:

| The row says | What it means |
|---|---|
| **Installed** | It speaks your answers when the card can keep up |
| **Installed · waiting for graphics memory** | The card is too full, so the other voice speaks for now |
| **Installed · not in use** | It failed or was too slow, so the other voice speaks. **Retry setup** or a restart tries it again |
| **Can't run on this graphics card** | Its files are still here, but this card can't run it. **Remove** deletes them |

**Remove** stops the voice, even in the middle of an answer, and deletes its files. A cancelled first
download also leaves files that **Remove** deletes. The other voices stay installed. Removing the one
for your **Voice language** also stops this voice, because Kumo speaks a language only while that
language's own voice is installed.

LFM3-Audio's license limits commercial use by larger companies. Read it under **Settings → About →
Licenses and notices**.
