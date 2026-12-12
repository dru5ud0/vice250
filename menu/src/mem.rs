// Process memory access for Kyty. The game must be started with native/libptrace_any.so
// in LD_PRELOAD (PR_SET_PTRACER_ANY), otherwise /proc/<pid>/mem is denied by Yama.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;

pub struct Memory {
    pub pid: u32,
    file: File,
}

impl Memory {
    pub fn attach(pid: u32) -> io::Result<Self> {
        let file = File::options()
            .read(true)
            .write(true)
            .open(format!("/proc/{pid}/mem"))?;
        Ok(Self { pid, file })
    }

    pub fn read_at(&self, addr: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            let n = self.file.read_at(&mut buf[done..], addr + done as u64)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "short read"));
            }
            done += n;
        }
        Ok(())
    }

    pub fn write_at(&self, addr: u64, buf: &[u8]) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            let n = self.file.write_at(&buf[done..], addr + done as u64)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "short write"));
            }
            done += n;
        }
        Ok(())
    }

    pub fn read_u64(&self, addr: u64) -> io::Result<u64> {
        let mut b = [0u8; 8];
        self.read_at(addr, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }
}

pub fn find_pid() -> Option<u32> {
    for entry in fs::read_dir("/proc").ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let comm = fs::read_to_string(format!("/proc/{name}/comm")).unwrap_or_default();
        if comm.trim() == "kyty_emulator" {
            if let Ok(pid) = name.parse() {
                return Some(pid);
            }
        }
    }
    None
}
