use std::ffi::c_void;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

const PROC_PIDREGIONPATHINFO: i32 = 8;

// sys/proc_info.h: proc_regioninfo, then vnode_info_path's vinfo_stat.
#[repr(C)]
struct RegionPath {
    region: [u64; 12],
    device: u32,
    mode_and_links: u32,
    inode: u64,
    rest: [u8; 1160],
}

unsafe extern "C" {
    fn _dyld_get_image_header(index: u32) -> *const c_void;
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buf: *mut c_void, size: i32) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileId(u64, u64);

impl FileId {
    pub(super) fn running_image() -> Option<Self> {
        // SAFETY: dyld's index zero is the process's main image; only its address is used.
        let header = unsafe { _dyld_get_image_header(0) };
        if header.is_null() {
            return None;
        }
        let mut info = RegionPath {
            region: [0; 12],
            device: 0,
            mode_and_links: 0,
            inode: 0,
            rest: [0; 1160],
        };
        let size = i32::try_from(size_of::<RegionPath>()).ok()?;
        let pid = i32::try_from(std::process::id()).ok()?;
        let address = u64::try_from(header.addr()).ok()?;
        // SAFETY: RegionPath matches the SDK's proc_regionwithpathinfo and holds size bytes.
        let got = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDREGIONPATHINFO,
                address,
                (&raw mut info).cast(),
                size,
            )
        };
        (got == size && info.inode != 0).then_some(Self(u64::from(info.device), info.inode))
    }

    pub(super) fn directory(path: &Path) -> Option<Self> {
        let dir = fs::symlink_metadata(path).ok()?;
        dir.is_dir().then(|| Self(dir.dev(), dir.ino()))
    }

    pub(super) fn executable(path: &Path) -> Option<Self> {
        let file = fs::symlink_metadata(path).ok()?;
        (file.is_file() && file.nlink() == 1).then(|| Self(file.dev(), file.ino()))
    }
}
