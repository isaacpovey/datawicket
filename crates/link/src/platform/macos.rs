#![expect(unsafe_code, reason = "the only module that calls macOS directly")]

use std::{
    ffi::{OsStr, c_int, c_void},
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::ffi::OsStrExt,
    },
    path::PathBuf,
    ptr,
};

use core_foundation::{
    ConcreteCFType,
    array::CFArray,
    base::{CFType, OSStatus, TCFType},
    data::CFData,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use libc::{pid_t, uid_t};
use mach2::{
    kern_return::{KERN_SUCCESS, kern_return_t},
    mach_port::mach_port_deallocate,
    mach_types::task_name_t,
    message::audit_token_t,
    port::{MACH_PORT_NULL, mach_port_t},
    task::task_info,
    task_info::{TASK_AUDIT_TOKEN, TASK_AUDIT_TOKEN_COUNT},
    traps::mach_task_self,
};
use security_framework::{
    certificate::SecCertificate,
    os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecRequirement},
};
use security_framework_sys::code_signing::{SecCSFlags, SecStaticCodeRef};
use tokio::io::{Interest, unix::AsyncFd};

const PATH_BYTES: usize = 4096;
/// The most the kernel lets a program be started with, and the largest buffer it accepts.
const ARGUMENT_BYTES: usize = 1024 * 1024;

const SIGNING_INFORMATION: SecCSFlags = 1 << 1;
const ANY_CODE: &str = "always";

unsafe extern "C" {
    fn task_name_for_pid(target: mach_port_t, pid: c_int, name: *mut task_name_t) -> kern_return_t;
    fn proc_pidpath_audittoken(token: *mut audit_token_t, buffer: *mut c_void, size: u32) -> c_int;
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecCodeInfoCertificates: CFStringRef;
    static kSecCodeInfoIdentifier: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
    static kSecCodeInfoUnique: CFStringRef;

    fn SecCodeCopySigningInformation(
        code: SecStaticCodeRef,
        flags: SecCSFlags,
        information: *mut CFDictionaryRef,
    ) -> OSStatus;
}

/// One program in one process. The kernel gives a process a new version each time it is
/// created or runs another program, so unlike a process id this is never reused.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AuditToken([u32; 8]);

impl AuditToken {
    pub fn of_peer(socket: &impl AsRawFd) -> io::Result<Self> {
        let mut token = [0; 8];
        let mut size = libc::socklen_t::try_from(size_of_val(&token)).map_err(io::Error::other)?;
        // SAFETY: `token` has room for `size` bytes, and any bytes are valid integers.
        let status = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERTOKEN,
                token.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        succeeded(status)?;
        Ok(Self(token))
    }

    pub fn of_process(pid: pid_t) -> io::Result<Self> {
        let task = TaskName::of(pid)?;
        let mut token = audit_token_t { val: [0; 8] };
        let mut count = TASK_AUDIT_TOKEN_COUNT;
        // SAFETY: `token` has room for `count` integers.
        let status = unsafe {
            task_info(
                task.0,
                TASK_AUDIT_TOKEN,
                (&raw mut token).cast(),
                &raw mut count,
            )
        };
        mach_succeeded(status)?;
        Ok(Self(token.val))
    }

    pub fn pid(self) -> pid_t {
        self.0[5].cast_signed()
    }

    pub fn version(self) -> i32 {
        self.0[7].cast_signed()
    }

    pub fn path(self) -> io::Result<PathBuf> {
        let mut token = audit_token_t { val: self.0 };
        let mut path = [0_u8; PATH_BYTES];
        let size = u32::try_from(path.len()).map_err(io::Error::other)?;
        // SAFETY: `path` has room for `size` bytes, and `token` is only read.
        let length =
            unsafe { proc_pidpath_audittoken(&raw mut token, path.as_mut_ptr().cast(), size) };
        path_from(&path[..positive(length)?])
    }
}

struct TaskName(task_name_t);

impl TaskName {
    fn of(pid: pid_t) -> io::Result<Self> {
        let mut name = MACH_PORT_NULL;
        let this_task = own_task();
        // SAFETY: `name` has room for the one port name that is written.
        let status = unsafe { task_name_for_pid(this_task, pid, &raw mut name) };
        mach_succeeded(status)?;
        Ok(Self(name))
    }
}

impl Drop for TaskName {
    fn drop(&mut self) {
        let this_task = own_task();
        // SAFETY: this owns the port name, which is not used again.
        unsafe { mach_port_deallocate(this_task, self.0) };
    }
}

fn own_task() -> mach_port_t {
    // SAFETY: reads a port name that is set before `main` and never changes.
    unsafe { mach_task_self() }
}

/// # Safety
///
/// The kernel fills in a `Self` when asked for `FLAVOR`, and all zeros is a valid `Self`.
unsafe trait ProcessInfo {
    const FLAVOR: c_int;
}

/// `proc_uniqidentifierinfo` in Apple's published kernel source. Not in the SDK.
#[repr(C)]
struct Lineage {
    executable_uuid: [u8; 16],
    unique_id: u64,
    parent_unique_id: u64,
    version: i32,
    first_parent_version: i32,
    reserved: [u64; 2],
}

// SAFETY: matches the kernel's struct, and holds only integers.
unsafe impl ProcessInfo for Lineage {
    const FLAVOR: c_int = 17;
}

// SAFETY: this is the struct for this flavour, and it holds only integers.
unsafe impl ProcessInfo for libc::proc_bsdshortinfo {
    const FLAVOR: c_int = libc::PROC_PIDT_SHORTBSDINFO;
}

// SAFETY: this is the struct for this flavour, and it holds only integers.
unsafe impl ProcessInfo for libc::proc_bsdinfo {
    const FLAVOR: c_int = libc::PROC_PIDTBSDINFO;
}

// SAFETY: this is the struct for this flavour, and it holds only integers.
unsafe impl ProcessInfo for libc::proc_vnodepathinfo {
    const FLAVOR: c_int = libc::PROC_PIDVNODEPATHINFO;
}

fn process_info<T: ProcessInfo>(pid: pid_t) -> io::Result<T> {
    let mut info = MaybeUninit::<T>::zeroed();
    let size = c_int::try_from(size_of::<T>()).map_err(io::Error::other)?;
    // SAFETY: `info` has room for `size` bytes.
    let filled = unsafe { libc::proc_pidinfo(pid, T::FLAVOR, 0, info.as_mut_ptr().cast(), size) };
    if filled != size {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the kernel filled all of it, and `ProcessInfo` promises that is a valid `T`.
    Ok(unsafe { info.assume_init() })
}

/// What a process was when it was created.
pub struct Birth {
    pub version: i32,
    /// The version its parent had. The parent has another one if it ran a new program since.
    pub parent_version: i32,
}

pub fn birth(pid: pid_t) -> io::Result<Birth> {
    let lineage = process_info::<Lineage>(pid)?;
    Ok(Birth {
        version: lineage.version,
        parent_version: lineage.first_parent_version,
    })
}

pub fn parent_id(pid: pid_t) -> io::Result<pid_t> {
    Ok(process_info::<libc::proc_bsdshortinfo>(pid)?
        .pbsi_ppid
        .cast_signed())
}

/// Seconds and nanoseconds since 1970.
pub fn started_at(pid: pid_t) -> io::Result<(i64, i64)> {
    let info = process_info::<libc::proc_bsdinfo>(pid)?;
    let nanoseconds = info.pbi_start_tvusec * 1000;
    Ok((
        info.pbi_start_tvsec.cast_signed(),
        nanoseconds.cast_signed(),
    ))
}

pub fn working_folder(pid: pid_t) -> io::Result<PathBuf> {
    let folders = process_info::<libc::proc_vnodepathinfo>(pid)?;
    let path: Vec<u8> = folders
        .pvi_cdir
        .vip_path
        .as_flattened()
        .iter()
        .map(|character| character.cast_unsigned())
        .take_while(|byte| *byte != 0)
        .collect();
    path_from(&path)
}

/// Unlike [`AuditToken::path`], this also works for programs of other users.
pub fn path_of_process(pid: pid_t) -> io::Result<PathBuf> {
    let mut path = [0_u8; PATH_BYTES];
    let size = u32::try_from(path.len()).map_err(io::Error::other)?;
    // SAFETY: `path` has room for `size` bytes.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), size) };
    path_from(&path[..positive(length)?])
}

/// The number of arguments, the program's path, its arguments and then its environment, as
/// `KERN_PROCARGS2` gives them.
pub fn raw_arguments(pid: pid_t) -> io::Result<Vec<u8>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut arguments = vec![0; ARGUMENT_BYTES];
    let mut size = arguments.len();
    // SAFETY: `name` holds three integers, and `arguments` has room for `size` bytes.
    let status = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            arguments.as_mut_ptr().cast(),
            &raw mut size,
            ptr::null_mut(),
            0,
        )
    };
    succeeded(status)?;
    arguments.truncate(size);
    Ok(arguments)
}

/// Its descriptor can be read once the process has ended or runs another program.
#[derive(Debug)]
pub struct ProcessWatch(OwnedFd);

impl ProcessWatch {
    pub fn start(pid: pid_t) -> io::Result<Self> {
        // SAFETY: takes no arguments.
        let queue = unsafe { libc::kqueue() };
        succeeded(queue)?;
        // SAFETY: `queue` was just opened and nothing else owns it.
        let queue = unsafe { OwnedFd::from_raw_fd(queue) };
        let change = libc::kevent {
            ident: usize::try_from(pid).map_err(io::Error::other)?,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD,
            fflags: libc::NOTE_EXIT | libc::NOTE_EXEC,
            data: 0,
            udata: ptr::null_mut(),
        };
        // SAFETY: reads the one change, and writes no events because there is room for none.
        let status = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &raw const change,
                1,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        };
        succeeded(status)?;
        Ok(Self(queue))
    }

    /// Call this inside the Tokio runtime.
    pub fn into_async(self) -> io::Result<AsyncFd<Self>> {
        // SAFETY: the descriptor is owned by `self`, which `AsyncFd` keeps, so it stays open and
        // the same until both are dropped.
        let registered = unsafe { AsyncFd::register_with_interest(self, Interest::READABLE) };
        Ok(registered?)
    }

    pub fn has_ended(&self) -> bool {
        let mut queue = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `queue` is the one entry that is read and written.
        let ready = unsafe { libc::poll(&raw mut queue, 1, 0) };
        ready != 0
    }
}

impl AsRawFd for ProcessWatch {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

/// What a signature says about itself. Proves nothing until a requirement is met.
pub struct Signature {
    pub identifier: String,
    pub team: Option<String>,
    pub code_hash: Vec<u8>,
    pub certificate_name: Option<String>,
}

/// These look at the code that is running now and compare it with the file it came from.
/// Each one starts afresh, so macOS cannot reuse the result of an earlier and weaker check.
impl AuditToken {
    /// Whether the code is intact and meets `requirement`, which is written in Apple's code
    /// signing requirement language.
    pub fn meets(self, requirement: &str) -> bool {
        self.checked_code(Check {
            requirement,
            flags: Flags::NONE,
        })
        .is_some()
    }

    /// The same, and Apple has not revoked the certificate. macOS asks Apple the first time it
    /// sees a certificate, which takes 100 to 300 ms, and then remembers the answer.
    pub fn meets_unrevoked(self, requirement: &str) -> bool {
        self.checked_code(Check {
            requirement,
            flags: Flags::ENFORCE_REVOCATION_CHECKS,
        })
        .is_some()
    }

    /// `None` unless the code is intact.
    pub fn signature(self) -> Option<Signature> {
        let code = self.checked_code(Check {
            requirement: ANY_CODE,
            flags: Flags::NONE,
        })?;
        let details = signing_details(&code)?;
        Some(Signature {
            identifier: details.find::<CFString>(Detail::Identifier)?.to_string(),
            team: details
                .find::<CFString>(Detail::Team)
                .map(|team| team.to_string()),
            code_hash: details.find::<CFData>(Detail::CodeHash)?.to_vec(),
            certificate_name: details
                .leaf_certificate()
                .map(|certificate| certificate.subject_summary()),
        })
    }

    fn checked_code(self, check: Check<'_>) -> Option<SecCode> {
        let bytes: Vec<u8> = self.0.iter().flat_map(|word| word.to_ne_bytes()).collect();
        let token = CFData::from_buffer(&bytes);
        let mut attributes = GuestAttributes::new();
        attributes.set_audit_token(token.as_concrete_TypeRef());
        let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE).ok()?;
        let requirement = check.requirement.parse::<SecRequirement>().ok()?;
        code.check_validity(check.flags, &requirement).ok()?;
        Some(code)
    }
}

#[derive(Clone, Copy)]
struct Check<'a> {
    requirement: &'a str,
    flags: Flags,
}

fn signing_details(code: &SecCode) -> Option<SigningDetails> {
    let mut details = ptr::null();
    // SAFETY: macOS documents that running code is accepted here too, and `details` has room
    // for the one reference that is written.
    let status = unsafe {
        SecCodeCopySigningInformation(
            code.as_concrete_TypeRef().cast(),
            SIGNING_INFORMATION,
            &raw mut details,
        )
    };
    if status != 0 || details.is_null() {
        return None;
    }
    // SAFETY: a "copy" function leaves us one reference to release, and the keys of this
    // dictionary are strings.
    Some(SigningDetails(unsafe {
        CFDictionary::wrap_under_create_rule(details)
    }))
}

struct SigningDetails(CFDictionary<CFString, CFType>);

impl SigningDetails {
    fn find<T: ConcreteCFType>(&self, detail: Detail) -> Option<T> {
        self.0.find(detail.key())?.downcast()
    }

    fn leaf_certificate(&self) -> Option<SecCertificate> {
        let chain = self.find::<CFArray>(Detail::Certificates)?;
        let leaf = *chain.get(0)?;
        // SAFETY: arrays from this dictionary hold Core Foundation objects, and `chain` keeps
        // this one alive until it is retained here.
        unsafe { CFType::wrap_under_get_rule(leaf) }.downcast()
    }
}

#[derive(Clone, Copy)]
enum Detail {
    Certificates,
    CodeHash,
    Identifier,
    Team,
}

impl Detail {
    fn key(self) -> CFString {
        let key = match self {
            // SAFETY: a constant that macOS sets before `main`.
            Self::Certificates => unsafe { kSecCodeInfoCertificates },
            // SAFETY: a constant that macOS sets before `main`.
            Self::CodeHash => unsafe { kSecCodeInfoUnique },
            // SAFETY: a constant that macOS sets before `main`.
            Self::Identifier => unsafe { kSecCodeInfoIdentifier },
            // SAFETY: a constant that macOS sets before `main`.
            Self::Team => unsafe { kSecCodeInfoTeamIdentifier },
        };
        // SAFETY: each of these is a string that is never freed. This adds a reference and
        // releases it again.
        unsafe { CFString::wrap_under_get_rule(key) }
    }
}

/// The folder that only this user can open. `$TMPDIR` is not used because an agent can change it.
pub fn user_temp_folder() -> io::Result<PathBuf> {
    let mut path = [0_u8; PATH_BYTES];
    // SAFETY: `path` has room for the size that is passed.
    let length = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            path.as_mut_ptr().cast(),
            path.len(),
        )
    };
    if length == 0 || length > path.len() {
        return Err(io::Error::last_os_error());
    }
    path_from(&path[..length - 1])
}

pub fn own_user() -> uid_t {
    // SAFETY: takes nothing and cannot fail.
    unsafe { libc::geteuid() }
}

fn path_from(bytes: &[u8]) -> io::Result<PathBuf> {
    match bytes {
        [] => Err(io::ErrorKind::NotFound.into()),
        path => Ok(PathBuf::from(OsStr::from_bytes(path))),
    }
}

fn positive(length: c_int) -> io::Result<usize> {
    match usize::try_from(length) {
        Ok(length) if length > 0 => Ok(length),
        _ => Err(io::Error::last_os_error()),
    }
}

fn succeeded(status: c_int) -> io::Result<()> {
    match status {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Mach has its own error numbers. Every one here means the process cannot be looked at.
fn mach_succeeded(status: kern_return_t) -> io::Result<()> {
    match status {
        KERN_SUCCESS => Ok(()),
        _ => Err(io::ErrorKind::NotFound.into()),
    }
}
