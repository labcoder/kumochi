use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};

use super::{OPS, Recipe, Source, Work, measure};

impl Source {
    pub(super) fn check(&self, path: &Path) -> Result<()> {
        let Self(size, hash, _) = self;
        let info = fs::symlink_metadata(path)?;
        ensure!(
            info.is_file() && info.len() == *size && measure(path)?.1 == *hash,
            "source size or SHA-256 mismatch"
        );
        Ok(())
    }

    fn fetch(&self, work: &Work, cache: &Path) -> Result<PathBuf> {
        let Self(size, hash, url) = self;
        let path = work.dir.join(hash);
        let cached = cache.join(hash);
        if cached.try_exists()? {
            let info = fs::symlink_metadata(&cached)?;
            ensure!(
                info.is_file() && info.len() == *size,
                "invalid source {hash}"
            );
            fs::copy(cached, &path)?;
        } else {
            ensure!(
                env::var("CARGO_NET_OFFLINE").as_deref() != Ok("true"),
                "missing offline source {hash}"
            );
            work.run(
                Command::new(system_tool("curl.exe")?)
                    .args([
                        "-q",
                        "--fail",
                        "--silent",
                        "--show-error",
                        "--proto",
                        "=https",
                        "--retry",
                        "2",
                        "--max-time",
                        "240",
                        "--max-filesize",
                        &size.to_string(),
                        "--output",
                    ])
                    .arg(&path)
                    .arg(url),
            )?;
        }
        self.check(&path)
            .with_context(|| format!("checking {url}"))?;
        Ok(path)
    }
}

fn system_tool(name: &str) -> Result<PathBuf> {
    Ok(
        PathBuf::from(env::var_os("SystemRoot").context("missing SystemRoot")?)
            .join("System32")
            .join(name),
    )
}

impl Work {
    fn extract(&self, archive: &Path, folder: &str, members: &[&str]) -> Result<()> {
        fs::create_dir(self.dir.join(folder))?;
        self.run(
            Command::new(system_tool("tar.exe")?)
                .arg("-xf")
                .arg(archive)
                .args(["-C", folder, "--strip-components", "1"])
                .args(members),
        )
    }

    fn sources(&self, recipe: &Recipe, cache: &Path) -> Result<()> {
        for (name, source) in &recipe.sources {
            let archive = source.fetch(self, cache)?;
            let members: &[&str] = match name.as_str() {
                "sherpa" => &[
                    "sherpa-onnx-2.0.1/CMakeLists.txt",
                    "sherpa-onnx-2.0.1/cmake",
                    "sherpa-onnx-2.0.1/sherpa-onnx",
                ],
                "ort" => &["--exclude", "*/onnxruntime/test"],
                _ => &[],
            };
            self.extract(&archive, name, members)?;
        }
        let deps = fs::read_to_string(self.dir.join("ort/cmake/deps.txt"))?;
        let mut found = 0;
        for row in deps
            .lines()
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let mut fields = row.split(';');
            let name = fields.next().context("dependency name")?;
            let url = fields
                .next()
                .and_then(|s| s.strip_prefix("https://"))
                .context("dependency URL")?;
            let path = self.dir.join("mirror").join(url);
            fs::create_dir_all(path.parent().context("mirror folder")?)?;
            if let Some(source) = recipe.mirror.get(name) {
                let archive = source.fetch(self, cache)?;
                if name == "flatbuffers" {
                    self.extract(&archive, "flatbuffers", &["*/python/flatbuffers"])?;
                }
                fs::rename(archive, path)?;
                found += 1;
            } else {
                fs::File::create_new(path)?;
            }
        }
        ensure!(
            found == recipe.mirror.len(),
            "ONNX Runtime dependency list changed"
        );
        Ok(())
    }

    fn configure(&self, cmd: &mut Command, out: &str) -> Result<()> {
        self.run(cmd.args([
            "-B",
            out,
            "-G",
            "Ninja",
            "--compile-no-warning-as-error",
            "-DCMAKE_BUILD_TYPE=Release",
            "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded",
            "-DCMAKE_CXX_FLAGS_RELEASE=/O2 /Ob2 /DNDEBUG /Gy /Gw /bigobj",
            "-DCMAKE_C_FLAGS_RELEASE=/O2 /Ob2 /DNDEBUG /Gy /Gw",
            "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON",
            "-DFETCHCONTENT_TRY_FIND_PACKAGE_MODE=NEVER",
            "-DCMAKE_POLICY_VERSION_MINIMUM=3.10",
            "-DCMAKE_FIND_USE_PACKAGE_REGISTRY=OFF",
            "-DCMAKE_FIND_USE_SYSTEM_PACKAGE_REGISTRY=OFF",
        ]))?;
        let commands = fs::read_to_string(self.dir.join(out).join("compile_commands.json"))?;
        ensure!(
            !commands
                .split_ascii_whitespace()
                .any(|s| matches!(s, "/MD" | "-MD" | "/MDd" | "-MDd")),
            "dynamic CRT in {out}"
        );
        if out == "o" {
            ensure!(
                commands.contains("op_reduction.generated"),
                "operator reduction missing"
            );
        }
        let mut ninja = Command::new("ninja.exe");
        ninja.args(["-C", out, "-j4"]);
        if out == "s" {
            ninja.arg("sherpa-onnx-c-api");
        }
        self.run(&mut ninja)
    }

    pub(super) fn compile(&self, recipe: &Recipe, cache: &Path) -> Result<()> {
        self.sources(recipe, cache)?;
        fs::write(self.dir.join("ops.config"), OPS)?;
        self.run(
            Command::new("python.exe")
                .env("PYTHONPATH", self.dir.join("flatbuffers/python"))
                .args([
                    "-B",
                    "-S",
                    "ort/tools/ci_build/reduce_op_kernels.py",
                    "ops.config",
                    "--cmake_build_dir",
                    "o",
                    "--is_extended_minimal_build_or_higher",
                ]),
        )?;
        let root = self
            .dir
            .to_str()
            .context("non-Unicode build path")?
            .replace('\\', "/");
        self.configure(
            Command::new("cmake.exe").args([
                "-S",
                "ort/cmake",
                "-DABSL_MSVC_STATIC_RUNTIME=ON",
                "-DONNX_USE_MSVC_STATIC_RUNTIME=ON",
                "-Donnxruntime_BUILD_SHARED_LIB=OFF",
                "-Donnxruntime_BUILD_UNIT_TESTS=OFF",
                "-Donnxruntime_REDUCED_OPS_BUILD=ON",
                "-Donnxruntime_DISABLE_ML_OPS=ON",
                "-Donnxruntime_USE_TELEMETRY=OFF",
                "-Donnxruntime_ENABLE_INSTRUMENT=OFF",
                "-Donnxruntime_USE_CUDA=OFF",
                "-Donnxruntime_USE_DML=OFF",
                "-Donnxruntime_USE_MIMALLOC=OFF",
                &format!("-Donnxruntime_CMAKE_DEPS_MIRROR_DIR={root}/mirror"),
            ]),
            "o",
        )?;
        let session = format!("{root}/o/onnxruntime_session.lib");
        let mut cmd = Command::new("cmake.exe");
        cmd.env(
            "SHERPA_ONNXRUNTIME_INCLUDE_DIR",
            format!("{root}/ort/include/onnxruntime/core/session"),
        )
        .env_remove("SHERPA_ONNXRUNTIME_LIB_DIR")
        .args([
            "-S",
            "sherpa",
            "-DBUILD_SHARED_LIBS=OFF",
            "-DSHERPA_ONNX_USE_STATIC_CRT=ON",
            "-DSHERPA_ONNX_ENABLE_TTS=ON",
            "-DSHERPA_ONNX_ENABLE_PORTAUDIO=OFF",
            "-DSHERPA_ONNX_ENABLE_BINARY=OFF",
            "-DSHERPA_ONNX_ENABLE_TESTS=OFF",
            "-DSHERPA_ONNX_ENABLE_WEBSOCKET=OFF",
            "-DSHERPA_ONNX_ENABLE_SPEAKER_DIARIZATION=OFF",
            "-DSHERPA_ONNX_BUILD_C_API_EXAMPLES=OFF",
            "-DSHERPA_ONNX_USE_PRE_INSTALLED_ONNXRUNTIME_IF_AVAILABLE=ON",
            "-DFETCHCONTENT_FULLY_DISCONNECTED=ON",
            &format!("-Dlocation_onnxruntime_lib:FILEPATH={session}"),
            &format!("-Donnxruntime_lib_files:STRING={session}"),
        ]);
        for name in recipe
            .sources
            .keys()
            .filter(|s| !matches!(s.as_str(), "ort" | "sherpa"))
        {
            cmd.arg(format!(
                "-DFETCHCONTENT_SOURCE_DIR_{}={root}/{name}",
                name.to_ascii_uppercase()
            ));
        }
        self.configure(&mut cmd, "s")
    }
}
