// Added for Kumochi: one open file as a video's source (docs/development/shell-nsh.md).
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;
use std::{fmt, fs::File, io, sync::Arc};

/// An MP4 the app already opened, for a video to play. The player reads it through this handle
/// and is given no path, so it reaches this file and no other.
///
/// Only Rust makes one: a video's `src` stays a URL the app's capabilities decide on.
#[derive(Clone)]
pub struct VideoFile(Arc<Opened>);

struct Opened {
    file: File,
    len: u64,
}

impl VideoFile {
    /// `file` as a video, or `None` when it doesn't start as an MP4 does, with an `ftyp` box that
    /// fits in it. That is a look at eight bytes: what follows may be anything, so a platform still
    /// gives the file to its MP4 reader alone. Reads the file, so never on the UI thread.
    ///
    /// # Errors
    /// When the file's length or first bytes can't be read.
    pub fn mp4(file: File) -> io::Result<Option<Self>> {
        let len = file.metadata()?.len();
        let video = Self(Arc::new(Opened { file, len }));
        let mut head = [0; 8];
        video.read_at(&mut head, 0)?;
        let [a, b, c, d, name @ ..] = head;
        let fits = (8..=len).contains(&u64::from(u32::from_be_bytes([a, b, c, d])));
        Ok((name == *b"ftyp" && fits).then_some(video))
    }

    /// Its length in bytes when it was opened.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.0.len
    }

    /// Fills `buf` from `offset` on and says how much it read: less than `buf` holds only at the
    /// file's end, and nothing past [`Self::len`], however long the file grew. Any thread may read:
    /// each read names its own place, so another handle's cursor can't move it.
    ///
    /// # Errors
    /// When the file can't be read there.
    pub fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        let left = usize::try_from(self.0.len.saturating_sub(offset)).unwrap_or(usize::MAX);
        let want = buf.len().min(left);
        let mut filled = 0;
        while filled < want {
            let (rest, at) = (&mut buf[filled..want], offset + filled as u64);
            #[cfg(unix)]
            let read = self.0.file.read_at(rest, at);
            #[cfg(windows)]
            let read = self.0.file.seek_read(rest, at);
            #[cfg(not(any(unix, windows)))]
            let read = {
                let _ = (rest, at);
                Err(io::Error::from(io::ErrorKind::Unsupported))
            };
            match read {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(filled)
    }
}

/// For a system that reads an open file by its number.
#[cfg(unix)]
impl std::os::fd::AsFd for VideoFile {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.file.as_fd()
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
            ("whole", &b"\0\0\0\x0cftypisom"[..], true),
            ("shortest", b"\0\0\0\x08ftyp", true),
            ("cut", b"\0\0\0\x08fty", false),
            ("longer than the file", b"\0\0\0\x0dftypisom", false),
            ("shorter than its head", b"\0\0\0\x07ftyp", false),
            ("captions", b"<!--ftyp--><SAMI></SAMI>", false),
            ("a sound", b"RIFFftypWAVEfmt ", false),
            (
                "a broadcast's address",
                b"[ab]ftyp=1\r\n[Address]\r\n",
                false,
            ),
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
    fn a_file_that_grew_or_shrank_is_read_within_its_first_length() {
        let (path, file) = opened("resized", b"\0\0\0\x08ftyp0123");
        let video = VideoFile::mp4(file).unwrap().unwrap();
        let resized = File::options().write(true).open(&path).unwrap();
        let mut buf = [0; 8];
        resized.set_len(100).unwrap();
        assert_eq!(video.len(), 12);
        assert_eq!(video.read_at(&mut buf, 8).unwrap(), 4);
        assert_eq!(&buf, b"0123\0\0\0\0");
        assert_eq!(video.read_at(&mut buf, 12).unwrap(), 0);
        resized.set_len(10).unwrap();
        assert_eq!(video.read_at(&mut buf, 8).unwrap(), 2);
        assert_eq!(video.read_at(&mut buf, 10).unwrap(), 0);
        std::fs::remove_file(path).ok();
    }

    /// Windows moves the shared cursor and never reads from it, so only Unix can show this.
    #[cfg(unix)]
    #[test]
    fn a_read_leaves_the_cursor_of_a_second_handle_alone() {
        use std::io::Seek;
        let (path, file) = opened("cursor", b"\0\0\0\x08ftyp0123");
        std::fs::remove_file(path).ok();
        let mut second = file.try_clone().unwrap();
        let video = VideoFile::mp4(file).unwrap().unwrap();
        assert_eq!(video.read_at(&mut [0; 4], 8).unwrap(), 4);
        assert_eq!(second.stream_position().unwrap(), 0);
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
