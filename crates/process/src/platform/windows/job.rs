//! Job Objects: a job that ends every helper when its owner dies, nested jobs that end one group
//! of processes and nothing else, and the starts that put a helper in them.
//! On macOS, use `posix_spawn` file actions for pipes and process-group kill for termination.

use std::ffi::{OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, FALSE, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, TRUE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_CAPABILITIES;
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_UI_RESTRICTIONS,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::container::Container;
use super::env::environment_block;
use crate::ChildPipes;

/// Exit code given to processes a job terminates.
const TERMINATED: u32 = 1;
/// Every restriction a job can put on the desktop: no clipboard, no other process's windows, no
/// global atoms, no desktop, display or system setting changed, and no sign-out.
const NO_DESKTOP: u32 = JOB_OBJECT_UILIMIT_DESKTOP
    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
    | JOB_OBJECT_UILIMIT_EXITWINDOWS
    | JOB_OBJECT_UILIMIT_GLOBALATOMS
    | JOB_OBJECT_UILIMIT_HANDLES
    | JOB_OBJECT_UILIMIT_READCLIPBOARD
    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD;
/// How long [`Job::terminate`] waits for the job to empty.
const EMPTY_TIMEOUT: Duration = Duration::from_secs(5);

/// A Job Object that ends its processes when its last handle closes. Only the process that made it
/// holds the handle, and it's never inherited, so that process's death ends everything in it.
#[derive(Debug)]
pub struct Job {
    handle: OwnedHandle,
    /// Set once [`Job::terminate`] or [`Job::shut_down`] begins; from then on the job refuses new
    /// processes.
    shut: AtomicBool,
}

impl Job {
    /// Creates an empty job with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    ///
    /// # Errors
    /// Fails when the OS refuses to create or configure the job.
    pub fn new() -> io::Result<Self> {
        Self::with_limits(0, None, None)
    }

    /// Creates an empty job as [`Job::new`] does that holds only the processes started into it:
    /// what they start runs outside it, and outlives it unless another job holds them.
    ///
    /// # Errors
    /// As [`Job::new`].
    pub fn root_only() -> io::Result<Self> {
        Self::with_limits(JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, None, None)
    }

    /// Creates an empty job as [`Job::new`] does that also refuses to run more than `processes`
    /// at once, its nested jobs' included: a process that would pass it isn't created.
    ///
    /// # Errors
    /// As [`Job::new`].
    pub fn limited(processes: u32) -> io::Result<Self> {
        Self::with_limits(0, Some(processes), None)
    }

    /// Creates an empty job as [`Job::limited`] does that also refuses to commit more than `bytes`
    /// across its processes: an allocation that would pass it fails in the process that asked. For
    /// a worker that reads untrusted bytes, so its processes get no use of the desktop either:
    /// neither the clipboard nor another process's windows. An `AppContainer` alone isn't enough:
    /// it reads the clipboard once it has a window in front.
    ///
    /// # Errors
    /// As [`Job::new`].
    pub fn capped(processes: u32, bytes: usize) -> io::Result<Self> {
        let job = Self::with_limits(0, Some(processes), Some(bytes))?;
        // shortcut: Windows refuses to start a process in this job when an outer job restricts the
        // desktop too, so there it runs no worker; a private window station needs no job, once
        // someone runs Kumochi that way.
        let denied = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: NO_DESKTOP,
        };
        // SAFETY: `denied` is the struct this information class expects, with its true size.
        let set = unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectBasicUIRestrictions,
                (&raw const denied).cast(),
                size_u32::<JOBOBJECT_BASIC_UI_RESTRICTIONS>(),
            )
        };
        if set == FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    fn with_limits(
        flags: JOB_OBJECT_LIMIT,
        processes: Option<u32>,
        bytes: Option<usize>,
    ) -> io::Result<Self> {
        // SAFETY: no attributes (so the handle isn't inheritable) and no name.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a fresh job handle owned only here.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let job = Self {
            handle,
            shut: AtomicBool::new(false),
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | flags;
        if let Some(processes) = processes {
            limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            limits.BasicLimitInformation.ActiveProcessLimit = processes;
        }
        if let Some(bytes) = bytes {
            limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            limits.JobMemoryLimit = bytes;
        }
        // SAFETY: `limits` is the struct this information class expects, with its true size.
        let set = unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
            )
        };
        if set == FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    /// The job's handle, open while `self` is.
    #[must_use]
    pub fn raw(&self) -> HANDLE {
        self.handle.as_raw_handle()
    }

    /// Refuses a start into `jobs` once any of them was terminated or shut down. The caller holds
    /// [`crate::spawn_lock`] until its process exists.
    ///
    /// # Errors
    /// `Other` when a job was terminated or shut down.
    pub fn admit(jobs: &[&Self]) -> io::Result<()> {
        if jobs.iter().any(|job| job.is_shut_down()) {
            return Err(io::Error::other("the job was shut down"));
        }
        Ok(())
    }

    /// Processes still running in this job and the jobs nested in it.
    ///
    /// # Errors
    /// Fails when the OS can't report it.
    pub fn active_processes(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `info` is the struct this information class expects, with its true size.
        let ok = unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_u32::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>(),
                std::ptr::null_mut(),
            )
        };
        if ok == FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// The processes running in this job and the jobs nested in it, each by a handle that can end
    /// it alone, as a crash or Task Manager would.
    ///
    /// # Errors
    /// Fails when the OS can't list them, more than 16 run, or one exits before it's opened.
    #[cfg(feature = "test-support")]
    pub fn helpers(&self) -> io::Result<Vec<Helper>> {
        use std::os::windows::io::AsHandle as _;

        use windows_sys::Win32::System::JobObjects::{
            JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList,
        };
        use windows_sys::Win32::System::Threading::{
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        };

        /// The OS's list, which ends in one id, with room for 15 more.
        #[repr(C)]
        #[derive(Default)]
        struct List {
            head: JOBOBJECT_BASIC_PROCESS_ID_LIST,
            rest: [usize; 15],
        }

        let mut list = List::default();
        // SAFETY: `list` is the struct this information class expects, with its true size.
        let ok = unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectBasicProcessIdList,
                (&raw mut list).cast(),
                size_u32::<List>(),
                std::ptr::null_mut(),
            )
        };
        if ok == FALSE {
            return Err(io::Error::last_os_error());
        }
        let listed =
            usize::try_from(list.head.NumberOfProcessIdsInList).map_err(io::Error::other)?;
        let mut helpers = Vec::with_capacity(listed);
        for &pid in list
            .head
            .ProcessIdList
            .iter()
            .chain(&list.rest)
            .take(listed)
        {
            let pid = u32::try_from(pid).map_err(io::Error::other)?;
            let process = super::open_process(
                pid,
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            )?;
            // An id can name another process by now.
            if self.contains(process.as_handle())? {
                helpers.push(Helper::new(process, pid));
            }
        }
        Ok(helpers)
    }

    /// The cap on what this job's processes may commit, if it has one.
    ///
    /// # Errors
    /// Fails when the OS refuses the query.
    #[cfg(feature = "test-support")]
    pub fn memory_cap(&self) -> io::Result<Option<usize>> {
        let limits = self.extended_limits()?;
        let capped = limits.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0;
        Ok(capped.then_some(limits.JobMemoryLimit))
    }

    /// Whether this job's processes are denied every use of the desktop.
    ///
    /// # Errors
    /// Fails when the OS refuses the query.
    #[cfg(feature = "test-support")]
    pub fn denies_desktop(&self) -> io::Result<bool> {
        let mut denied = JOBOBJECT_BASIC_UI_RESTRICTIONS::default();
        // SAFETY: `denied` is the struct this information class expects, with its true size.
        let ok = unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectBasicUIRestrictions,
                (&raw mut denied).cast(),
                size_u32::<JOBOBJECT_BASIC_UI_RESTRICTIONS>(),
                std::ptr::null_mut(),
            )
        };
        if ok == FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(denied.UIRestrictionsClass == NO_DESKTOP)
    }

    /// This job by a handle that may not terminate it, so [`Job::terminate`] is refused.
    ///
    /// # Errors
    /// Fails when the OS refuses the handle.
    #[cfg(feature = "test-support")]
    pub fn without_terminate(self) -> io::Result<Self> {
        use windows_sys::Win32::Foundation::DuplicateHandle;
        use windows_sys::Win32::System::SystemServices::{
            JOB_OBJECT_ASSIGN_PROCESS, JOB_OBJECT_QUERY,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;

        // SAFETY: the pseudo handle needs no closing.
        let own = unsafe { GetCurrentProcess() };
        let mut raw = std::ptr::null_mut();
        // SAFETY: the job handle is open, both processes are this one, and `raw` is writable.
        let made = unsafe {
            DuplicateHandle(
                own,
                self.raw(),
                own,
                &raw mut raw,
                JOB_OBJECT_ASSIGN_PROCESS | JOB_OBJECT_QUERY,
                FALSE,
                0,
            )
        };
        if made == FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            // SAFETY: `raw` is a fresh handle owned only here.
            handle: unsafe { OwnedHandle::from_raw_handle(raw) },
            shut: AtomicBool::new(false),
        })
    }

    /// The most this job's processes have committed at once, so far.
    ///
    /// # Errors
    /// Fails when the OS refuses the query.
    #[cfg(feature = "test-support")]
    pub fn peak_memory(&self) -> io::Result<usize> {
        Ok(self.extended_limits()?.PeakJobMemoryUsed)
    }

    #[cfg(feature = "test-support")]
    fn extended_limits(&self) -> io::Result<JOBOBJECT_EXTENDED_LIMIT_INFORMATION> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: `limits` is the struct this information class expects, with its true size.
        let ok = unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectExtendedLimitInformation,
                (&raw mut limits).cast(),
                size_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
                std::ptr::null_mut(),
            )
        };
        if ok == FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(limits)
    }

    /// Whether `process` runs in this job or a job nested in it.
    ///
    /// # Errors
    /// Fails when the handle lacks query rights.
    pub fn contains(&self, process: BorrowedHandle<'_>) -> io::Result<bool> {
        let mut inside = FALSE;
        // SAFETY: both handles are open for the borrow and `inside` is a writable BOOL.
        if unsafe { IsProcessInJob(process.as_raw_handle(), self.raw(), &raw mut inside) } == FALSE
        {
            return Err(io::Error::last_os_error());
        }
        Ok(inside != FALSE)
    }

    /// Whether [`Job::terminate`] or [`Job::shut_down`] has begun, so the job refuses new
    /// processes.
    #[must_use]
    pub fn is_shut_down(&self) -> bool {
        self.shut.load(Ordering::Relaxed)
    }

    /// [`Job::terminate`]s once no start is under way: a start either created its process before the
    /// refusal, under [`crate::spawn_lock`], and so is ended, or sees the refusal.
    ///
    /// # Errors
    /// As [`Job::terminate`].
    pub fn shut_down(&self) -> io::Result<()> {
        {
            let _spawning = crate::spawn_lock();
            self.shut.store(true, Ordering::Relaxed);
        }
        self.terminate()
    }

    /// Refuses new processes from now on, then ends every process in this job and the jobs nested in
    /// it and waits until none is left. Windows can still be closing a process's files by then; only
    /// [`Helper::exits_within`] shows that it's over. A replacement needs a new job: Windows refuses a start into
    /// a terminated job for some milliseconds, even once it's empty, so this one never takes another.
    ///
    /// It waits for no lock, so a start already under way can still land in the job; only
    /// [`Job::shut_down`] rules that out.
    ///
    /// # Errors
    /// Fails when the OS refuses, or processes are still running after five seconds.
    pub fn terminate(&self) -> io::Result<()> {
        self.shut.store(true, Ordering::Relaxed);
        // SAFETY: the job handle is open for the borrow.
        if unsafe { TerminateJobObject(self.raw(), TERMINATED) } == FALSE {
            return Err(io::Error::last_os_error());
        }
        let deadline = Instant::now() + EMPTY_TIMEOUT;
        // shortcut: polls each millisecond; a completion port would avoid it, worth it once runs
        // end often enough to matter.
        while self.active_processes()? > 0 {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "job still has processes",
                ));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    /// Starts a helper with piped stdin and stdout; stderr is disconnected.
    /// Only the two child pipe ends are inherited, and their parent copies close before return.
    /// [`crate::spawn_lock`] is held from marking them inheritable until they close.
    /// It inherits its parent's environment.
    ///
    /// # Errors
    /// Fails when pipes or the process can't be created or configured, or a job was shut down.
    pub fn spawn_piped(exe: &Path, arg: &str, jobs: &[&Self]) -> io::Result<(Helper, ChildPipes)> {
        Self::piped(exe, arg, jobs, None, crate::spawn_lock())
    }

    /// As [`Job::spawn_piped`], in `container` with no capabilities, so the OS refuses it every
    /// connection, and with only [`contained_environment`]. It also inherits the container's use,
    /// so [`Container::delete`] refuses until it has ended, even if this process ends first.
    ///
    /// # Errors
    /// As [`Job::spawn_piped`].
    pub fn spawn_contained(
        exe: &Path,
        arg: &str,
        jobs: &[&Self],
        container: &Container,
    ) -> io::Result<(Helper, ChildPipes)> {
        Self::piped(exe, arg, jobs, Some(container), crate::spawn_lock())
    }

    /// [`Job::spawn_contained`], waiting for the spawn lock only while `remaining` gives time
    /// left.
    ///
    /// # Errors
    /// As [`Job::spawn_piped`], and `Interrupted` once `remaining` gives none.
    pub fn spawn_contained_until(
        exe: &Path,
        arg: &str,
        jobs: &[&Self],
        container: &Container,
        remaining: &dyn Fn() -> Option<std::time::Duration>,
    ) -> io::Result<(Helper, ChildPipes)> {
        let spawning = crate::spawn_lock_until(remaining)?;
        Self::piped(exe, arg, jobs, Some(container), spawning)
    }

    /// Taking `spawning` first makes it drop last, after the child ends, on every error path too.
    fn piped(
        exe: &Path,
        arg: &str,
        jobs: &[&Self],
        container: Option<&Container>,
        spawning: std::sync::MutexGuard<'static, ()>,
    ) -> io::Result<(Helper, ChildPipes)> {
        let (child_stdin, stdin) = anonymous_pipe()?;
        let (stdout, child_stdout) = anonymous_pipe()?;
        let used = container.map(Container::share_use).transpose()?;
        let mut inherited = vec![child_stdin.as_raw_handle(), child_stdout.as_raw_handle()];
        inherited.extend(used.as_ref().map(File::as_raw_handle));
        for &handle in &inherited {
            // SAFETY: each handle is an open child pipe end, or the child's use of its container,
            // owned until after process creation.
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
                == FALSE
            {
                return Err(io::Error::last_os_error());
            }
        }
        let helper = Self::spawn_inner(exe, arg, jobs, &inherited, container)?;
        drop((child_stdin, child_stdout, used));
        drop(spawning);
        Ok((helper, ChildPipes { stdin, stdout }))
    }

    fn spawn_inner(
        exe: &Path,
        arg: &str,
        jobs: &[&Self],
        inherited: &[HANDLE],
        container: Option<&Container>,
    ) -> io::Result<Helper> {
        Self::admit(jobs)?;
        let capabilities = container.map(|container| SECURITY_CAPABILITIES {
            AppContainerSid: container.sid(),
            Capabilities: std::ptr::null_mut(),
            CapabilityCount: 0,
            Reserved: 0,
        });
        let environment = container.map(contained_environment).transpose()?;
        // A contained child starts in Windows' own folder, never in whichever one this process is.
        let folder = container.map(|_| system_folder()).transpose()?;
        let mut application: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut command_line: Vec<u16> = format!("\"{}\" {arg}", exe.display())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let handles: Vec<HANDLE> = jobs.iter().map(|job| job.raw()).collect();
        let attributes = AttributeList::with_jobs(&handles, inherited, capabilities.as_ref())?;
        let mut startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_u32::<STARTUPINFOEXW>(),
                ..Default::default()
            },
            lpAttributeList: attributes.as_ptr(),
        };
        if let [stdin, stdout, ..] = *inherited {
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = stdin;
            startup.StartupInfo.hStdOutput = stdout;
        }
        let mut info = PROCESS_INFORMATION::default();
        let (flags, block) =
            environment
                .as_ref()
                .map_or((CREATE_NO_WINDOW, std::ptr::null()), |block| {
                    (
                        CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                        block.as_ptr().cast::<c_void>(),
                    )
                });
        // SAFETY: both strings are NUL-terminated and writable as CreateProcessW requires; the
        // attribute list, its handles and capabilities, the environment and the NUL-terminated
        // folder outlive the call; only the listed handles inherit.
        let created = unsafe {
            CreateProcessW(
                application.as_mut_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                TRUE,
                EXTENDED_STARTUPINFO_PRESENT | flags,
                block,
                folder.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
                (&raw const startup).cast(),
                &raw mut info,
            )
        };
        if created == FALSE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateProcessW returned both handles, owned only here; the thread one closes now.
        drop(unsafe { OwnedHandle::from_raw_handle(info.hThread) });
        // SAFETY: as above.
        let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
        Ok(Helper {
            process,
            pid: info.dwProcessId,
        })
    }
}

/// The active-process limit of the job this process is directly in, or `None` when it sets none.
///
/// # Errors
/// Fails when this process is in no job or the OS can't report it.
#[cfg(target_arch = "x86_64")]
pub fn own_process_limit() -> io::Result<Option<u32>> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // SAFETY: a null job handle names this process's immediate job, and `limits` is the struct
    // this information class expects, with its true size.
    let ok = unsafe {
        QueryInformationJobObject(
            std::ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            (&raw mut limits).cast(),
            size_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
            std::ptr::null_mut(),
        )
    };
    if ok == FALSE {
        return Err(io::Error::last_os_error());
    }
    let basic = limits.BasicLimitInformation;
    Ok((basic.LimitFlags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS != 0)
        .then_some(basic.ActiveProcessLimit))
}

fn anonymous_pipe() -> io::Result<(File, File)> {
    let mut read = std::ptr::null_mut();
    let mut write = std::ptr::null_mut();
    // SAFETY: both output pointers are valid; null attributes make both ends non-inheritable.
    if unsafe { CreatePipe(&raw mut read, &raw mut write, std::ptr::null(), 0) } == FALSE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreatePipe returned a fresh read handle, owned only here.
    let read = unsafe { File::from_raw_handle(read) };
    // SAFETY: CreatePipe returned a fresh write handle, owned only here.
    let write = unsafe { File::from_raw_handle(write) };
    Ok((read, write))
}

/// A helper process started by [`Job`].
#[derive(Debug)]
pub struct Helper {
    process: OwnedHandle,
    pid: u32,
}

impl Helper {
    /// Admits the helper once its start is complete.
    ///
    /// # Errors
    /// None on Windows; the shared contract lets other platforms refuse.
    pub const fn admit(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// The helper for `process`, whose id is `pid`.
    #[must_use]
    pub const fn new(process: OwnedHandle, pid: u32) -> Self {
        Self { process, pid }
    }

    /// A helper for process `pid` through a handle that can wait on it but not terminate it.
    ///
    /// # Errors
    /// The OS's refusal to open the process.
    #[cfg(feature = "test-support")]
    pub fn watching(pid: u32) -> io::Result<Self> {
        use windows_sys::Win32::System::Threading::{
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        };
        let process =
            super::open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE)?;
        Ok(Self::new(process, pid))
    }

    /// The helper's process id.
    pub const fn pid(&self) -> u32 {
        self.pid
    }

    /// Requests termination; a process that has exited, or is already exiting, counts as success.
    /// Only [`Helper::exits_within`] shows that it ended.
    ///
    /// # Errors
    /// Fails when Windows refuses for any reason but access denied and the process hasn't exited.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the process handle is open for the borrow and has termination access.
        if unsafe { TerminateProcess(self.process.as_raw_handle(), TERMINATED) } != FALSE {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // Windows refuses a process that is already exiting, until its exit completes.
        if error.raw_os_error() == Some(ERROR_ACCESS_DENIED.cast_signed()) {
            return Ok(());
        }
        match self.exits_within(Duration::ZERO) {
            Ok(true) => Ok(()),
            _ => Err(error),
        }
    }

    /// The exit code of a process that has exited.
    ///
    /// # Errors
    /// Fails when the OS can't report it.
    pub fn exit_code(&self) -> io::Result<u32> {
        let mut code = 0;
        // SAFETY: the process handle is open for the borrow and `code` is a valid out pointer.
        if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &raw mut code) } == FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(code)
    }

    /// Whether the process exits within `timeout`.
    ///
    /// # Errors
    /// Fails when the wait itself fails.
    pub fn exits_within(&self, timeout: Duration) -> io::Result<bool> {
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: the process handle is open for the borrow.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), ms) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

/// A process-creation attribute list holding job and optional inherited-handle lists. The buffer is
/// `u64`s so it's aligned for the pointers the OS writes into it.
#[derive(Debug)]
pub struct AttributeList(Vec<u64>);

impl AttributeList {
    /// A list holding `jobs`, the `inherited` handles and, for a contained start, `capabilities`.
    ///
    /// # Errors
    /// The OS's refusal to size, initialize or fill the list.
    ///
    /// # Panics
    /// Never: attribute ids fit in `usize`.
    pub fn with_jobs(
        jobs: &[HANDLE],
        inherited: &[HANDLE],
        capabilities: Option<&SECURITY_CAPABILITIES>,
    ) -> io::Result<Self> {
        let mut size = 0;
        let count = 1 + u32::from(!inherited.is_empty()) + u32::from(capabilities.is_some());
        // SAFETY: the sizing call takes a null list and only writes `size`; it reports
        // ERROR_INSUFFICIENT_BUFFER, which is expected.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &raw mut size) };
        let mut buffer = vec![0_u64; size.div_ceil(size_of::<u64>())];
        // SAFETY: the buffer is at least `size` bytes, as the sizing call asked.
        let initialized = unsafe {
            InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), count, 0, &raw mut size)
        };
        if initialized == FALSE {
            return Err(io::Error::last_os_error());
        }
        // Only an initialized list gets the destructor.
        let mut list = Self(buffer);
        // SAFETY: `jobs` holds open job handles and outlives every use of the list, which only
        // lives inside one spawn call.
        let updated = unsafe {
            UpdateProcThreadAttribute(
                list.ptr(),
                0,
                usize::try_from(PROC_THREAD_ATTRIBUTE_JOB_LIST)
                    .expect("attribute ids fit in usize"),
                jobs.as_ptr().cast::<c_void>(),
                size_of_val(jobs),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if updated == FALSE {
            return Err(io::Error::last_os_error());
        }
        if !inherited.is_empty() {
            // SAFETY: the listed pipe handles and their slice outlive the list and spawn call.
            let updated = unsafe {
                UpdateProcThreadAttribute(
                    list.ptr(),
                    0,
                    usize::try_from(PROC_THREAD_ATTRIBUTE_HANDLE_LIST)
                        .expect("attribute ids fit in usize"),
                    inherited.as_ptr().cast::<c_void>(),
                    size_of_val(inherited),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            if updated == FALSE {
                return Err(io::Error::last_os_error());
            }
        }
        if let Some(capabilities) = capabilities {
            // SAFETY: the capabilities and the SID they name outlive the list and spawn call.
            let updated = unsafe {
                UpdateProcThreadAttribute(
                    list.ptr(),
                    0,
                    usize::try_from(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES)
                        .expect("attribute ids fit in usize"),
                    std::ptr::from_ref(capabilities).cast::<c_void>(),
                    size_of::<SECURITY_CAPABILITIES>(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            if updated == FALSE {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(list)
    }

    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// The list for `STARTUPINFOEXW`, valid while `self` is.
    #[must_use]
    pub fn as_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_ptr().cast_mut().cast()
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: the list was initialized in `with_jobs` and is no longer in use.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}

/// The Windows folder, from the OS and not from this process's environment.
fn system_root() -> io::Result<OsString> {
    super::env::system_env()?
        .into_iter()
        .find_map(|(name, value)| (name == "SystemRoot").then_some(value))
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// The system folder, `System32`, NUL-terminated.
fn system_folder() -> io::Result<Vec<u16>> {
    let folder = Path::new(&system_root()?).join("System32");
    Ok(folder.as_os_str().encode_wide().chain(Some(0)).collect())
}

/// A contained helper's whole environment: the Windows folder, and the local data folder its
/// container's folder is in. Nothing is inherited, so no driver or loader setting reaches it.
/// `CreateProcessW` needs `LOCALAPPDATA` for a container and points it at the container's folder,
/// `<it>\Packages\<name>\AC`, with `TEMP` and `TMP` at that folder's `Temp`.
fn contained_environment(container: &Container) -> io::Result<Vec<u16>> {
    let root = system_root()?;
    let local = container
        .folder()
        .ancestors()
        .nth(3)
        .ok_or(io::ErrorKind::NotFound)?;
    environment_block(&[
        ("SystemRoot".into(), root.clone()),
        ("windir".into(), root),
        ("LOCALAPPDATA".into(), local.as_os_str().into()),
    ])
}

/// `T`'s size as the `u32` Win32 structs record.
///
/// # Panics
/// Never for a Win32 struct, which is far smaller than 4 GiB.
#[must_use]
pub fn size_u32<T>() -> u32 {
    u32::try_from(size_of::<T>()).expect("Win32 structs are far smaller than 4 GiB")
}
