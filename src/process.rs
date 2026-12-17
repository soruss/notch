//! Looking up a process's parent, to walk from a hook up to the agent that
//! ran it and on up to the app the agent is running in.

use std::ffi::c_void;

/// `struct proc_bsdshortinfo` from <sys/proc_info.h>.
#[repr(C)]
struct ShortInfo {
    pid: u32,
    parent: u32,
    group: u32,
    status: u32,
    name: [u8; 16],
    flags: u32,
    ids: [u32; 6],
    reserved: u32,
}

const PROC_PIDT_SHORTBSDINFO: i32 = 13;

extern "C" {
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, size: i32) -> i32;
}

pub struct Process {
    pub parent: i32,
    name: [u8; 16],
}

impl Process {
    pub fn lookup(pid: i32) -> Option<Process> {
        let size = std::mem::size_of::<ShortInfo>() as i32;
        let mut info = std::mem::MaybeUninit::<ShortInfo>::zeroed();
        let info = unsafe {
            if proc_pidinfo(pid, PROC_PIDT_SHORTBSDINFO, 0, info.as_mut_ptr().cast(), size) != size {
                return None;
            }
            info.assume_init()
        };
        Some(Process { parent: info.parent as i32, name: info.name })
    }

    /// The executable's name, cut to 16 bytes by the system.
    pub fn name(&self) -> &[u8] {
        let length = self.name.iter().position(|&byte| byte == 0).unwrap_or(self.name.len());
        &self.name[..length]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_this_process_and_its_parent() {
        let me = Process::lookup(std::process::id() as i32).expect("this process exists");
        assert!(me.parent > 0);
        assert!(!me.name().is_empty());
        assert!(Process::lookup(me.parent).is_some());
        // launchd belongs to root; its details are still readable.
        assert_eq!(Process::lookup(1).expect("launchd exists").name(), b"launchd");
        assert!(Process::lookup(i32::MAX).is_none());
    }
}
