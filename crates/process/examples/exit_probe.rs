//! Scratch: does a job that reads empty mean its process has let go of its files?
#![allow(unsafe_code, clippy::all, clippy::pedantic)]
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    use std::fs::{File, OpenOptions};
    use std::io::{Read as _, Write as _};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::time::{Duration, Instant};

    const READ: u32 = 1;
    let dir = std::env::temp_dir().join("exit-probe");
    let files: Vec<_> = (0..7).map(|n| dir.join(format!("{n}.bin"))).collect();
    let hold = |path| OpenOptions::new().read(true).share_mode(READ).open(path);
    if std::env::args().nth(1).as_deref() == Some("--hold") {
        let held: Vec<File> = files.iter().map(|path| hold(path).unwrap()).collect();
        let mib: usize = std::env::var("PROBE_MIB").unwrap().parse().unwrap();
        let mut memory = vec![0_u8; mib << 20];
        memory.iter_mut().step_by(4096).for_each(|byte| *byte = 1);
        if std::env::var_os("PROBE_BUSY").is_some() {
            for _ in 0..4 {
                std::thread::spawn(|| loop { std::hint::spin_loop() });
            }
        }
        std::io::stdout().write_all(b"r").unwrap();
        std::io::stdout().flush().unwrap();
        loop {
            std::thread::park();
            std::hint::black_box((&held, &memory));
        }
    }
    std::fs::create_dir_all(&dir).unwrap();
    for path in &files {
        std::fs::write(path, b"x").unwrap();
    }
    let free = || {
        files.iter().find_map(|path| {
            OpenOptions::new().access_mode(0x0001_0000).share_mode(READ).open(path).err()
        })
    };
    let exe = std::env::current_exe().unwrap();
    for (mib, busy) in [(1, false), (300, false), (300, true), (1500, true)] {
        // SAFETY: no other thread reads or writes the environment.
        unsafe {
            std::env::set_var("PROBE_MIB", mib.to_string());
            if busy { std::env::set_var("PROBE_BUSY", "1") } else { std::env::remove_var("PROBE_BUSY") }
        }
        let (mut held, mut running, mut slowest, mut after_exit, mut code) = (0, 0, Duration::ZERO, 0, None);
        for round in 0..40 {
            let root = kumochi_process::Job::new().unwrap();
            let job = kumochi_process::Job::limited(1).unwrap();
            let (process, mut pipes) = kumochi_process::Job::spawn_piped(&exe, "--hold", &[&root, &job]).unwrap();
            pipes.stdout.read_exact(&mut [0]).unwrap();
            assert!(free().is_some(), "the running process holds its files");
            job.shut_down().unwrap();
            let start = Instant::now();
            if round % 2 == 0 {
                running += usize::from(!process.exits_within(Duration::ZERO).unwrap());
                if let Some(error) = free() {
                    held += 1;
                    code = error.raw_os_error();
                    while free().is_some() { std::thread::yield_now(); }
                    slowest = slowest.max(start.elapsed());
                }
            } else {
                assert!(process.exits_within(Duration::from_secs(10)).unwrap());
                after_exit += usize::from(free().is_some());
            }
        }
        println!("PROBE mib={mib} busy={busy}: job empty, process not signalled {running}/20, files still held {held}/20 (error {code:?}, let go after at most {slowest:?}); after the process was seen to exit, held {after_exit}/20");
    }
}
