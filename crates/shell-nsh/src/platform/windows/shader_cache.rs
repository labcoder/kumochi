use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use kumochi_protocol::constants::LOGS_DIR;
use kumochi_shell_core::platform::data_dir;
use kumochi_storage as store;
use nsh_platform_windows::fxc::{Cache, Request};
use sha2::{Digest, Sha256};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::core::{HSTRING, PCWSTR, s};

type Key = [u8; 32];
type Stage = (Key, Vec<u8>);
const LIMIT: usize = 256 * 1024;
const FILE: &str = "fxc.bin";
static PROFILE: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    static ADMISSION: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
impl super::Windows {
    pub(crate) fn shader_admission() -> Option<u64> {
        ADMISSION.get()
    }
}

pub(super) fn profile(generation: Option<u64>) {
    PROFILE.store(
        generation.map_or(0, |n| n.wrapping_add(1)),
        Ordering::Release,
    );
    #[cfg(test)]
    ADMISSION.set(generation);
}

fn compiler() -> Option<(usize, Key)> {
    let mut system = [0; 512];
    // SAFETY: Windows writes only within the supplied buffer.
    let n = usize::try_from(unsafe { GetSystemDirectoryW(Some(&mut system)) }).ok()?;
    if n == 0 || n >= system.len() {
        return None;
    }
    let mut path = PathBuf::from(HSTRING::from_wide(&system[..n]).to_os_string());
    path.push("d3dcompiler_47.dll");
    let name = HSTRING::from(path.as_os_str());
    // SAFETY: the path is terminated and the worker's device retains the FXC library.
    let module = unsafe { GetModuleHandleW(PCWSTR(name.as_ptr())) }.ok()?;
    // SAFETY: the loaded library holds this export; compare its address, never call it.
    let address = unsafe { GetProcAddress(module, s!("D3DCompile")) }?;
    #[expect(
        clippy::as_conversions,
        reason = "a Windows function pointer has a data pointer's width; only compare its address"
    )]
    let export = (address as *const ()).addr();
    let mut image = File::open(path).ok()?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 16384];
    loop {
        let n = image.read(&mut buffer).ok()?;
        if n == 0 {
            return Some((export, hash.finalize().into()));
        }
        hash.update(&buffer[..n]);
    }
}

fn key(program: &Key, image: &Key, call: &Request<'_>) -> Key {
    let mut hash = Sha256::new();
    hash.update(b"fxc-v1:wgpu-29.0.4:no-defines:no-includes:flags2=0");
    hash.update(program);
    hash.update(image);
    hash.update(call.flags.to_le_bytes());
    for part in [
        std::env::consts::ARCH.as_bytes(),
        call.source.as_bytes(),
        call.name.map_or(&[], std::ffi::CStr::to_bytes_with_nul),
        call.entry.as_bytes(),
        call.profile.as_bytes(),
    ] {
        hash.update(part.len().to_le_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}

fn decode(record: &[u8]) -> Option<Vec<Stage>> {
    let (digest, mut rest) = record.split_at_checked(32)?;
    if record.len() > LIMIT || Sha256::digest(rest).as_slice() != digest {
        return None;
    }
    let mut stages = Vec::new();
    for _ in 0..2 {
        let key = rest.split_off(..32)?.try_into().ok()?;
        let length = usize::from_le_bytes(rest.split_off(..size_of::<usize>())?.try_into().ok()?);
        let bytes = rest.split_off(..length)?;
        if !bytes.starts_with(b"DXBC") {
            return None;
        }
        stages.push((key, bytes.to_vec()));
    }
    rest.is_empty().then_some(stages)
}

fn read(folder: &Path) -> Option<Vec<Stage>> {
    let held = store::existing_product_folder(folder).ok()?;
    store::private_dir(&held).ok()?;
    let file = store::hold_plain(&folder.join(FILE)).ok()??;
    let mut bytes = Vec::new();
    file.take(u64::try_from(LIMIT + 1).ok()?)
        .read_to_end(&mut bytes)
        .ok()?;
    decode(&bytes)
}

fn write(folder: &Path, generation: u64, current: &AtomicU64, stages: &[Stage]) -> Option<()> {
    if stages.len() != 2 || generation != current.load(Ordering::Acquire) {
        return None;
    }
    let mut record = Vec::new();
    for (key, bytes) in stages {
        if bytes.is_empty() || bytes.len() > LIMIT {
            return None;
        }
        record.extend(key);
        record.extend(bytes.len().to_le_bytes());
        record.extend(bytes);
    }
    if record.len() + 32 > LIMIT {
        return None;
    }
    // Erase must remove logs too. Pin them across creation, then pin the cache through rename.
    let logs = store::existing_product_folder(&folder.parent()?.join(LOGS_DIR)).ok()?;
    if generation != current.load(Ordering::Acquire) {
        return None;
    }
    store::owner_only_dir(folder).ok()?;
    let parent = store::existing_product_folder(folder).ok()?;
    drop(logs);
    store::private_dir(&parent).ok()?;
    let target = folder.join(FILE);
    let temp = folder.join("fxc.part");
    if let Ok(old) = store::open_model_write(&temp) {
        store::discard_model_partial(old, &parent, &temp).ok()?;
    }
    let mut file = store::create_model_write(&temp).ok()?;
    file.write_all(&Sha256::digest(&record)).ok()?;
    file.write_all(&record).ok()?;
    file.sync_all().ok()?;
    if generation != current.load(Ordering::Acquire) {
        store::discard_model_partial(file, &parent, &temp).ok()?;
        return None;
    }
    match store::model_final(&target) {
        Ok(old) => {
            store::check_model_final(&old, &target).ok()?;
            store::discard_model(old, &parent, &target).ok()?;
        }
        Err(store::Untrusted::Missing) => {}
        Err(_) => return None,
    }
    #[cfg(test)]
    store::paused(&target);
    store::publish_model(file, &parent, &target).ok()?;
    Some(())
}

struct Job {
    _root: File,
    folder: PathBuf,
    generation: u64,
    compiler: usize,
    image: Key,
    program: Key,
    saved: Vec<Stage>,
    linked: Vec<Stage>,
    hits: usize,
}

pub(super) fn open(wgsl: &str) -> Option<Box<dyn Cache>> {
    let generation = PROFILE.load(Ordering::Acquire);
    if generation == 0 {
        return None;
    }
    job(
        &data_dir()?,
        generation,
        compiler()?,
        Sha256::digest(wgsl).into(),
    )
}

fn job(
    root: &Path,
    generation: u64,
    (compiler, image): (usize, Key),
    program: Key,
) -> Option<Box<dyn Cache>> {
    let held = store::existing_product_folder(root).ok()?;
    let folder = root.join(store::SHADER_CACHE_DIR);
    let saved = read(&folder).unwrap_or_default();
    Some(Box::new(Job {
        _root: held,
        folder,
        generation,
        compiler,
        image,
        program,
        saved,
        linked: Vec::new(),
        hits: 0,
    }))
}

// SAFETY: only the worker's own FXC output in the protected profile, for this exact call.
// Same-user code at medium integrity, as for the program itself, is trusted.
unsafe impl Cache for Job {
    fn lookup(&mut self, call: Request<'_>) -> Option<Vec<u8>> {
        if call.compiler != self.compiler {
            self.generation = 0;
            return None;
        }
        let key = key(&self.program, &self.image, &call);
        self.linked.push((key, Vec::new()));
        let index = self.saved.iter().position(|(saved, _)| *saved == key)?;
        let (_, bytes) = self.saved.swap_remove(index);
        self.compiled(&bytes);
        self.hits += 1;
        Some(bytes)
    }

    fn compiled(&mut self, bytes: &[u8]) {
        if bytes.len() <= LIMIT
            && let Some((_, data)) = self.linked.last_mut()
        {
            data.extend(bytes);
        }
    }

    fn retry(&mut self) -> bool {
        self.saved.clear();
        self.linked.clear();
        std::mem::take(&mut self.hits) > 0
    }

    fn publish(self: Box<Self>) {
        static SKIPPED: std::sync::Once = std::sync::Once::new();
        if self.hits < 2
            && self.generation != 0
            && write(&self.folder, self.generation, &PROFILE, &self.linked).is_none()
        {
            SKIPPED.call_once(|| tracing::info!("shader cache write skipped"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn pair() -> [Stage; 2] {
        [
            ([1; 32], b"DXBCone".to_vec()),
            ([2; 32], b"DXBCtwo".to_vec()),
        ]
    }

    fn fixture(scratch: &Path) -> (File, PathBuf) {
        let root = scratch.join("profile");
        let held = store::owner_only_dir(&root).unwrap();
        drop(store::owner_only_dir(&root.join(LOGS_DIR)).unwrap());
        (held, root.join(store::SHADER_CACHE_DIR))
    }

    #[test]
    fn a_save_cannot_recreate_the_folder_after_the_profile_was_swept() {
        let scratch = crate::scratch::dir("swept");
        let (_held, folder) = fixture(&scratch);
        let logs = folder.parent().unwrap().join(LOGS_DIR);
        let current = AtomicU64::new(3);
        write(&folder, 3, &current, &pair()).unwrap();
        store::remove_tree(&folder).unwrap();
        store::remove_model_tree(&logs).unwrap();
        assert!(write(&folder, 3, &current, &pair()).is_none());
        assert!(!folder.exists());
    }

    #[test]
    fn an_erase_between_the_last_generation_check_and_rename_cannot_finish_early() {
        let scratch = crate::scratch::dir("rename");
        let (_held, folder) = fixture(&scratch);
        let current = Arc::new(AtomicU64::new(3));
        write(&folder, 3, &current, &pair()).unwrap();
        let revoke = Arc::clone(&current);
        let sweep = folder.clone();
        store::pause_after_check(
            folder.join(FILE),
            Box::new(move || {
                assert!(!sweep.join(FILE).exists());
                assert!(sweep.join("fxc.part").exists());
                revoke.store(0, Ordering::Release);
                assert!(store::remove_tree(&sweep).is_err());
                assert!(sweep.exists());
            }),
        );
        write(&folder, 3, &current, &pair()).unwrap();
        assert_eq!(current.load(Ordering::Acquire), 0);
        assert_eq!(read(&folder).unwrap(), pair());
        store::remove_tree(&folder).unwrap();
        current.store(4, Ordering::Release);
        assert!(write(&folder, 3, &current, &pair()).is_none());
        assert!(!folder.exists());
    }

    #[test]
    fn a_generation_change_during_staging_preserves_the_previous_pair() {
        let scratch = crate::scratch::dir("staging");
        let (_held, folder) = fixture(&scratch);
        let current = Arc::new(AtomicU64::new(3));
        write(&folder, 3, &current, &pair()).unwrap();
        let revoke = Arc::clone(&current);
        let part = folder.join("fxc.part");
        store::pause_after_check(
            part.clone(),
            Box::new(move || revoke.store(4, Ordering::Release)),
        );
        let mut next = pair();
        next.reverse();
        assert!(write(&folder, 3, &current, &next).is_none());
        assert_eq!(current.load(Ordering::Acquire), 4);
        assert_eq!(read(&folder).unwrap(), pair());
        assert!(!part.exists());
    }

    fn call() -> Request<'static> {
        Request {
            compiler: 1,
            source: "main",
            name: None,
            entry: "fragment",
            profile: "ps_5_1",
            flags: 2048,
        }
    }

    #[test]
    fn damage_truncation_and_oversize_are_misses_even_with_a_valid_length_or_digest() {
        let scratch = crate::scratch::dir("record");
        let (_held, folder) = fixture(&scratch);
        write(&folder, 1, &AtomicU64::new(1), &pair()).unwrap();
        let mut bytes = std::fs::read(folder.join(FILE)).unwrap();
        assert_eq!(decode(&bytes).unwrap(), pair());
        for length in 0..bytes.len() {
            assert!(decode(&bytes[..length]).is_none());
        }
        bytes[32] ^= 1;
        assert!(decode(&bytes).is_none());
        let length = bytes.len() - pair()[1].1.len() - size_of::<usize>();
        let start = length + size_of::<usize>();
        bytes.resize(LIMIT + 1, 0);
        bytes[length..start].copy_from_slice(&(LIMIT + 1 - start).to_le_bytes());
        let (digest, body) = bytes.split_at_mut(32);
        digest.copy_from_slice(&Sha256::digest(body));
        assert!(decode(&bytes).is_none());
    }

    #[test]
    fn a_partial_hit_retries_both_stages_once_only_on_a_healthy_device() {
        let scratch = crate::scratch::dir("retry");
        let (_held, folder) = fixture(&scratch);
        let mut stages = pair();
        stages[0].0 = key(&[1; 32], &[2; 32], &call());
        write(&folder, 1, &AtomicU64::new(1), &stages).unwrap();
        for (hit, healthy, accept, attempts) in [
            (true, true, true, 2),
            (true, true, false, 2),
            (true, false, false, 1),
            (false, true, false, 1),
        ] {
            let job = job(
                folder.parent().unwrap(),
                1,
                (1, [2; 32]),
                [u8::from(hit); 32],
            )
            .unwrap();
            let mut count = 0;
            let linked = nsh_platform_windows::fxc::link_for_test(job, healthy, |cache| {
                count += 1;
                assert!(
                    cache
                        .lookup(Request {
                            entry: "vertex",
                            ..call()
                        })
                        .is_none()
                );
                cache.compiled(b"DXBCvertex");
                let saved = cache.lookup(call());
                assert_eq!(
                    saved.as_deref(),
                    (hit && count == 1).then_some(b"DXBCone".as_slice())
                );
                count == 2 && accept
            });
            assert_eq!(linked, accept);
            assert_eq!(count, attempts);
        }
    }

    #[test]
    fn changed_program_call_and_compiler_never_reuse_a_stage() {
        let k = |request| key(&[1; 32], &[2; 32], &request);
        let good = k(call());
        for changed in [
            key(&[0; 32], &[2; 32], &call()),
            key(&[1; 32], &[3; 32], &call()),
            k(Request {
                source: "main ",
                ..call()
            }),
            k(Request {
                name: Some(c"n"),
                ..call()
            }),
            k(Request {
                profile: "vs_5_1",
                ..call()
            }),
            k(Request {
                entry: "vertex",
                ..call()
            }),
            k(Request { flags: 0, ..call() }),
        ] {
            assert_ne!(changed, good);
        }
    }
}
