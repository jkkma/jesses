//! Windows 10+ atomic Job Object assignment. No child instruction can run
//! outside the owned job, and the child never inherits the job handle.
use super::CommandSpec;
use std::{
    ffi::OsStr,
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::ExitStatusExt,
    },
    process::ExitStatus,
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::SECURITY_ATTRIBUTES,
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON},
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        Pipes::CreatePipe,
        Threading::{
            CREATE_NEW_CONSOLE, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
            GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

#[path = "environment.rs"]
mod environment;
use environment::environment_with_changes;

pub(super) struct OwnedChild {
    job: OwnedHandle,
    process: OwnedHandle,
    stdin: Option<tokio::fs::File>,
    stdout: Option<tokio::fs::File>,
    stderr: Option<tokio::fs::File>,
    terminal: Option<Pseudoconsole>,
}

struct Pseudoconsole {
    handle: HPCON,
    // Keep the session's input pipe alive even though Jesses sends no keys.
    _input: OwnedHandle,
}

impl Pseudoconsole {
    fn open(size: (i16, i16)) -> io::Result<(Self, OwnedHandle)> {
        let (input_read, input_write) = pipe()?;
        let (output_read, output_write) = pipe()?;
        check(unsafe {
            SetHandleInformation(input_write.as_raw_handle(), HANDLE_FLAG_INHERIT, 0)
        })?;
        check(unsafe {
            SetHandleInformation(output_write.as_raw_handle(), HANDLE_FLAG_INHERIT, 0)
        })?;
        let mut handle = 0;
        // SAFETY: both pipe ends and the output handle slot are valid. The
        // console keeps its own references to the synchronous pipe ends.
        let status = unsafe {
            CreatePseudoConsole(
                COORD {
                    X: size.0,
                    Y: size.1,
                },
                input_read.as_raw_handle(),
                output_write.as_raw_handle(),
                0,
                &mut handle,
            )
        };
        if status < 0 {
            return Err(io::Error::other(format!(
                "CreatePseudoConsole failed (HRESULT {status:#010x})."
            )));
        }
        Ok((
            Self {
                handle,
                _input: input_write,
            },
            output_read,
        ))
    }

    fn take_handle(&mut self) -> HPCON {
        std::mem::take(&mut self.handle)
    }

    async fn close(mut self) -> io::Result<()> {
        let handle = self.take_handle();
        // Windows before 24H2 can wait for a final output frame. Run on a
        // different thread so the async reader can keep draining it.
        tokio::task::spawn_blocking(move || unsafe { ClosePseudoConsole(handle) })
            .await
            .map_err(io::Error::other)
    }
}

impl Drop for Pseudoconsole {
    fn drop(&mut self) {
        let handle = self.take_handle();
        if handle != 0 {
            // A dropped supervisor has already terminated its job and dropped
            // the pipe reader. Never block an async thread during this fallback.
            std::thread::spawn(move || unsafe { ClosePseudoConsole(handle) });
        }
    }
}

pub(super) struct PauseTarget(OwnedHandle);
impl PauseTarget {
    pub(super) fn set_paused(&self, paused: bool) -> io::Result<()> {
        // Native JobObjectFreezeInformation (18), described in phnt/ntpsapi.h.
        // Freeze the owned job as a unit, including all inherited descendants.
        // Unsupported Windows versions return an error; no process-name fallback.
        #[repr(C)]
        struct Freeze {
            flags: u32,
            freeze: u8,
            swap: u8,
            reserved: [u8; 2],
            wake_filter: [u32; 2],
        }
        let information = Freeze {
            flags: 1,
            freeze: u8::from(paused),
            swap: 0,
            reserved: [0; 2],
            wake_filter: [0; 2],
        };
        check(unsafe {
            SetInformationJobObject(
                self.0.as_raw_handle(),
                18,
                (&information as *const Freeze).cast(),
                size_of::<Freeze>() as u32,
            )
        })
    }
}

impl OwnedChild {
    pub(super) fn pause_target(&self) -> io::Result<PauseTarget> {
        Ok(PauseTarget(self.job.try_clone()?))
    }
    pub(super) fn spawn(spec: &CommandSpec) -> io::Result<Self> {
        Self::spawn_with_path(spec, None)
    }

    pub(super) fn spawn_with_path(spec: &CommandSpec, path: Option<&OsStr>) -> io::Result<Self> {
        Self::spawn_with_environment(spec, path.map(super::ChildEnvironment::with_path).as_ref())
    }

    pub(super) fn spawn_with_environment(
        spec: &CommandSpec,
        environment: Option<&super::ChildEnvironment>,
    ) -> io::Result<Self> {
        Self::spawn_with_input(spec, false, None, environment, CREATE_NO_WINDOW, 0)
    }

    /// Spawns a pipeline producer with a stdout pipe sized for raw video.
    ///
    /// Only this pipe is enlarged. A write to the consumer's default-size stdin
    /// completes once all but its last 4 KiB is read, which is how the relay
    /// notices an encoder that exits early. A large stdin pipe would hide that
    /// loss, and `FlushFileBuffers` succeeds if the reader has already closed.
    pub(super) fn spawn_producer(
        spec: &CommandSpec,
        environment: Option<&super::ChildEnvironment>,
    ) -> io::Result<Self> {
        let stdout_bytes = super::RELAY_BYTES as u32;
        Self::spawn_with_input(
            spec,
            false,
            None,
            environment,
            CREATE_NO_WINDOW,
            stdout_bytes,
        )
    }

    pub(super) fn spawn_with_stdin(spec: &CommandSpec) -> io::Result<Self> {
        Self::spawn_with_input(spec, true, None, None, CREATE_NO_WINDOW, 0)
    }

    pub(super) fn spawn_with_stdin_to_file(
        spec: &CommandSpec,
        output: std::fs::File,
    ) -> io::Result<Self> {
        Self::spawn_with_input(spec, true, Some(output), None, CREATE_NO_WINDOW, 0)
    }

    pub(super) fn spawn_presenter(
        spec: &CommandSpec,
        environment: &super::ChildEnvironment,
    ) -> io::Result<Self> {
        Self::spawn_with_input(spec, true, None, Some(environment), CREATE_NEW_CONSOLE, 0)
    }

    pub(super) fn spawn_terminal(
        spec: &CommandSpec,
        environment: Option<&super::ChildEnvironment>,
        size: (i16, i16),
    ) -> io::Result<Self> {
        let (terminal, output) = Pseudoconsole::open(size)?;
        let (job, process) = launch(spec, environment, None, Some(&terminal), 0)?;
        Ok(Self {
            job,
            process,
            stdin: None,
            stdout: None,
            stderr: Some(tokio::fs::File::from_std(std::fs::File::from(output))),
            terminal: Some(terminal),
        })
    }

    fn spawn_with_input(
        spec: &CommandSpec,
        pipe_stdin: bool,
        output: Option<std::fs::File>,
        changes: Option<&super::ChildEnvironment>,
        flags: u32,
        stdout_bytes: u32,
    ) -> io::Result<Self> {
        let (stdout_read, stdout_write) = if let Some(file) = output {
            // A seekable duplicate preserves the original ownership/share mode;
            // never reopen the pathname or make the parent's handle inheritable.
            let mut duplicate = null_mut();
            check(unsafe {
                DuplicateHandle(
                    GetCurrentProcess(),
                    file.as_raw_handle(),
                    GetCurrentProcess(),
                    &mut duplicate,
                    0,
                    1,
                    DUPLICATE_SAME_ACCESS,
                )
            })?;
            (None, owned(duplicate)?)
        } else {
            let (read, write) = pipe_with_capacity(stdout_bytes)?;
            (Some(read), write)
        };
        let (stderr_read, stderr_write) = pipe()?;
        let (stdin_read, stdin_write) = pipe()?;
        // The parent writer must never be inherited: an inherited writer would
        // keep stdin open forever even after the producer completes.
        check(unsafe {
            SetHandleInformation(stdin_write.as_raw_handle(), HANDLE_FLAG_INHERIT, 0)
        })?;
        let stdin_write = if pipe_stdin {
            Some(stdin_write)
        } else {
            // Non-pipeline tools receive EOF rather than waiting for UI input.
            drop(stdin_write);
            None
        };
        // pipe() clears inheritance on the read end; stdin is the exception.
        check(unsafe {
            SetHandleInformation(
                stdin_read.as_raw_handle(),
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            )
        })?;

        let (job, process) = launch(
            spec,
            changes,
            Some([
                stdin_read.as_raw_handle(),
                stdout_write.as_raw_handle(),
                stderr_write.as_raw_handle(),
            ]),
            None,
            flags,
        )?;
        // Closing our write handles allows readers to see EOF after tree exit.
        drop(stdout_write);
        drop(stderr_write);
        drop(stdin_read);
        Ok(Self {
            job,
            process,
            stdin: stdin_write.map(|file| tokio::fs::File::from_std(std::fs::File::from(file))),
            stdout: stdout_read.map(|file| tokio::fs::File::from_std(std::fs::File::from(file))),
            stderr: Some(tokio::fs::File::from_std(std::fs::File::from(stderr_read))),
            terminal: None,
        })
    }
}

fn launch(
    spec: &CommandSpec,
    changes: Option<&super::ChildEnvironment>,
    inherited: Option<[HANDLE; 3]>,
    terminal: Option<&Pseudoconsole>,
    flags: u32,
) -> io::Result<(OwnedHandle, OwnedHandle)> {
    if spec
        .executable
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Shell scripts are not supported media executables.",
        ));
    }
    let executable = wide(spec.executable.as_os_str())?;
    let environment = changes.map(environment_with_changes).transpose()?;
    let mut command_line = Vec::new();
    quote(spec.executable.as_os_str(), &mut command_line)?;
    for arg in &spec.args {
        command_line.push(b' ' as u16);
        quote(arg, &mut command_line)?;
    }
    command_line.push(0);
    let cwd = spec
        .cwd
        .as_ref()
        .map(|path| wide(path.as_os_str()))
        .transpose()?;

    // SAFETY: null security attributes create a non-inheritable unnamed job.
    let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // No breakaway flags: descendants remain in the owned job.
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })?;

    let mut jobs = [job.as_raw_handle()];
    let mut inherited = inherited;
    let mut attributes = Attributes::new(2)?;
    // SAFETY: both arrays and their handles remain alive through CreateProcessW
    // and until Attributes is destroyed. Only the three stdio handles inherit.
    check(unsafe {
        UpdateProcThreadAttribute(
            attributes.pointer(),
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            jobs.as_mut_ptr().cast(),
            size_of_val(&jobs),
            null_mut(),
            null(),
        )
    })?;
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    if let Some(handles) = &mut inherited {
        check(unsafe {
            UpdateProcThreadAttribute(
                attributes.pointer(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_mut_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        })?;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        [
            startup.StartupInfo.hStdInput,
            startup.StartupInfo.hStdOutput,
            startup.StartupInfo.hStdError,
        ] = *handles;
    } else if let Some(terminal) = terminal {
        // Explicit null standard handles prevent CreateProcessW from
        // duplicating a redirected parent stream into the new console.
        // ConPTY opens its own console handles for all three streams.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        // SAFETY: the HPCON stays alive through CreateProcessW. The
        // attribute takes the handle value, rather than its address.
        check(unsafe {
            UpdateProcThreadAttribute(
                attributes.pointer(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                terminal.handle as *mut _,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            )
        })?;
    }
    startup.lpAttributeList = attributes.pointer();
    let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
    // JOB_LIST assigns the job before the initial thread can execute, avoiding
    // both the child-spawn race and the suspended-child crash window.
    // https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute
    check(unsafe {
        CreateProcessW(
            executable.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            i32::from(inherited.is_some()),
            flags | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            environment
                .as_ref()
                .map_or(null(), |block| block.as_ptr().cast()),
            cwd.as_ref().map_or(null(), |value| value.as_ptr()),
            &startup.StartupInfo,
            &mut info,
        )
    })?;
    // SAFETY: successful CreateProcessW returned owned non-null handles.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let _initial_thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    Ok((job, process))
}

impl OwnedChild {
    pub(super) fn take_pipes(&mut self) -> (tokio::fs::File, tokio::fs::File) {
        (
            self.stdout.take().expect("piped stdout"),
            self.stderr.take().expect("piped stderr"),
        )
    }

    pub(super) fn take_stdin(&mut self) -> tokio::fs::File {
        self.stdin.take().expect("piped stdin")
    }

    pub(super) fn take_output_pipes(&mut self) -> (Option<tokio::fs::File>, tokio::fs::File) {
        (
            self.stdout.take(),
            self.stderr.take().expect("piped stderr"),
        )
    }

    fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        // SAFETY: process handle remains owned and valid for both calls.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                check(unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) })?;
                Ok(Some(ExitStatus::from_raw(code)))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }

    fn terminate_tree(&self) -> io::Result<()> {
        // This also covers grandchildren which have closed their output pipes.
        check(unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) })
    }

    async fn wait_empty(&self) -> io::Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
            check(unsafe {
                QueryInformationJobObject(
                    self.job.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    null_mut(),
                )
            })?;
            // Job accounting may reach zero before the leader's asynchronous
            // termination finishes releasing its kernel/file handles. Waiting
            // for its signaled process object also waits for that teardown.
            if info.ActiveProcesses == 0 && self.try_wait()?.is_some() {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "The terminated process tree did not exit promptly.",
                ));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub(super) async fn wait_and_terminate_descendants(&mut self) -> io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.try_wait()? {
                self.terminate_tree()?;
                self.wait_empty().await?;
                self.close_terminal().await?;
                return Ok(status);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub(super) async fn terminate_and_wait(&mut self) -> io::Result<()> {
        self.terminate_tree()?;
        self.wait_empty().await?;
        self.close_terminal().await
    }

    async fn close_terminal(&mut self) -> io::Result<()> {
        if let Some(terminal) = self.terminal.take() {
            terminal.close().await?;
        }
        Ok(())
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.terminate_tree();
    }
}

/// The abrupt-host regression must have no outer job to rescue its descendants.
/// Disable all handle inheritance so this test-only host cannot capture a
/// concurrent supervisor's temporary stdio handles through Rust's broad spawn.
#[cfg(test)]
pub(super) async fn run_unowned_test_host(spec: &CommandSpec) -> io::Result<ExitStatus> {
    use windows_sys::Win32::System::Threading::{STARTUPINFOW, TerminateProcess};
    let executable = wide(spec.executable.as_os_str())?;
    let mut command_line = Vec::new();
    quote(spec.executable.as_os_str(), &mut command_line)?;
    for arg in &spec.args {
        command_line.push(b' ' as u16);
        quote(arg, &mut command_line)?;
    }
    command_line.push(0);
    let cwd = spec
        .cwd
        .as_ref()
        .map(|path| wide(path.as_os_str()))
        .transpose()?;
    let mut startup: STARTUPINFOW = unsafe { zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: all strings and structure buffers remain live throughout the call.
    check(unsafe {
        CreateProcessW(
            executable.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW,
            null(),
            cwd.as_ref().map_or(null(), |value| value.as_ptr()),
            &startup,
            &mut info,
        )
    })?;
    struct Host(OwnedHandle);
    impl Drop for Host {
        fn drop(&mut self) {
            // Also prevent a failed/aborted test from leaving its host alive.
            unsafe {
                TerminateProcess(self.0.as_raw_handle(), 1);
            }
        }
    }
    // SAFETY: successful CreateProcessW returned two uniquely owned handles.
    let host = Host(unsafe { OwnedHandle::from_raw_handle(info.hProcess) });
    drop(unsafe { OwnedHandle::from_raw_handle(info.hThread) });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match unsafe { WaitForSingleObject(host.0.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => {
                let mut code = 0;
                check(unsafe { GetExitCodeProcess(host.0.as_raw_handle(), &mut code) })?;
                return Ok(ExitStatus::from_raw(code));
            }
            WAIT_TIMEOUT if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            WAIT_TIMEOUT => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "test host did not exit",
                ));
            }
            _ => return Err(io::Error::last_os_error()),
        }
    }
}

fn check(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: callers pass a successfully created, uniquely owned kernel handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    pipe_with_capacity(0)
}

/// `bytes` is the suggested buffer size; zero selects the system default.
fn pipe_with_capacity(bytes: u32) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut read, mut write) = (null_mut(), null_mut());
    check(unsafe { CreatePipe(&mut read, &mut write, &security, bytes) })?;
    // SAFETY: successful CreatePipe returned two uniquely owned valid handles.
    let read = unsafe { OwnedHandle::from_raw_handle(read) };
    let write = unsafe { OwnedHandle::from_raw_handle(write) };
    check(unsafe { SetHandleInformation(read.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) })?;
    Ok((read, write))
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut value: Vec<u16> = value.encode_wide().collect();
    if value.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "An executable argument contains a NUL character.",
        ));
    }
    value.push(0);
    Ok(value)
}

/// Microsoft C runtime argument quoting; shell syntax is never evaluated.
fn quote(value: &OsStr, output: &mut Vec<u16>) -> io::Result<()> {
    let value = wide(value)?;
    output.push(b'"' as u16);
    let mut slashes = 0;
    for &unit in &value[..value.len() - 1] {
        if unit == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        output.extend(std::iter::repeat_n(
            b'\\' as u16,
            if unit == b'"' as u16 {
                slashes * 2 + 1
            } else {
                slashes
            },
        ));
        output.push(unit);
        slashes = 0;
    }
    output.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    output.push(b'"' as u16);
    Ok(())
}

struct Attributes {
    // usize storage supplies pointer alignment; allocation remains stable.
    storage: Vec<usize>,
}

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut bytes = 0;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes);
        }
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        check(unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), count, 0, &mut bytes)
        })?;
        Ok(Self { storage })
    }
    fn pointer(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr().cast()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.pointer());
        }
    }
}
