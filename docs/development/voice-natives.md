# Voice native runtime

Speech input runs Parakeet through sherpa-onnx's C API, loaded at run time from an owner-only
copy under the user's local application data folder (see voice.md, "Staging"). Nothing in the app links to it at build time, so ordinary builds and tests never need it, and
voice stays optional. Loading it at run time doesn't change what shipping it obliges, which is
what this page records.

## Building the static Windows CPU kit

This is a build check, not yet the app's runtime. No model, microphone, separate runtime
install or published library bundle is involved. Mac keeps its signed libraries.

Use Visual Studio 2026 (MSVC 14.5x). If the **x64 Native Tools** prompt picks a newer
SDK, run `vcvars64.bat 10.0.26100.0` from `VC\Auxiliary\Build` in a fresh command prompt.
Use a short checkout path, 10 GB free and CMake 4, Ninja and Python 3.12–3.15 on `PATH`.

```text
cargo xtask voice-engine build
cargo xtask voice-engine verify
```

`build` checks a present kit or builds once under `target/voice-engine`. It verifies each
source archive against [engine.lock](../../xtask/src/voice_engine/engine.lock) before extraction.
For an offline build, put each archive in `sources/<sha256>` under that folder and set
`CARGO_NET_OFFLINE=true`. `verify` never fetches. Both check every library and link the C
entry points into a disposable DLL to check its imports. They don't load it. Delete `kit/`
to rebuild; after a hard interruption remove `work/` only when no build is using it.

The native build runs offline. ONNX Runtime's own tool reduces CPU kernels using
[ops.config](../../xtask/src/voice_engine/ops.config), the union of the raw and optimized
Parakeet and Supertonic graphs. The normal ONNX reader and optimizer stay enabled. The
ORT dependency mirror gives unused URLs empty files so an unexpected dependency fails
its upstream hash check instead of downloading. Sherpa uses local source overrides.
Both use `/MT`; no native source edits are carried.

Windows CI and the installer share a cache keyed by recipe and MSVC toolset version.
Branches can reuse main's kit. Only main saves, with no fallback keys. The receipt checks
the exact `VCToolsVersion`, recipe hashes and library bytes, not the cache writer's
identity. Never supply a pull request's kit to a release. The kit isn't in Setup.

For a security update, review the archive, its upstream pins and patches, change the lock,
and build clean. Recheck the library inventory, credits and corresponding sources, then
the actual worker's imports, output, speed, memory and startup before shipping. Revisit
the operator list after model or optimizer changes. A static fix needs a new app build,
not a runtime swap.

## The artifact

- **Source:** `sherpa-onnx-v2.0.1-win-x64-shared-MD-Release-lib.tar.bz2` from
  [sherpa-onnx v2.0.1](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.1), SHA-256
  `c3c78220db8bebf97d5f932496165bb3897b163410427d7c021013439c80f183` as the release page
  lists it. It's the CPU build against the dynamic VC runtime (`/MD`).
- **Development DLLs, not in Setup:** `sherpa-onnx-c-api.dll` and `onnxruntime.dll`, pinned by size and SHA-256 in
  `kumochi_protocol::voice::NATIVE_FILES`. The brain checks the hash before it loads either one.
- **ONNX Runtime's provenance:** the archive's `onnxruntime.dll` is ORT 1.28.2 built from
  Microsoft's source by csukuangfj/onnxruntime-libs, not Microsoft's own binary. sherpa-onnx
  v2.0.1's `cmake/onnxruntime-win-x64.cmake` takes it from
  [onnxruntime-libs v1.28.2](https://github.com/csukuangfj/onnxruntime-libs/releases/tag/v1.28.2)'s
  `onnxruntime-win-x64-MD-Release-1.28.2.tar.bz2`, SHA-256
  `cdb3c68e317db991f85504e0f0ce5959528fba2c240b6c22e93366e80b3d2d58` (GitHub's digest), whose
  `onnxruntime.dll` is byte-identical to the pin. That repo's `windows-x64.yaml` checks out
  microsoft/onnxruntime at tag `v1.28.2` (commit `33ca9628233dc8f002435e868d4c2e9f82766ca1`, the
  tarball's `GIT_COMMIT_ID`) and runs `build.py --build_shared_lib` in Release, with the
  dependencies `cmake/deps.txt` pins and no extra execution providers. The workflow was read at
  `5cc3d2e8`, the commit the release's tag points to; `master` has since added only
  `onnxruntime_BUILD_UNIT_TESTS=OFF` and a post-build test step. Kumochi keeps this build over
  Microsoft's `onnxruntime-win-x64-1.28.2.zip` for telemetry (below); both serve C API version 28
  and export `OrtGetApiBase` at ordinal 1. sherpa-onnx imports it by ordinal 1 alone: `objdump -p`
  of the two pinned DLLs (2026-12-13) shows ordinal base 1 with ordinal 1 = `OrtGetApiBase` in
  `onnxruntime.dll`, and `sherpa-onnx-c-api.dll`'s only `onnxruntime.dll` import is ordinal 1.
- **Not shipped:** `sherpa-onnx-cxx-api.dll`, which Kumochi doesn't call, the `.lib` import
  libraries, and `onnxruntime_providers_shared.dll`, which ORT loads only for shared execution
  providers such as CUDA and which no import table names.

## Imports

Read with `dumpbin /dependents` on the reference machine, 2026-11-04:

| DLL | Imports beyond Windows |
|---|---|
| `sherpa-onnx-c-api.dll` | `onnxruntime.dll`, `MSVCP140.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`, UCRT `api-ms-win-crt-*` |
| `onnxruntime.dll` | `MSVCP140.dll`, `MSVCP140_1.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`, UCRT; Windows' `dbghelp.dll`, `SETUPAPI.dll`, `dxgi.dll` |

These DLLs still require the x64 Visual C++ Redistributable. The [shell and brain](release.md#windows-installer)
link their own runtime statically, so check voice separately from startup on a clean machine.
Import tables don't show libraries loaded with `LoadLibrary`, so the Parakeet measurement records
the modules that appear after load, warm-up and decodes. On the reference machine (2026-11-04) every one besides the two
pins came from `System32`: `combase`, `msvcp_win`, `win32u`, `gdi32`, `gdi32full`, `USER32`, `IMM32`,
`DEVOBJ`, `cfgmgr32`, `WINTRUST`, `MSASN1`, `dxcore`, `kernel.appcore`, `SETUPAPI`, `MSVCP140`,
`MSVCP140_1`, `dbghelp`, `OLEAUT32`, `VCRUNTIME140_1`, `dxgi`, `powrprof`, `UMPDC` and
`directxdatabasehelper`.

## Loading on each platform

`platform::library` is the part every target shares: a `Library` that loads by absolute path
(`LoadLibraryExW` with `LOAD_LIBRARY_SEARCH_SYSTEM32` on Windows, `dlopen` with `RTLD_NOW |
RTLD_LOCAL` on unix, which refuses a relative path so nothing is searched for), and `check_pin`,
the size and SHA-256 check a pin passes through a held handle before it loads. sherpa-onnx's ABI,
its recognizer and the telemetry call above sit on that and build everywhere. Where a pin may load
from is each platform's load policy: Windows stages the pins and checks the import closure
(`platform/sherpa/staging.rs`); the Mac worker and its headless Dev fixture check the same
signed package (`platform/macos/speech_package.rs`). Mac speech input runs only where
[its worker is admitted](voice.md#the-speech-worker).

An absolute path to `dlopen` names only the library itself. dyld resolves its dependencies
separately. Checking a mapped file later can't prevent an initializer running. The Mac
[Dev packaging check](mac-dev-bundle.md#speech-libraries-and-the-speech-leaf-check) therefore keeps hardened
library validation on (Apple or the executable's team), then restricts non-Apple libraries
to that team **and** the two final CodeDirectory hashes. These are code identities, not file
digests. The control applies to the brain executable in every role. Apple system code,
including Core ML, is not excluded.

Before signing, `mac-bundle` checks the staged bytes against the two upstream pins and
reads the arm64 load commands with `otool`. The brain has no private startup link or run
path. Each dylib in its `Contents/Frameworks` has its own `@rpath` install name and only
`@loader_path` as a run path. The only private import is sherpa's `@rpath/libonnxruntime.dylib`.
The check rejects unknown commands, embedded environment overrides, weak, lazy, upward
and re-export load commands, and any `LC_LOAD_DYLIB` with an `options` line.
The outer signature covers the nested helper; `codesign` must read back the exact two-hash
constraint. An unrecognized tool output fails packaging.

## Signed Mac speech package

The packager writes the protocol module's 88-byte `SignedLibraries` record to the helper's
`Contents/Resources/speech-libraries.bin` before sealing it. After the header come two fixed
slots, ONNX Runtime then sherpa-onnx: final signed size and raw SHA-256, no paths. It isn't
on the speech wire. The codec alone doesn't authenticate files.

The [signed package check](mac-dev-bundle.md#speech-libraries-and-the-speech-leaf-check) requires arm64
macOS 14 or later. The worker resolves its executable path before each signing check, so a linked parent,
different case or a renamed outer `.app` need not change the path used for export
checks. The helper layout stays fixed. Before checking the parent at admission, even for
the empty control, the worker checks the resolved helper executable, its `Info.plist`,
`_CodeSignature/CodeResources`, `embedded.provisionprofile` and their folders. The ordinary
worker repeats the checks on first `Load` or `LoadVoice`, the signed fixture on first
`Unload` or `Load`. Both open the record and two dylibs before asking Security about
either process. All these files must be regular and
single-link on the app's own local volume. The worker refuses links and online-only
placeholders before opening them. Security checks the
nested helper seal strictly and offline.
The helper must have the Dev brain identifier, Apple development signing, hardened
runtime and exactly the three expected grants. Dynamic validity binds **both** running
processes to the verified helper's CodeDirectory hash. `kumochi-process` reads the signing
fields, but speech enforces this same-image requirement. The worker then checks both
signed sizes and SHA-256 pins and rechecks all three names against the held files.

The operator verifies the signed executable pin, including its library policy, before
launch. No other writer may change the installation during the check. The worker does
not infer exclusive access from folder permissions: descriptors do not freeze names.

The worker checks for already loaded copies by absolute path and `@rpath` install
name with `RTLD_NOLOAD`. It opens ORT by absolute path with `NOW | LOCAL | FIRST`.
`FIRST` limits symbol lookup, not imports. `dladdr` checks each export's source path
before use, not the backing file's identity. Only after API 28 disables telemetry
does the worker open sherpa the same way, resolve the shared table and check
`2.0.1` / `af2d8d81`. A failed step ends the worker without a successful reply. Windows
releases its staged DLLs on failure, but the Mac keeps each opened library until
exit because ORT registers Objective-C classes and `dlclose` cannot guarantee a clean reload.

## Offline Mac arm64 ABI fixture

The test-only `platform::sherpa::arm64_fixture` exercises the pinned sherpa/ORT pair without
starting a worker, creating a recognizer or opening a microphone. It reads the two arm64
libraries extracted from `sherpa-onnx-v2.0.1-osx-arm64-shared-lib.tar.bz2` from the same v2.0.1
release. The archive SHA-256 is
`e2d57ad9c83803d6c48f259caa66e44879bd4c4724c61f0d51a277b411bffb1d`. The fixture uses the two
upstream `protocol::voice::mac_arm64` pins, separate from the Windows manifests. It checks each
library's byte count and SHA-256 while copying into a fresh private APFS directory. It
checks the sealed files before loading the staged paths, ONNX Runtime first, then checks the
pathnames reported for both exports. A nonprivate stage parent or same-size library with the
wrong hash must refuse.
The normal arm64 Mac CI runs those two refusal tests with local scratch and synthetic bytes.
It does not need the vendor archive or run the native load.

With the pins already extracted, build the brain test binary with
`cargo test --locked --offline -p kumochi-brain --lib --no-run`. Run the reported executable
alone with a clean environment (Cargo itself may add `DYLD_*` settings). `fixture_parent`
must be the physical (canonical) path to a fresh 0700 directory under a trusted local APFS
folder, outside an app profile. Use `pwd -P` inside it to resolve any symlinks.
Run under a trusted account with the fixture as the only writer to its scratch tree. The
held files are checked before `dlopen`, but `dlopen` uses their pathnames. The later `dladdr`
checks compare pathnames, not file identity. This does not protect against a concurrent
same-user rename or replacement.

```sh
env -i KUMOCHI_ARM64_SPEECH_LIBS="$extracted_lib_dir" \
  STORAGE_ADMISSION_FIXTURE_PARENT="$fixture_parent" \
  "$brain_test_binary" --exact \
  platform::sherpa::arm64_fixture::pinned_arm64_speech_abi_loads_from_a_private_stage \
  --ignored --test-threads=1
```

The fixture verifies ORT's API and the shared sherpa release and export checks. The loaded
libraries stay mapped until that test process exits. No models or binaries are redistributed
by this test. This is an ABI check, not a transcript, signed bundle, production loader or
capture check; model decode, dependency auditing and signing remain separate gates.

## Telemetry

ORT's Windows build always compiles a TraceLogging provider, `Microsoft.ML.ONNXRuntime`
({3a26b1ff-7484-7484-7484-15261f42614d}), on by default. Its events include `ProcessInfo` (the
names of Windows services in the process) and `SessionCreation` (model file name, metadata and
graph hash). What decides where they can go is the provider's group:

- **This build:** the group GUID after the provider name is all zeros (read from the pinned DLL,
  2026-12-13). Built without `--use_telemetry`, it takes the public `TraceLoggingConfig.h`, which
  makes a normal provider that joins no ETW provider group. Its events reach only an ETW session
  that enables this provider by GUID on the same machine; nothing collects them by default.
- **Microsoft's build** joins group `4f50731a-89cf-4782-b3e0-dce8c90476ba`, which public analyses
  identify as the group Windows' diagnostic-data service collects, so its events become eligible
  for Microsoft's telemetry. That's why Kumochi doesn't ship it (owner, 2026-12-13, OSC-1377).

The loader still turns the events off (`platform::sherpa::telemetry`): right after ORT loads and
before sherpa-onnx does, it calls `OrtGetApiBase()->GetApi(28)->DisableTelemetryEvents(NULL)`.
If the export, the table or a slot is missing, or the call returns a status, the load fails with
`Telemetry` and speech input doesn't start. ORT v1.28.2's source says:

- The call ignores its `OrtEnv*` and sets the flag on the platform `Env`
  (`onnxruntime/core/session/onnxruntime_c_api.cc:308–316`). That `Env` is one function-local
  static per process (`onnxruntime/core/platform/windows/env.cc:243–245`, `308–311`), holding one
  `WindowsTelemetry` (`env.h:143`) whose `enabled_` is a class static (`telemetry.cc:145`, set
  false at `238–240`). sherpa-onnx's envs, created with its recognizer (for example
  `offline-transducer-nemo-model.cc:36` at `af2d8d81`), go through the same module, and
  sherpa-onnx never calls `Enable`/`DisableTelemetryEvents` itself.
- Each of the provider's 24 event writes sits behind that flag. `ProcessInfo`, logged when the
  first env initializes (`environment.cc:389–391`), returns at `telemetry.cc:247`.
- It isn't durable: the provider's ETW enable callback sets `enabled_ = (IsEnabled != 0)`
  (`telemetry.cc:209–221`), so any session that enables the provider later turns the events back
  on. With this build such a session can only be a local trace started on purpose, so the call is
  defence in depth, not the control.

**Its own output:** with `debug = 0`, sherpa-onnx still prints one line group to stderr each time
it resamples a non-16 kHz utterance: `offline-stream.cc:AcceptWaveformImpl:155 Creating a
resampler:` followed by the input and output sample rates. It names no file, text or audio. The
brain doesn't capture its own stderr today; whoever routes it later should drop that line. Its
failure paths print more, also with `debug = 0`: a missing tokens file or model file is printed
with its path (`offline-model-config.cc:104–106`, `offline-transducer-model-config.cc:117–131`),
and recognizer creation prints the exception text (`c-api.cc:719`). So stderr from sherpa-onnx
must never be captured or routed anywhere.

## Licenses

### Windows static CPU build

The [runtime notice](../../assets/licenses/voice-native-runtime.txt) covers the sources
in `xtask/src/voice_engine/engine.lock`. The archive URL in `voice-native-runtime` is
only for the two development DLL pins checked by `cargo xtask notices`. The static build
uses neither DLL. The two tables below describe the DLLs, **not** the static link.

For the x64 Release build check, the link map for all 15 entry points showed code or
data from 34 of the kit's 90 libraries:

- all ten sherpa-onnx and dependency libraries, including `fst` and `fstfar`;
- all ten ONNX Runtime libraries, `model_package`, `onnx`, `libprotobuf` and `cpuinfo`;
- Abseil's `base`, `city`, `graphcycles_internal`, `hash`, `hashtablez_sampler`,
  `malloc_internal`, `raw_hash_set`, `raw_logging_internal`, `synchronization` and
  `throw_delegate`.

The map also names the static Microsoft runtimes and `uuid`. It can't account for
inlined headers. Build dependencies include both Eigen and nlohmann/json versions
below, FlatBuffers, Boost mp11, WIL, GSL and SafeInt. RE2 headers were read by two
objects absent from the map; there was no RE2 library or rune symbol in it. The
dependency records didn't show `date/date.h`. The static recipe omits hclust-cpp
and DLPack and disables protobuf's zlib support.

`third-party.txt` keeps the complete ONNX Runtime notices and [ONNX NOTICE](https://github.com/onnx/onnx/blob/v1.22.0/NOTICE).
Use the lock, not that wheel notice, for Abseil and protobuf versions. The runtime
notice links to both Eigen source archives, ONNX Runtime's two patches in order
and its MPL-2.0 `Barrier.h` and `EigenNonBlockingThreadPool.h`. It also records
the sources and changes for Galik's string trimming, njuffa's math routines,
Abseil's division reference and cppreference's `bit_cast`. Recheck these credits,
source availability, the link map and header dependencies on the final worker.

### `sherpa-onnx-c-api.dll`

| Component, version | License | How it's known | Allow list |
|---|---|---|---|
| sherpa-onnx 2.0.1 | Apache-2.0 | its `LICENSE` | yes |
| kaldi-native-fbank, kaldi-decoder, kaldifst, OpenFst, simple-sentencepiece | Apache-2.0 | linked, by symbol strings | yes |
| utf8proc 2.12.0 | MIT; `utf8proc_data.c` derives from [Unicode 18.0.0](https://github.com/JuliaStrings/utf8proc/blob/v2.12.0/data/Makefile) (Unicode-3.0) | sherpa-onnx v2.0.1's `cmake/utf8proc.cmake` and link line | keep both Unicode-3.0 and the 1991–2007 notice in utf8proc's license |
| hclust-cpp 2026-02-25 (fastcluster) | BSD-2-Clause | seen: `fastclustercpp` | yes |
| nlohmann/json 3.12.0, with Björn Hoehrmann's UTF-8 decoder and Florian Loitsch's Grisu2 (MIT) and Hedley (CC0-1.0) | MIT | seen: `json_abi_v3_12_0` | MIT yes; Hedley's CC0-1.0 is header macros only |
| KISS FFT `febd4cae`, through kaldi-native-fbank's `cmake/kissfft.cmake` | BSD-3-Clause | kaldi-native-fbank's link line (`kissfft-float`) | yes |
| Darts-clone 0.32 (Susumu Yata), vendored in simple-sentencepiece's `csrc/darts.h` | BSD-2-Clause | seen: `Darts::DoubleArrayImpl` and `darts.h` messages | yes |
| ThreadPool (Jakob Progsch, Václav Zeman), vendored in simple-sentencepiece's `csrc/threadpool.h` | Zlib | built on Windows; sherpa-onnx stubs it only for Android and WASM | yes |
| **Eigen** 5.0.1, unmodified, from sherpa-onnx's `cmake/eigen.cmake` | **MPL-2.0** | header-only, through kaldi-decoder | **no**: the same named MPL-2.0 exception |

The link graph behind this table is sherpa-onnx v2.0.1's `cmake/*.cmake`, each archive checked
against the SHA-256 it pins: sherpa-onnx-core links kaldi-native-fbank 1.22.4 (which links KISS
FFT), utf8proc, kaldi-decoder 0.3.0 (which links kaldifst 1.8.0, which links OpenFst from
csukuangfj/openfst `v1.8.5-2026-07-09`) and simple-sentencepiece 0.7. kaldi-decoder's own
`cmake/eigen.cmake` names Eigen 3.4.0, but it isn't used: sherpa-onnx puts its `cmake` folder on
`CMAKE_MODULE_PATH` first, so kaldi-decoder's `include(eigen)` loads sherpa-onnx's Eigen 5.0.1.
None of the Apache-2.0 sources has a `NOTICE` file.

Vendored code was checked by scanning every source file of those projects (sherpa-onnx's `csrc`
and `c-api`, and each linked project's library sources) for license headers and "copied from"
notes. Besides the two simple-sentencepiece headers above, credits include Kaldi, k2,
icefall, CATT and Pynini (Apache-2.0), Supertone's Supertonic code, OpenAI Whisper
and whisper.cpp (MIT), and [Galik's trim helpers](https://stackoverflow.com/a/25385766)
(CC BY-SA 4.0). Three non-Apache texts are present in the sources but not compiled into
this DLL: kaldifst's copy of libc++'s `basic_filebuf` (only under `_LIBCPP_VERSION`), `tee-stream.h`
(only in the websocket servers), and the BSD-licensed `AlignedBox::transform` template in Eigen's
`Geometry` module, which nothing instantiates. Eigen's LAPACKE and MKL files are off because
neither `EIGEN_USE_LAPACKE` nor `EIGEN_USE_MKL` is defined.

### `onnxruntime.dll` (csukuangfj/onnxruntime-libs' build)

Versions are ORT v1.28.2's `cmake/deps.txt` pins, which a `build.py` build without `--use_vcpkg`
fetches. Licenses are from its `ThirdPartyNotices.txt`, which the rebuild's tarball carries
unchanged and Kumochi retains.

| Component, version | License | In the DLL | Allow list |
|---|---|---|---|
| ONNX Runtime 1.28.2 | MIT | yes | yes |
| protobuf v21.12 | BSD-3-Clause | yes | yes |
| ONNX v1.22.0 | Apache-2.0 | yes | yes |
| abseil-cpp 20250814.0 | Apache-2.0 | yes | yes |
| re2 2024-07-02 | BSD-3-Clause, Lucent's rune code and Unicode tables | seen | keep Lucent's notice and Unicode terms |
| flatbuffers v23.5.26 | Apache-2.0 | yes | yes |
| pytorch/cpuinfo `4628dc06` | BSD-2-Clause | seen | yes |
| nlohmann/json v3.11.3 | MIT | seen: `json_abi_v3_11_3` | yes |
| Microsoft GSL v4.2.1, wil v1.0.250325.1, SafeInt 3.0.28 | MIT | header-only | yes |
| HowardHinnant/date v3.0.1 | MIT | header-only | yes |
| DLPack `5c210da4` | Apache-2.0 | header-only | yes |
| MurmurHash3 in the framework and CPU operator | public domain; the MIT statement in ORT's notice refers to the SMHasher test suite | seen | named exception for Appleby's dedication |
| **Eigen** `1d8b82b0` from eigen-mirror/eigen, with ORT's `cmake/patches/eigen/s390x-build.patch` and `s390x-build-werror.patch` | **MPL-2.0** | yes, header-only (the CPU thread pool and kernels) | **no**: a named MPL-2.0 exception in `xtask/src/notices/licenses.rs` |
| **Boost** mp11 `boost-1.82.0` | **BSL-1.0** | header-only | allowed for third-party native binaries (owner, 2026-12-14) and listed in the notices; `xtask/src/notices/licenses.rs` admits it for native-binary assets only |
| mimalloc v2.1.1 | MIT | no: ORT's mimalloc option is off and no mimalloc string appears | yes |
| FP16, FXdiv, psimd, pthreadpool, XNNPACK, KleidiAI, dnnl, MKL | various | no: XNNPACK-EP and other provider dependencies, off in this build; only provider names appear | n/a |

`deny.toml` governs Cargo crates only, so `cargo deny` can't enforce these tables; the asset policy
in `xtask/src/notices/licenses.rs` and this page do.

**What was checked:**
- **Direct imports** of both DLLs, with `dumpbin /dependents` on the reference machine,
  2026-11-04 (the table above).
- **Strings** of both pinned DLLs, 2026-12-13, for the components marked "seen", and earlier
  (2026-11-04) for what isn't there: **espeak-ng** (GPL-3.0) and piper-phonemize (sherpa-onnx
  dropped espeak-ng in v2.0.0, and only the message saying it's no longer used remains),
  **pthreads4w**, and **Intel MKL**, **oneDNN** and **XNNPACK**, whose names appear only in
  ORT's provider list.
- **ORT's retained `ThirdPartyNotices.txt`**, identical to the one in the rebuild's tarball. It's a
  broad inventory, so a name there doesn't prove a component is compiled into this CPU build.

**What that doesn't prove:** an import table and the absence of recognizable strings don't
establish that no other library is statically linked, and header-only components leave few
strings. These checks found no GPL or LGPL code, but they aren't a complete license closure for
the two DLLs.

### The Mac's two dylibs

A Mac build made with `--speech-libraries` carries `libsherpa-onnx-c-api.dylib` and
`libonnxruntime.dylib` from `sherpa-onnx-v2.0.1-osx-arm64-shared-lib.tar.bz2`
(see [the fixture](#offline-mac-arm64-abi-fixture) for its SHA-256), under the
`protocol::voice::mac_arm64` pins. Their row in `assets/licenses/inventory.json` is
`voice-native-runtime-mac`, with its own note and one text of its own. The sources are those of
the two tables above at the same tags, so the Windows row's texts cover them. What differs:

| Component, version | License | Why it differs on the Mac | Allow list |
|---|---|---|---|
| kaldifst 1.8.0's `basic-filebuf.h`, a modified copy of libc++'s `basic_filebuf` | MIT OR NCSA; taken under MIT | `kaldi-pipebuf.h` includes it only under `_LIBCPP_VERSION`, so the Windows DLL doesn't compile it | yes; its notice and credits are `kaldifst-libcxx-LICENSE.txt` |
| ONNX Runtime 1.28.2, universal build | MIT | sherpa-onnx's `cmake/onnxruntime-osx-universal.cmake` takes `onnxruntime-osx-universal2-1.28.2.zip` (SHA-256 `b5033fb68b907fb31b80f9735f4d97270de5a1958f3234f5ffd09ee6ae0d0191`) from csukuangfj/onnxruntime-libs, and `macos.yaml` thins each dylib to arm64 and signs it ad hoc | yes |
| coremltools 7.1 (ORT's `cmake/deps.txt`) | BSD-3-Clause | that build passes `--use_coreml`, which compiles the Core ML provider with coremltools' model format and helpers | yes; in ORT's retained notice |
| FP16 `0a92994d` (ORT's `cmake/deps.txt`) | MIT | may be included in the Core ML build; the dependency pin does not establish which compiled files include it | yes; the Mac notice carries the pinned MIT text |
| Core ML, Foundation and the system's libc++ | Apple's, not redistributed | linked from macOS | n/a |

**What was checked**, 2026-12-27, all from public sources at the pinned tags: the two cmake pins
above, kaldi-decoder 0.3.0's kaldifst pin, the include guard in `kaldi-pipebuf.h`, the notice
at the end of `basic-filebuf.h`, and coremltools' entry in ORT's `deps.txt` and notice.

**What that doesn't prove:** nothing ties the published dylibs to those inputs. Neither dylib's
imports or strings were read, and there's no per-file upstream hash, SBOM or link map.

**Owed before a Mac build with these dylibs ships:** the exact-build evidence and the notice-bundle
check. The FP16 text is included even though the pin alone does not prove inclusion. The
existing utf8proc notice describes the data derived by processing Unicode data files, and the
retained ORT notice carries MurmurHash3's public-domain statement.

## The GPU runtime

The GPU voice part runs LFM3-Audio through llama.cpp's multimodal library. The brain
downloads it with the part's weights (see voice.md, "The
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
