# Voice native runtime

Speech input runs Parakeet through sherpa-onnx's C API and Microsoft's ONNX Runtime, loaded at
run time from an owner-only copy under the user's local application data folder (see voice.md,
"Staging"). Nothing links to it at build time, so builds, tests and CI never need it, and
voice stays optional. Loading it at run time doesn't change what shipping it obliges, which is
what this page records.

## The artifacts

- **sherpa-onnx:** `sherpa-onnx-c-api.dll` from
  `sherpa-onnx-v2.0.1-win-x64-shared-MD-Release-lib.tar.bz2` in
  [sherpa-onnx v2.0.1](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.1), SHA-256
  `c3c78220db8bebf97d5f932496165bb3897b163410427d7c021013439c80f183` as the release page
  lists it (`SHERPA_ARCHIVE_SHA256`). It's the CPU build against the dynamic VC runtime (`/MD`).
- **ONNX Runtime:** `onnxruntime.dll` from Microsoft's official
  `onnxruntime-win-x64-1.28.2.zip` in
  [microsoft/onnxruntime v1.28.2](https://github.com/microsoft/onnxruntime/releases/tag/v1.28.2),
  78,620,837 bytes, SHA-256 `c4eedd29489d5feca21866d054638416f3655bf6b18851b3b6b85c8313e95c35`
  as the release page lists it (`ORT_ARCHIVE_SHA256`). Its `GIT_COMMIT_ID` is
  `33ca9628233dc8f002435e868d4c2e9f82766ca1`, the `v1.28.2` tag. Microsoft builds it
  RelWithDebInfo with LTO, `/guard:cf` and `/Qspectre`, takes its dependencies from vcpkg, and
  signs it. sherpa-onnx's own tarball carries a different `onnxruntime.dll`, rebuilt from the
  same tag by csukuangfj/onnxruntime-libs; Kumochi doesn't ship that one.
- **Shipped:** those two DLLs, pinned by size and SHA-256 in
  `kumochi_protocol::voice::NATIVE_FILES`. The brain checks the hash before it loads either one.
  sherpa-onnx imports `onnxruntime.dll` by ordinal 1, which is `OrtGetApiBase` in both builds, and
  asks for C API version 28, which both serve.
- **Not shipped:** `sherpa-onnx-cxx-api.dll`, which Kumochi doesn't call, the `.lib` import
  libraries and `.pdb` files, and `onnxruntime_providers_shared.dll`, which ORT loads only for
  shared execution providers such as CUDA and which no import table names.

## Imports

Read with `dumpbin /dependents` on the reference machine, 2026-11-04; the official
`onnxruntime.dll` row was read again with `objdump -p` on 2026-12-13 and names the same modules,
with no delay-load imports:

| DLL | Imports beyond Windows |
|---|---|
| `sherpa-onnx-c-api.dll` | `onnxruntime.dll`, `MSVCP140.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`, UCRT `api-ms-win-crt-*` |
| `onnxruntime.dll` | `MSVCP140.dll`, `MSVCP140_1.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`, UCRT; Windows' `dbghelp.dll`, `SETUPAPI.dll`, `dxgi.dll` |

The VC++ 2015–2022 runtime is a prerequisite, and slice 10's clean-machine rehearsal proves it.
Import tables don't show libraries loaded with `LoadLibrary`, so the Parakeet measurement records
the modules that appear after load, warm-up and decodes. On the reference machine (2026-11-04,
with the rebuilt ORT) every one besides the two
pins came from `System32`: `combase`, `msvcp_win`, `win32u`, `gdi32`, `gdi32full`, `USER32`, `IMM32`,
`DEVOBJ`, `cfgmgr32`, `WINTRUST`, `MSASN1`, `dxcore`, `kernel.appcore`, `SETUPAPI`, `MSVCP140`,
`MSVCP140_1`, `dbghelp`, `OLEAUT32`, `VCRUNTIME140_1`, `dxgi`, `powrprof`, `UMPDC` and
`directxdatabasehelper`. The official build's list is owed (see "Before merge" below).

**Its own output:** with `debug = 0`, sherpa-onnx still prints one line group to stderr each time
it resamples a non-16 kHz utterance: `offline-stream.cc:AcceptWaveformImpl:155 Creating a
resampler:` followed by the input and output sample rates. It names no file, text or audio. The
brain doesn't capture its own stderr today; whoever routes it later should drop that line. Its
failure paths print more, also with `debug = 0`: a missing tokens file or model file is printed
with its path (`offline-model-config.cc:104–106`, `offline-transducer-model-config.cc:117–131`),
and recognizer creation prints the exception text (`c-api.cc:719`). So stderr from sherpa-onnx
must never be captured or routed anywhere.

## Telemetry

Microsoft's build sends Windows diagnostic-data events unless told not to. Its TraceLogging
provider `Microsoft.ML.ONNXRuntime` ({3a26b1ff-7484-7484-7484-15261f42614d}) joins the provider
group `4f50731a-89cf-4782-b3e0-dce8c90476ba`, which public analyses identify as the group
Windows' diagnostic-data service collects; the rebuilt DLL's group is all zeros. Its events include `ProcessInfo` (the names of Windows
services in the process) and `SessionCreation` (model file name, metadata and graph hash).

So the loader turns them off (`platform::sherpa::telemetry`): right after ORT loads and before
sherpa-onnx does, it calls `OrtGetApiBase()->GetApi(28)->DisableTelemetryEvents(NULL)`. If the
export, the table or a slot is missing, or the call returns a status, the load fails with
`Telemetry` and speech input doesn't start. What ORT v1.28.2's source says the call does:

- It ignores its `OrtEnv*` and sets the flag on the platform `Env`
  (`onnxruntime/core/session/onnxruntime_c_api.cc:308–316`). That `Env` is one function-local
  static per process (`onnxruntime/core/platform/windows/env.cc:243–245`, `308–311`), holding one
  `WindowsTelemetry` (`env.h:143`) whose `enabled_` is a class static
  (`telemetry.cc:145`, set false at `238–240`). sherpa-onnx's envs, created when its recognizer
  is (for example `offline-transducer-nemo-model.cc:36` at `af2d8d81`), go through the same
  module, and sherpa-onnx never calls `Enable`/`DisableTelemetryEvents` itself.
- Each of the provider's 24 event writes sits behind that check; `ProcessInfo`, logged when the first env initializes
  (`environment.cc:389–391`), returns at `telemetry.cc:247`.
- The call constructs that `Env`, so the provider registers inside it (`telemetry.cc:152–161`).
  An enable callback during registration therefore runs before the flag is cleared.

**What the call doesn't do:** the provider's ETW enable callback sets `enabled_ = (IsEnabled != 0)`
(`telemetry.cc:209–221`). Whenever any ETW session enables the provider or its group after the
call, the diagnostic-data service included, the flag turns back on for the rest of the process.
`DisableTelemetryEvents` is the only switch the C API offers, so Kumochi can't hold it off. The
ETW check below starts its trace both before and after voice loads for this reason.

## Licenses

### `sherpa-onnx-c-api.dll`

| Component | License | How it's known |
|---|---|---|
| sherpa-onnx | Apache-2.0 | its `LICENSE` |
| kaldi-native-fbank, kaldi-decoder, kaldifst, OpenFst, simple-sentencepiece | Apache-2.0 | linked, by symbol strings |
| utf8proc 2.12.0 | MIT; its data file carries the 1991–2007 Unicode permission notice | sherpa-onnx v2.0.1's build files |
| hclust-cpp | BSD-2-Clause | sherpa-onnx v2.0.1's build files (speaker diarization, on by default) |
| nlohmann/json 3.12.0 | MIT | sherpa-onnx v2.0.1's build files |

### `onnxruntime.dll` (Microsoft's build)

Microsoft builds it with `--use_vcpkg`, so versions come from ORT's `cmake/vcpkg.json`, the
registry baseline `120deac3062162151622ca4860575a33844ba10b` in
`cmake/vcpkg-configuration.json`, and the overlay ports in `cmake/vcpkg-ports/`, all at
`v1.28.2`. Licenses are from its `ThirdPartyNotices.txt`, byte-identical (after line endings) to
the one in the zip. "Seen" means the DLL's strings name it; "resolved" means only the manifest
does.

| Component, version | License | In the DLL | Allow list |
|---|---|---|---|
| ONNX Runtime 1.28.2 | MIT | yes | yes |
| protobuf 3.21.12 (pinned by override) | BSD-3-Clause | seen: `v3.21.12` source paths | yes |
| ONNX 1.22.0 (overlay) | Apache-2.0 | seen: operator schemas | yes |
| abseil 20250814.0 (overlay) | Apache-2.0 | seen | yes |
| re2 2025-08-12 | BSD-3-Clause | seen | yes |
| flatbuffers 23.5.26 (pinned by override) | Apache-2.0 | seen | yes |
| cpuinfo `4628dc06` (overlay) | BSD-2-Clause | seen | yes |
| nlohmann/json 3.12.0 | MIT | seen: `json_abi_v3_12_0` | yes |
| Microsoft GSL 4.2.1, wil 1.0.250325.1, SafeInt 3.0.28 | MIT | header-only; wil and SafeInt seen | yes |
| HowardHinnant/date 3.0.4 | MIT | header-only, resolved | yes |
| DLPack `5c210da4` (overlay) | Apache-2.0 | header-only, resolved | yes |
| MurmurHash3, in ORT's own `contrib_ops/cpu/murmur_hash3.cc` | public domain (ORT's notice heads it MIT) | seen | **no**: public domain isn't on the list |
| **Eigen** `1d8b82b0` (overlay, from gitlab.com/libeigen/eigen, unpatched) | **MPL-2.0** | yes, header-only (the CPU thread pool and kernels) | **no**: a named MPL-2.0 exception, `onnxruntime` in `xtask/src/notices/licenses.rs` |
| **Boost** mp11 and config 1.88.0 | **BSL-1.0** | header-only, resolved | **no**: an open owner decision (item 13 of the 2026-11-04 decisions) |
| zlib 1.3.1, mimalloc 2.2.3 | Zlib, MIT | resolved, not seen: no `inflate`/`deflate` or mimalloc strings, and nothing enables protobuf's zlib feature or ORT's mimalloc option | yes |
| utf8-range 5.29.5 | MIT | resolved, not seen; protobuf 3.21 doesn't use it | yes |
| benchmark, cxxopts, pybind11, gtest | Apache-2.0, MIT, BSD-3-Clause | no: tools and tests | n/a |
| XNNPACK, pthreadpool, dnnl, KleidiAI, MKL, DirectML, dawn | various | no: only provider names and option strings appear; none is a dependency without its feature | n/a |

`deny.toml` governs Cargo crates only, so `cargo deny` can't enforce this table; the asset policy
in `xtask/src/notices/licenses.rs` and this page do.

**What was checked**, on 2026-12-13, without running either DLL: the import table and exports
(`objdump -p`), the strings named in the table, and ORT's notice against the zip's. The earlier
string search of both DLLs (2026-11-04) found no espeak-ng (GPL-3.0), piper-phonemize or
pthreads4w; sherpa-onnx is unchanged.

**What that doesn't prove:** an import table and the absence of recognizable strings don't
establish that no other library is statically linked. Header-only components leave few strings.
These checks found no GPL or LGPL code, but they aren't a complete license closure.

**Owed before these DLLs ship** (slice 10's installer):
- the full license texts of sherpa-onnx's bundled components (utf8proc with its data notice,
  hclust-cpp, nlohmann/json) beside the DLLs; ORT's are in its `ThirdPartyNotices.txt`;
- the owner's decisions on Boost's BSL-1.0 and on MurmurHash3's public-domain dedication;
- the module-list check after load, warm-up and decode, and the clean-machine prerequisite check.

## Before merge

The swap needs the reference machine, which the PR changing it names:
- the voice smoke checks with the official DLL;
- an ETW trace showing no `Microsoft.ML.ONNXRuntime` event while voice loads and decodes, with the
  trace started before the brain and again after voice loads.

## The GPU runtime

The dormant GPU voice part runs LFM3-Audio through llama.cpp's multimodal library. Unlike the
CPU runtime it doesn't ship: the brain downloads it with the part's weights (see voice.md, "The
natives archive").

- **Source:** `llama-b12774-bin-win-vulkan-x64.zip` from
  [llama.cpp b12774](https://github.com/ggml-org/llama.cpp/releases/tag/b12774), 39,160,850 bytes,
  SHA-256 `d29a16265d26ef7598209caaf1a544cbfa6abe2858c24b0ce4ae6bff87a76f22`, pinned in
  `kumochi_protocol::voice::GPU_NATIVE_ARCHIVE`.
- **Extracted:** twenty DLLs, each pinned by size and SHA-256 in `GPU_NATIVE_FILES`: `mtmd`,
  `llama`, `ggml`, `ggml-base`, `ggml-vulkan`, `libomp` and the fourteen `ggml-cpu-*`
  variants. `ggml` picks a CPU variant and the Vulkan backend at run time with `LoadLibrary`, so
  those appear in no import table but belong to the closure.
- **Not extracted:** `ggml-rpc.dll`, `llama-common.dll`, the tools' `*-impl.dll` libraries,
  every `.exe`, and anything else in the archive.

Imports beyond Windows and the VC++ runtime, read with `objdump -p` on 2026-11-30:

| DLL | Imports |
|---|---|
| `mtmd.dll` | `llama.dll`, `ggml.dll`, `ggml-base.dll` |
| `llama.dll` | `ggml.dll`, `ggml-base.dll` |
| `ggml.dll` | `ggml-base.dll` |
| `ggml-base.dll` | `libomp.dll` |
| `ggml-cpu-*.dll` | `ggml-base.dll`, `libomp.dll` |
| `ggml-vulkan.dll` | `ggml-base.dll`, `vulkan-1.dll` (the graphics driver's loader) |
| `libomp.dll` | Windows only |

| Component | Where | License | How it's known |
|---|---|---|---|
| llama.cpp, ggml | every DLL but `libomp.dll` | MIT | the upstream `LICENSE` at tag b12774 |
| LLVM OpenMP | `libomp.dll` | Apache-2.0 WITH LLVM-exception | the archive's `LICENSE-LLVM-OpenMP` |
| stb_image | `mtmd.dll` | MIT or public domain | seen by string search |
| llamafile's matrix code (Mozilla Foundation) | `ggml-cpu-*.dll` | MIT | seen by string search |
| Vulkan-Hpp | `ggml-vulkan.dll` | Apache-2.0 | seen by string search |

A string search of all twenty DLLs found no GPL, LGPL or AGPL license text. As with the CPU
runtime, that and the import tables don't prove nothing else is statically linked. The module
list after a real load is owed when a worker first loads them.

[THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md) carries the licences that ship with these
libraries: llama.cpp's and LLVM OpenMP's. The components seen only by string search are listed here
for completeness and have no notice of their own.

### The loader

`platform::llama` loads the twenty libraries for the GPU voice worker, its only caller (see
[voice.md](voice.md#the-gpu-voice-worker)). In
order, it stops at the first refusal, and the outcome holds for the process: a second call is
refused. It takes the part's folder as an absolute path in the form the Known Folder gives,
because it compares that path as text with the paths the Windows loader reports.

1. **Environment.** It refuses while any variable starting `GGML_`, `LLAMA_`, `MTMD_`, `GGUF_`,
   `KMP_`, `OMP_`, `LIBOMP_`, `INTEL_` or `VK_` is set. The first seven come from a string search
   of the twenty libraries for upper-case `PREFIX_NAME` strings, beside their `getenv` imports.
   They include `GGML_BACKEND_PATH`, which points ggml's loader at another folder. `INTEL_` covers
   `INTEL_LIBITTNOTIFY64` and `INTEL_ITTNOTIFY_GROUPS`, which make libomp's ITT support load a
   library by name. `VK_` covers the Vulkan loader's driver and layer variables, which name
   libraries for `vulkan-1.dll` to load; it isn't one of the twenty, so a search of them can't see
   it. A list found by search will keep missing what system libraries read, so the voice worker
   starts from an allow-listed environment (see [voice.md](voice.md#the-gpu-voice-worker)) and
   keeps this refusal as a tripwire. Changing the environment of a running process is unsafe in
   Rust.
2. **Verify and hold.** It opens all twenty in the part's folder through `ModelFiles`, which holds
   each file against writers and deleters. The worker can't open the folders above the part from
   its container, so the brain holds that chain for the whole Load instead. It checks each file
   through its held handle for its pinned size and SHA-256, then refuses if the folder holds any
   other `*.dll`. The twenty import four libraries that aren't pinned: `MSVCP140.dll`,
   `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll` and `vulkan-1.dll`. Step 3 never looks for them in the
   folder, so the check is defence in depth. The holds last until the loader returns.
3. **Explicit paths.** It refuses if a module with a pinned name is already loaded from another
   folder, because Windows binds an import to a loaded module by name. It loads every library by
   full path with `LOAD_LIBRARY_SEARCH_SYSTEM32` only, in dependency order: `libomp`, `ggml-base`,
   `ggml`, `llama`, `mtmd`, `ggml-vulkan`, then the CPU variants. Each import among the pins
   binds to the module already loaded under its name, and every other import, such as the VC++
   runtime and `vulkan-1.dll`, can only come from `System32`. After loading it checks again that
   every pinned name came from the part's folder. Modules that `vulkan-1.dll` brings in from the
   driver store, or through layers registered in the registry, aren't pins and aren't checked.
4. **CPU variant.** It calls each variant's exported `ggml_backend_score` and keeps the highest
   positive score, the first in pin order on a tie, and frees the rest. This is what
   `ggml_backend_load_best` does, without the folder scan. A variant that fails to load fails the
   whole load. It never calls `ggml_backend_load`, `ggml_backend_load_all` or
   `ggml_backend_load_best`. Instead it registers ggml-vulkan and the chosen variant through each
   one's own `ggml_backend_init` and `ggml_backend_register`. Registration must come first: with no
   backend registered, `llama_backend_init`, `llama_supports_gpu_offload` and `llama_supports_rpc`
   call `ggml_backend_load_all`, which loads every `ggml-*.dll` in the executable's folder and the
   working directory as code. So no llama call may run before the loader returns.
5. **ABI.** It binds a closed table of exports, written by hand from the b12774 headers, with no
   bindgen. That includes `_open_osfhandle`, `_fdopen`, `_close` and `fclose` from the system
   folder's `ucrtbase.dll`, the CRT `llama.dll` uses, so the model can be handed over as a `FILE*`.
   Every structure passed by value has a mirror with a const size and alignment check. Each default
   is first read through the x64 hidden return pointer, into a marked buffer 64 bytes longer than
   the mirror. The call must return the buffer, leave every byte past the mirror alone and write the
   mirror's last field. Every bool must be 0 or 1, and seven defaults the headers document must
   match. This check can't see a field added in tail padding or same-size fields reordered, so an
   ignored test on the reference machine asserts every default against b12774's values; on a pin
   change the mirrors are re-read against the new headers. The five default-parameter functions are
   the one llama call made before registration: at b12774 they're plain initializers that don't
   touch ggml's registry. Logging from llama, ggml, mtmd and the mtmd helper goes to a callback that
   drops it. The first discrete GPU's free and total memory are read through ggml's device API.

Nothing is freed afterwards. ggml's registry points into the libraries, so from the first
backend registration on they stay loaded until the worker exits, on error paths too. Errors name a
kind only.
