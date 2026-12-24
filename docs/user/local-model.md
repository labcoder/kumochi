# Chat with a model on this computer

Kumochi can answer with a model that runs on your own computer, with no account and no key. You
install the model with a separate program, a model server. This page uses
[Ollama](https://ollama.com/download). `llama-server` works too.

## Set it up

1. Install Ollama. On Windows it doesn't need an administrator, and it then runs in the background.
   Kumochi needs Ollama 0.18.0 or later.
2. Choose a model below and download it. In a terminal, for example:

   ```
   ollama pull gemma4:12b
   ```

3. In Kumochi, open **Settings → Models → On this computer**. Type `127.0.0.1:11434`, Ollama's usual
   address, and press **Find models**.
4. Pick the model. The section says **Ready** once your server has answered.
5. To answer with it, pick the same model next to **Chat** at the top of that page.

## Which model

Settings suggests the strongest of these that fits your computer's memory. You can pick a lighter
one. They download about 1.5, 8 and 10 GB, in the order below.

| Model | Suggested from | Used in our test | Download with |
|---|---|---|---|
| LFM3-VL 2B | any computer | about 2.7 GB of memory | `ollama pull lfm3-vl:2b` |
| Gemma 4 12B | a graphics card with about 10 GB, or a Mac with 24 GB | about 8.3 GB of graphics memory | `ollama pull gemma4:12b` |
| Inkling 2 Mini | a graphics card with about 16 GB, or a Mac with 32 GB | about 13.8 GB of graphics memory | `ollama pull hf.co/unsloth/Inkling-2-Mini-GGUF:UD-Q2_K_XL` |

We tested Gemma and Inkling on one Windows computer with a 24 GB graphics card, and none of the three
on a Mac. The smaller sizes are worked out, not tried. Ollama's own `inkling-2-mini` is a larger file
than the one here. Other models your server has are listed under **Other models**.

## What to expect

- **The first answer can take minutes** while the model loads. After 10 seconds Chat says that the
  model hasn't started answering yet.
- **Long messages may not fit.** On a graphics card under 24 GB, Ollama gives a model room for 4,096
  tokens unless you raise the context length in its settings. A longer one uses more memory.
- **It reads text only.** Kumochi doesn't send screenshots to a model on this computer.
- **Only `gemma4:12b` draws**, under exactly that name. Any other model is told to say it can't draw
  here. Drawings already in a chat stay when you change models.
- **If the server isn't running,** Chat keeps your message and says so. Start the server, then press
  **Try again**.
- **It can also step in.** When your usual model can't be reached or your plan runs out, Kumo's chat
  can use this one and says that it did.

## What stays on this computer

- What you write for this model goes to the address you typed, which is always on this computer, and
  isn't sent to your ChatGPT or Claude account. If you choose to send a message on to a cloud model,
  that message goes there.
- Kumochi won't use a model that Ollama runs on its own servers, such as one ending in `-cloud`.
- Kumochi can't check which program answers at that address, or whether it passes your words on. Use a
  server you trust.
- Ollama is a separate program with its own rules. It goes online to download models and updates.

**Remove** in the same section makes Kumochi forget the server. It doesn't delete the model; do that in
Ollama, with `ollama rm` and the model's name.
