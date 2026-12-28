# Chat with a model on your computer

Kumochi can answer with a model that runs on your own computer, with no account or key. A
separate program, a model server, runs the model. These steps use
[Ollama](https://ollama.com/download); `llama-server` from llama.cpp works too.
Other servers with the same API, such as LM Studio and vLLM, may work, but we haven't tried them.

## Set it up

1. Open **Settings → Models → On this computer**. Kumochi looks for Ollama at `127.0.0.1:11434`.
   If you don't have Ollama, press **Get Ollama** to open its download page and install it.
   If it isn't running, open it and press **Find models**. Kumochi doesn't install or start it.
2. If the model you want isn't listed, check the download size and press **Download** beside a
   suggestion. This needs Ollama 0.40.13 or later. Ollama gets the model from the internet and
   stores it. You can close Settings, but keep Kumochi open.
3. For your first model, press **Use for Chat** when the download finishes. Kumochi opens Chat
   automatically once the model is ready. Send a question. The first answer can take several
   minutes. Screenshots stay off.

Already have a model? Pick it in the list. **Ready** means Kumochi has checked the server.
If you already have a Chat model, pick the local model and choose it next to **Chat** at the
top of **Models**. Kumo and new tasks use it. A task that has started can **Use the default**.

To use a different server or port, type its loopback address under **Server address** and press
**Find models**. Downloads are only for Ollama at its usual address. Chat with models you
already have needs Ollama 0.18.0 or later if you're using Ollama.

**Check again** asks the server again. **Remove** makes Kumochi forget it; the model stays in Ollama.
If you switch local models, the new one can't read what you told the old one.

**Cancel** stops Kumochi's request, as does quitting Kumochi. Ollama can keep downloading for
another app. **Retry** asks again; Ollama may reuse files it kept. The size shown is approximate,
before reuse. If space runs out, free space on the drive Ollama uses and try again.

## Which model

Under **Models that fit this computer’s memory**, Kumochi marks the strongest of these that fits as
**Recommended** and offers the ones below it as **Lighter**. It goes by installed memory, not what's
free. A suggested model too big for this computer can't be picked. If Kumochi can't read the
memory, it suggests only LFM3-VL 2B.

| Model | Suggested from | Used in our test |
|---|---|---|
| LFM3-VL 2B (`ollama pull lfm3-vl:2b-q4_K_M`) | any computer | about 2.7 GB of memory |
| Gemma 4 12B (`ollama pull gemma4:12b-it-q4_K_M`) | a graphics card with about 10 GB, or a Mac with 24 GB | about 8.3 GB of graphics memory |
| Inkling 2 Mini | a graphics card with about 16 GB, or a Mac with 32 GB | about 13.8 GB of graphics memory |

The commands are optional. The [LFM license](https://ollama.com/library/lfm3-vl:2b-q4_K_M/blobs/30adf9d64781)
limits commercial use. On a Mac the shorter `gemma4:12b` can fetch a different file we haven't tried.

For Inkling 2 Mini, Kumochi recognizes the `UD-Q2_K_XL` file from `unsloth/Inkling-2-Mini-GGUF`.
Ollama's own `inkling-2-mini` is a larger build. We haven't confirmed that Ollama runs the smaller
file. Settings says when Kumochi hasn't tried a model on a computer like yours, and lists your
server's other models under **Other models**.

## What a local model can do

- **Screenshots are off until you allow them.** Choose **Settings → Models → Let this
  model see screenshots**. You can turn it on only when the server confirms that model can read
  screenshots. Change the address or model and you'll need to allow them again. You can always
  turn a saved choice off. On a Mac, Kumochi also needs macOS's Screen Recording permission
  before it can take any screenshot ([Your screen](screen.md#when-you-hold-to-talk)).
- With permission, you can [include your screen](screen.md#include-your-screen) or [attach images](chat.md#attach-images),
  not both. [Holding to talk](screen.md#when-you-hold-to-talk) also needs screen sharing on in Privacy.
  Without permission a hold sends only your words. If the server can't confirm support again before
  a screenshot goes, Kumochi sends your words alone and says the screen wasn't included.
  To offer it again, choose **Check again** in Settings.
- **Only `gemma4:12b-it-q4_K_M` and `gemma4:12b` draw.** Any other is told to say it can't draw here.
  Drawings already in a chat stay.
- **A model on this computer is best at diagrams and simple shapes.** A picture made of parts that
  must touch, such as a house, can come out in pieces.
- **It can't use Kumo's other tools,** such as searching your chats or saving an issue draft.
- **It can step in.** When your cloud model can't take a message, for example because it can't be
  reached or your plan has run out, this model can answer instead if your server is ready, even if
  you haven't chosen it next to **Chat**. A line in the chat says so. A message with a picture you
  added yourself doesn't move. If the cloud model refuses a hold before answering, only the words
  can move, even when the local model has permission to see screenshots.

## What stays on this computer

- Kumochi sends your words to the address you chose, which is always on this computer. A cloud
  model isn't sent what you said to a local model, or what it answered or drew.
- If a message you sent to the local model fails, only that model can try it again. A failed or
  refused message with a screenshot never goes again automatically. Trying or asking again sends
  just the words. To ask a cloud model, write it as a new message.
- Words for the local model that came back to the message box, and a failed message that the local
  model had stepped in for, can go on to a cloud model with two presses. The first press sends
  nothing and names the cloud model. Press again to send it.
- A message that the local model stepped in for was written for your cloud model, so that service
  may already have received it.
- A task name you type yourself can still reach a cloud model.
- The local model can read what you and cloud models said earlier in a chat.
- A model that Ollama runs on its own servers, such as one ending in `-cloud`, is refused.
- **Settings → Privacy** names the model and address you allowed. Kumochi can't check which program
  answers there, or whether it keeps your words and screenshots or passes them on. Use a server you trust.

## Thinking

In Ollama 0.34.3 or later, a model that can answer without thinking first is asked to, in every
chat. Answers start sooner, and a small model no longer uses up its whole answer on thinking. A
question that takes several steps may get a weaker answer.

## Long messages

A long message may not fit a small context. When a server reports no size, Kumochi assumes 4,096
tokens. Ollama's context length setting raises it, and uses more memory. A picture takes room too:
Kumochi keeps 768 tokens for it, so fewer of your older messages go along. A small context may not
have room for five pictures.

## If it doesn't answer

If Kumochi says **The model server on this computer isn’t answering. Start it, then try again.**,
start Ollama and press **Try again**. A hold to talk gets the same words before the microphone
opens. Once Ollama is running, press **Check again** in **Models**, or hold again: the first hold
may say the same while Kumochi finds the server, and the next one works.

A first answer can take several minutes while the model loads. After 10 seconds Chat says **The
model on this computer hasn't started answering yet. This can take several minutes.** **Stop** and
Esc still work.
