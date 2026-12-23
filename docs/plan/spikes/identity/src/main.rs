use core_foundation::{base::{TCFType, CFType}, dictionary::CFDictionary, string::CFString, data::CFData};
use security_framework::os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecRequirement};
use std::{io::{Read, Write}, os::{fd::AsRawFd, unix::net::{UnixListener, UnixStream}}, time::Instant};
const LOCAL_PEERTOKEN: i32 = 0x006; const SOL_LOCAL: i32 = 0;
fn parent(pid: i32) -> Option<i32> {
    let mut i: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut i).cast(), size_of::<libc::proc_bsdinfo>() as i32) };
    (n > 0).then_some(i.pbi_ppid as i32)
}
fn check(code: &SecCode, req: &str) -> bool { req.parse::<SecRequirement>().is_ok_and(|r| code.check_validity(Flags::NONE, &r).is_ok()) }
fn by_pid(pid: i32) -> Option<SecCode> { let mut a = GuestAttributes::new(); a.set_pid(pid); SecCode::copy_guest_with_attribues(None, &a, Flags::NONE).ok() }
fn main() {
    let p = "/tmp/ident-spike.sock"; 
    if std::env::args().nth(1).as_deref() == Some("bridge") { let mut s = UnixStream::connect(p).unwrap(); let mut b = String::new(); s.read_to_string(&mut b).unwrap(); println!("{b}"); return; }
    let _ = std::fs::remove_file(p); let l = UnixListener::bind(p).unwrap();
    for s in l.incoming() { let mut s = s.unwrap(); let t = Instant::now();
        let mut tok = [0u32; 8]; let mut len = 32u32;
        let rc = unsafe { libc::getsockopt(s.as_raw_fd(), SOL_LOCAL, LOCAL_PEERTOKEN, tok.as_mut_ptr().cast(), &mut len) };
        let bytes: Vec<u8> = tok.iter().flat_map(|w| w.to_ne_bytes()).collect(); let data = CFData::from_buffer(&bytes);
        let mut a = GuestAttributes::new(); a.set_audit_token(data.as_concrete_TypeRef());
        let me = SecCode::copy_guest_with_attribues(None, &a, Flags::NONE);
        let mut out = format!("peertoken rc={rc} uid={} pid={} bridge code resolved={}\n", tok[1], tok[5], me.is_ok());
        let mut pid = tok[5] as i32;
        while let Some(pp) = parent(pid) { if pp <= 1 { break } pid = pp;
            let Some(c) = by_pid(pid) else { out += &format!("  pid {pid}: no code\n"); continue };
            out += &format!("  ancestor {}: apple_platform={} anthropic_claude={} valid_any={}\n", c.path(Flags::NONE).ok().and_then(|u| u.to_path()).and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_default(), check(&c, "anchor apple"), check(&c, "anchor apple generic and identifier \"com.anthropic.claude-code\" and certificate leaf[subject.OU] = \"Q6L2SF6YDW\""), check(&c, "anchor apple generic"));
        }
        out += &format!("took {:?}", t.elapsed()); let _ = s.write_all(out.as_bytes());
    }
    let _: Option<(CFType, CFDictionary, CFString)> = None;
}
