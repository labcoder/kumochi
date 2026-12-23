// Added for Kumochi: one open file as a video's source (docs/development/shell-nsh.md).
use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    sync::{Arc, Mutex, PoisonError},
};

/// An MP4 the app already opened, for a video to play. The player reads it through this handle
/// and is given no path, so it reaches this file and no other.
///
/// Only Rust makes one: a video's `src` stays a URL the app's capabilities decide on.
#[derive(Clone)]
pub struct VideoFile(Arc<Opened>);

struct Opened {
    file: Mutex<File>,
    len: u64,
}

impl VideoFile {
    /// `file` as a video, or `None` when it doesn't start as an MP4 does, with an `ftyp` box. A
    /// platform picks its reader by what a file holds, and some it could pick (a playlist's) fetch
    /// what the file names. Reads the file, so never on the UI thread.
    ///
    /// # Errors
    /// When the file's length or first bytes can't be read.
    pub fn mp4(file: File) -> io::Result<Option<Self>> {
        let len = file.metadata()?.len();
        let video = Self(Arc::new(Opened {
            file: Mutex::new(file),
            len,
        }));
        let mut head = [0; 8];
        let read = video.read_at(&mut head, 0)?;
        Ok((read == head.len() && head[4..] == *b"ftyp").then_some(video))
    }

    /// Its length in bytes when it was opened.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.0.len
    }

    /// Fills `buf` from `offset` on and says how much it read: less than `buf` holds only at the
    /// file's end. Any thread may read.
    ///
    /// # Errors
    /// When the file can't be read there.
    pub fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        // Every read seeks first, so one that panicked left nothing behind.
        let mut file = self.0.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(offset))?;
        let mut filled = 0;
        while filled < buf.len() {
            match file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(filled)
    }
}

/// The same opening of a file, not the same content.
impl PartialEq for VideoFile {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Names no path: `File`'s own `Debug` prints one.
impl fmt::Debug for VideoFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VideoFile({} bytes)", self.0.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(name: &str, bytes: &[u8]) -> (std::path::PathBuf, File) {
        let path = std::env::temp_dir().join(format!("nsh-{name}-{}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let file = File::open(&path).unwrap();
        (path, file)
    }

    #[test]
    fn only_a_file_that_starts_as_an_mp4_is_a_video() {
        for (name, bytes, is_video) in [
            ("whole", &b"\0\0\0\x18ftypisom"[..], true),
            ("shortest", b"\0\0\0\x08ftyp", true),
            ("cut", b"\0\0\0\x08fty", false),
            ("empty", b"", false),
            ("late", b"\0\0\0\x08free\0\0\0\x08ftyp", false),
            ("playlist", b"#EXTM3U\nhttp://127.0.0.1/a.ts", false),
        ] {
            let (path, file) = opened(name, bytes);
            let video = VideoFile::mp4(file).unwrap();
            std::fs::remove_file(path).ok();
            assert_eq!(video.is_some(), is_video, "{name}");
        }
    }

    #[test]
    fn reads_stop_at_the_end_and_start_where_asked() {
        let (path, file) = opened("reads", b"\0\0\0\x08ftyp0123456789");
        let video = VideoFile::mp4(file).unwrap().unwrap();
        let mut buf = [0; 4];
        assert_eq!(video.len(), 18);
        assert_eq!(video.read_at(&mut buf, 14).unwrap(), 4);
        assert_eq!(&buf, b"6789");
        assert_eq!(video.read_at(&mut buf, 8).unwrap(), 4);
        assert_eq!(&buf, b"0123");
        assert_eq!(video.read_at(&mut buf, 16).unwrap(), 2);
        assert_eq!(video.read_at(&mut buf, 18).unwrap(), 0);
        assert_eq!(video.read_at(&mut buf, u64::from(u32::MAX)).unwrap(), 0);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn its_debug_text_names_no_path() {
        let (path, file) = opened("marker-clip", b"\0\0\0\x08ftyp");
        let video = VideoFile::mp4(file).unwrap().unwrap();
        std::fs::remove_file(path).ok();
        let prop = crate::NativeProp::File(video);
        assert_eq!(format!("{prop:?}"), "File(VideoFile(8 bytes))");
    }

    #[test]
    fn two_openings_of_one_file_differ() {
        let (path, file) = opened("twice", b"\0\0\0\x08ftyp");
        let first = VideoFile::mp4(file).unwrap().unwrap();
        let second = VideoFile::mp4(File::open(&path).unwrap()).unwrap().unwrap();
        std::fs::remove_file(path).ok();
        assert_eq!(first, first.clone());
        assert_ne!(first, second);
    }
}
