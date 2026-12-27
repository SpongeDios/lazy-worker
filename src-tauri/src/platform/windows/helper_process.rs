//! How a model helper starts on Windows: in an app container of this app with no capability, inside a job that ends it with
//! the app, with no handle but its input and output, and no variable but the two that Windows needs.
//!
//! An app container reaches no network, no window and no other program of the person, and opens only the files that name it
//! in their access list. The libraries of a helper read a model by its name, not from an open handle, so the app adds the
//! container to the list of each model that it opened and checked, for reading, and keeps the file open so nobody changes
//! it until the helper has read it. Models are public files, so what stays in their list opens nothing of the person.
//!
//! <https://learn.microsoft.com/windows/win32/secauthz/appcontainer-isolation>

use super::{identity::Handle, jobs};
use crate::platform::{
    helper_link::{Program, LOAD_FAILED},
    Code, UNSUPPORTED,
};
use std::{
    ffi::{c_void, OsString},
    fs::File,
    io::{self, pipe, PipeReader, PipeWriter},
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{LocalFree, SetHandleInformation, GENERIC_READ, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    Security::{
        Authorization::{GetSecurityInfo, SetEntriesInAclW, SetSecurityInfo, EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID},
        EqualSid, FreeSid, GetAce,
        Isolation::{CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName},
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, PSID, SECURITY_CAPABILITIES,
    },
    Storage::FileSystem::{GetFinalPathNameByHandleW, ReOpenFile, FILE_GENERIC_READ, FILE_NAME_NORMALIZED, FILE_SHARE_READ, READ_CONTROL, WRITE_DAC},
    System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
        CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    },
};

/// The container of the helpers. Its identifier comes from the name.
const CONTAINER: &str = concat!(env!("LAZY_WORKER_IDENTIFIER"), ".models");
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
/// What `CreateAppContainerProfile` answers when an earlier start made it: `HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)`.
const EXISTS: i32 = 0x8007_00B7_u32 as i32;
/// The code of a helper that this app ended.
const ENDED: u32 = 1;

/// The installer puts a helper next to the app. A debug build takes the one of the build script when it has none there.
fn path(program: &Program) -> Option<PathBuf> {
    let installed = std::env::current_exe().ok()?.with_file_name(format!("{}.exe", program.name));
    match program.built {
        Some(built) if cfg!(debug_assertions) && !installed.exists() => Some(built.into()),
        _ => installed.exists().then_some(installed),
    }
}

/// The identifier of the container.
struct Container(PSID);

impl Container {
    /// Windows starts nothing in a container that it does not know, so the first start of a person registers it.
    fn of_helpers() -> io::Result<Self> {
        let name: Vec<u16> = CONTAINER.encode_utf16().chain([0]).collect();
        let mut sid = null_mut();
        // SAFETY: the texts end with zero, there is no capability, and `sid` is a valid out pointer.
        let mut answer = unsafe { CreateAppContainerProfile(name.as_ptr(), name.as_ptr(), name.as_ptr(), null(), 0, &mut sid) };
        if answer == EXISTS {
            // SAFETY: as above.
            answer = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
        }
        if answer == 0 { Ok(Self(sid)) } else { Err(io::Error::from_raw_os_error(answer)) }
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        // SAFETY: the call that made it asks for this one, once.
        unsafe { FreeSid(self.0) };
    }
}

/// A block that the system allocated with `LocalAlloc`.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the system allocated it, and nothing frees it twice. Null is fine.
        unsafe { LocalFree(self.0) };
    }
}

/// Whether an entry of `list` already allows `container` to read.
///
/// # Safety
/// `list` is null or a valid access list, and `container` a valid identifier.
unsafe fn allows(list: *mut ACL, container: PSID) -> bool {
    if list.is_null() {
        return false;
    }
    (0..u32::from((*list).AceCount)).any(|index| {
        let mut entry = null_mut();
        if GetAce(list, index, &mut entry) == 0 || (*entry.cast::<ACE_HEADER>()).AceType != ACCESS_ALLOWED_ACE_TYPE {
            return false;
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        (*entry).Mask & FILE_GENERIC_READ == FILE_GENERIC_READ && EqualSid((&raw mut (*entry).SidStart).cast(), container) != 0
    })
}

/// Opens the file that `file` holds again, so that nobody writes, moves or deletes it, and lets `container` read it. The file
/// stays so while the answer lives.
fn hand_over(file: &File, container: &Container) -> io::Result<File> {
    // SAFETY: the handle is open, and the flags are plain values.
    let held = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ | READ_CONTROL | WRITE_DAC, FILE_SHARE_READ, 0) };
    if held == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above opened this handle, and only the file owns it.
    let held = unsafe { File::from_raw_handle(held) };
    let answer = |code: u32| if code == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) };
    let (mut list, mut descriptor): (*mut ACL, _) = (null_mut(), null_mut());
    // SAFETY: the handle is open with the right to read its list, and each out pointer is valid or null where it may be.
    answer(unsafe { GetSecurityInfo(held.as_raw_handle(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut list, null_mut(), &mut descriptor) })?;
    let _descriptor = Local(descriptor);
    // SAFETY: `list` points into the descriptor, which lives until the end of this function.
    if unsafe { allows(list, container.0) } {
        return Ok(held);
    }
    // SAFETY: the struct is plain data, so all zeros is a valid value.
    let mut entry: EXPLICIT_ACCESS_W = unsafe { zeroed() };
    entry.grfAccessPermissions = FILE_GENERIC_READ;
    entry.grfAccessMode = GRANT_ACCESS;
    entry.Trustee.TrusteeForm = TRUSTEE_IS_SID;
    entry.Trustee.ptstrName = container.0.cast();
    let mut longer: *mut ACL = null_mut();
    // SAFETY: one entry, whose identifier outlives the call, and the list of the descriptor above.
    answer(unsafe { SetEntriesInAclW(1, &entry, list, &mut longer) })?;
    let longer = Local(longer.cast());
    // SAFETY: the handle is open with the right to change its list, and the new list lives through the call.
    answer(unsafe { SetSecurityInfo(held.as_raw_handle(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), longer.0.cast(), null()) })?;
    Ok(held)
}

/// The full name of an open file.
fn name(file: &File) -> io::Result<OsString> {
    let mut name = vec![0u16; 1024];
    loop {
        // SAFETY: the handle is open and the buffer has the length that the call is told.
        let length = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, FILE_NAME_NORMALIZED) } as usize;
        match length {
            0 => return Err(io::Error::last_os_error()),
            // It fits, and the length leaves the zero at the end out.
            _ if length < name.len() => return Ok(OsString::from_wide(&name[..length])),
            _ => name.resize(length, 0),
        }
    }
}

/// The list of what a new process gets. The buffer is of words, so it is aligned.
struct Attributes(Vec<usize>);

impl Attributes {
    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// Each value is an attribute, where it is, and its size. It outlives the list.
    fn with(values: &[(u32, *const c_void, usize)]) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: with no list the call only answers the size, through a valid out pointer.
        unsafe { InitializeProcThreadAttributeList(null_mut(), values.len() as u32, 0, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: the buffer has at least the size that the call asked for.
        if size == 0 || unsafe { InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), values.len() as u32, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut attributes = Self(buffer);
        for (attribute, value, size) in values {
            // SAFETY: the list has room for each value, and the caller keeps it.
            if unsafe { UpdateProcThreadAttribute(attributes.list(), 0, *attribute as usize, *value, *size, null_mut(), null()) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was made in `with`, and it is deleted once.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// Starts `program` with `files` as its models, in that order: their names go after `--`.
pub fn start(program: &Program, mode: Option<&str>, files: &[&File]) -> Result<(Process, PipeWriter, PipeReader), Code> {
    let path = path(program).ok_or(UNSUPPORTED)?;
    let models = || -> io::Result<_> {
        let container = Container::of_helpers()?;
        let held = files.iter().map(|file| hand_over(file, &container)).collect::<io::Result<Vec<_>>>()?;
        let names = held.iter().map(name).collect::<io::Result<Vec<_>>>()?;
        let arguments = mode.map(OsString::from).into_iter().chain(["--".into()]).chain(names);
        let (mut process, input, output) = contained(&container, &path, arguments)?;
        process.models = held;
        Ok((process, input, output))
    };
    models().map_err(|_| LOAD_FAILED)
}

/// Starts `program` in `container`, with a pipe to its input and one from its output.
fn contained(container: &Container, program: &Path, arguments: impl Iterator<Item = OsString>) -> io::Result<(Process, PipeWriter, PipeReader)> {
    let job = jobs::object().map_err(io::Error::other)?;
    let ((theirs_in, input), (output, theirs_out)) = (pipe()?, pipe()?);
    // A container may not open it by its name, so it gets it open.
    let nowhere = File::options().write(true).open("NUL")?;
    let handles: [HANDLE; 3] = [theirs_in.as_raw_handle(), theirs_out.as_raw_handle(), nowhere.as_raw_handle()];
    for handle in handles {
        // SAFETY: the handle is open. Only the process below gets it: every other one names the handles that it takes, or
        // starts through the standard library, whose lock this one does not share, and then a copy of a pipe is all it gets.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let capabilities = SECURITY_CAPABILITIES { AppContainerSid: container.0, Capabilities: null_mut(), CapabilityCount: 0, Reserved: 0 };
    let mut attributes = Attributes::with(&[
        (PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, (&raw const capabilities).cast(), size_of::<SECURITY_CAPABILITIES>()),
        (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles.as_ptr().cast(), size_of_val(&handles)),
    ])?;
    // SAFETY: the struct is plain data, so all zeros is a valid value.
    let mut info: STARTUPINFOEXW = unsafe { zeroed() };
    info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [info.StartupInfo.hStdInput, info.StartupInfo.hStdOutput, info.StartupInfo.hStdError] = handles;
    info.lpAttributeList = attributes.list();
    // No name of a file and no argument of this app holds a quote or ends with a backslash.
    let mut line: Vec<u16> = std::iter::once(program.as_os_str().to_owned())
        .chain(arguments)
        .flat_map(|part| [u16::from(b'"')].into_iter().chain(part.encode_wide().collect::<Vec<_>>()).chain([u16::from(b'"'), u16::from(b' ')]))
        .collect();
    line.push(0);
    let program: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    // Windows starts nothing in a container without the first, which it changes to the folder of the container, and its
    // libraries find each other with the second.
    let environment: Vec<u16> = ["LOCALAPPDATA", "SystemRoot"]
        .into_iter()
        .filter_map(|variable| Some((variable, std::env::var_os(variable)?)))
        .flat_map(|(variable, value)| variable.encode_utf16().chain([u16::from(b'=')]).chain(value.encode_wide().collect::<Vec<_>>()).chain([0]).collect::<Vec<_>>())
        .chain([0, 0])
        .collect();
    // SAFETY: as above.
    let mut made: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: every pointer names a value that outlives the call, and the texts end with a zero.
    let started = unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED | CREATE_NO_WINDOW,
            environment.as_ptr().cast(),
            null(),
            &info.StartupInfo,
            &mut made,
        )
    };
    if started == 0 {
        return Err(io::Error::last_os_error());
    }
    let (process, thread) = (Handle(made.hProcess), Handle(made.hThread));
    let mut process = Process { process, job, models: Vec::new() };
    if let Err(code) = jobs::hold(&process.job, process.process.0, thread.0) {
        // It is not in the job, so the end of the job would leave it.
        // SAFETY: the handle is open.
        unsafe { windows_sys::Win32::System::Threading::TerminateProcess(process.process.0, ENDED) };
        process.kill();
        return Err(io::Error::other(code));
    }
    Ok((process, input, output))
}

/// A helper that runs. Its job ends it when this value goes, and when the app does.
pub struct Process {
    process: Handle,
    job: Handle,
    /// The models, which nobody may change while the helper runs: a library can read a file again.
    models: Vec<File>,
}

impl Process {
    pub fn ended(&mut self) -> bool {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.process.0, 0) != WAIT_TIMEOUT }
    }

    /// Ends it and waits until it is gone.
    pub fn kill(&mut self) {
        jobs::terminate(&self.job, ENDED);
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.process.0, INFINITE) };
        self.models.clear();
    }
}

/// Starts a program of the system with PowerShell, outside a container.
#[cfg(test)]
fn powershell(script: &str) -> (Process, PipeWriter, PipeReader) {
    use std::os::windows::io::IntoRawHandle;
    let ((theirs_in, input), (output, theirs_out)) = (pipe().unwrap(), pipe().unwrap());
    let mut command = crate::spawn::command("powershell");
    command.args(["-NoProfile", "-NonInteractive", "-Command", script]).stdin(theirs_in).stdout(theirs_out).stderr(std::process::Stdio::null());
    let child = command.spawn().expect("PowerShell starts");
    let (job, process) = (jobs::object().unwrap(), Handle(std::os::windows::io::OwnedHandle::from(child).into_raw_handle()));
    // SAFETY: both handles are open.
    assert_ne!(unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(job.0, process.0) }, 0);
    (Process { process, job, models: Vec::new() }, input, output)
}

/// A program that gives each byte back, for the tests of the link.
#[cfg(test)]
pub fn echoing() -> (Process, PipeWriter, PipeReader) {
    powershell(
        "$in = [Console]::OpenStandardInput(); $out = [Console]::OpenStandardOutput(); $bytes = New-Object byte[] 65536
         while (($read = $in.Read($bytes, 0, $bytes.Length)) -gt 0) { $out.Write($bytes, 0, $read); $out.Flush() }",
    )
}

/// A program that neither reads nor writes, for the tests of the link.
#[cfg(test)]
pub fn stuck() -> (Process, PipeWriter, PipeReader) {
    powershell("Start-Sleep 600")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        process::Command,
        thread,
    };

    /// What curl prints in the container for one address, and the code that it ends with.
    fn curl(container: &Container, address: &str) -> (String, u32) {
        let program = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/curl.exe");
        let arguments = ["--silent", "--max-time", "5", address].map(OsString::from);
        let (mut process, _, mut output) = contained(container, &program, arguments.into_iter()).unwrap();
        let mut heard = String::new();
        output.read_to_string(&mut heard).unwrap();
        let mut code = 0;
        // SAFETY: the handle is open and `code` is a valid out pointer.
        unsafe {
            WaitForSingleObject(process.process.0, 10_000);
            windows_sys::Win32::System::Threading::GetExitCodeProcess(process.process.0, &mut code);
        }
        process.kill();
        (heard, code)
    }

    #[test]
    fn a_helper_reads_its_model_and_nothing_else_of_the_person_and_reaches_no_network() {
        let folder = crate::test_support::fresh_path("lw-contained-ñ");
        // What curl ends with when it cannot read a file, and when it cannot connect or waits in vain.
        const NO_FILE: u32 = 37;
        const NO_CONNECTION: [u32; 2] = [7, 28];
        std::fs::create_dir_all(&folder).unwrap();
        let address = |name: &str| format!("file:///{}", folder.join(name).display()).replace('\\', "/");
        std::fs::write(folder.join("model"), "weights").unwrap();
        std::fs::write(folder.join("other"), "private").unwrap();
        let container = Container::of_helpers().unwrap();
        let model = File::open(folder.join("model")).unwrap();
        assert_eq!(curl(&container, &address("model")), (String::new(), NO_FILE), "a file of the person is closed until it is handed over");
        let held = hand_over(&model, &container).unwrap();
        assert_eq!(curl(&container, &address("model")), ("weights".into(), 0));
        assert_eq!(curl(&container, &address("other")), (String::new(), NO_FILE));
        assert!(std::fs::write(folder.join("model"), "x").is_err(), "nobody changes it while it is held");
        drop(held);
        let held = hand_over(&model, &container).unwrap();
        assert!(name(&held).unwrap().to_string_lossy().ends_with("model"), "a second time, when it is on the list already");
        drop((held, model));

        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        thread::spawn(move || {
            for stream in server.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 1024]);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
            }
        });
        let outside = Command::new("curl").args(["--silent", "--max-time", "5", &address]).output().unwrap();
        assert_eq!(outside.stdout, b"hello", "the server answers a program that is not contained");
        let (heard, code) = curl(&container, &address);
        assert!(heard.is_empty() && NO_CONNECTION.contains(&code), "{heard} {code}");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
