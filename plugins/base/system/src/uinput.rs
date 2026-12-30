//! Phosphor's own keyboard: a virtual one the kernel makes through /dev/uinput. It works in every session,
//! needs no other program, and if this plugin ever dies the kernel lets go of whatever it held.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::time::Duration;

use anyhow::{bail, Context, Result};

// linux/uinput.h
const SET_EVBIT: u32 = 0x4004_5564;
const SET_KEYBIT: u32 = 0x4004_5565;
const DEV_SETUP: u32 = 0x405c_5503;
const DEV_CREATE: u32 = 0x5501;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;

fn path() -> String {
    std::env::var("PHOSPHOR_UINPUT").unwrap_or_else(|_| "/dev/uinput".into()) // the tests use a plain file
}

fn open() -> std::io::Result<File> {
    OpenOptions::new().append(true).custom_flags(libc::O_NONBLOCK).open(path())
}

/// Whether we may use it. Makes nothing.
pub fn allowed() -> bool {
    open().is_ok()
}

pub struct Uinput(File);

impl Uinput {
    pub async fn create() -> Result<Self> {
        let f = open().with_context(|| format!("Phosphor isn't allowed to make a keyboard ({})", path()))?;
        if f.metadata()?.file_type().is_char_device() {
            let fd = f.as_raw_fd();
            // SAFETY: requests and arguments as linux/uinput.h describes them, on a descriptor we own; `setup` is plain
            // data (all zeroes is valid) and outlives the call.
            unsafe {
                let set = |req: u32, v: libc::c_int| if libc::ioctl(fd, req as _, v) < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
                set(SET_EVBIT, EV_KEY.into())?;
                // everything a keyboard has up to F24, without the power, sleep and wake keys
                for code in (1..=194).filter(|c| ![116, 142, 143].contains(c)) {
                    set(SET_KEYBIT, code)?;
                }
                let mut setup: libc::uinput_setup = std::mem::zeroed();
                setup.id.bustype = 0x06; // virtual
                setup.id.vendor = 0x5048;
                setup.id.product = 1;
                for (to, from) in setup.name.iter_mut().zip(b"Phosphor Keyboard") {
                    *to = *from as libc::c_char;
                }
                if libc::ioctl(fd, DEV_SETUP as _, &setup) < 0 || libc::ioctl(fd, DEV_CREATE as _) < 0 {
                    bail!("couldn't make a keyboard: {}", std::io::Error::last_os_error());
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await; // the desktop needs a moment to notice it
        }
        Ok(Uinput(f))
    }

    /// Push keys down or let them go, by their code.
    pub fn send(&mut self, codes: &[u32], down: bool) -> Result<()> {
        for c in codes {
            self.event(EV_KEY, *c as u16, i32::from(down))?;
            self.event(EV_SYN, 0, 0)?;
        }
        Ok(())
    }

    fn event(&mut self, kind: u16, code: u16, value: i32) -> Result<()> {
        // SAFETY: input_event is plain data; the kernel fills in the time. Read back as its bytes below, all of
        // them initialised by zeroed().
        let bytes = unsafe {
            let mut e: libc::input_event = std::mem::zeroed();
            e.type_ = kind;
            e.code = code;
            e.value = value;
            std::mem::transmute::<libc::input_event, [u8; std::mem::size_of::<libc::input_event>()]>(e)
        };
        self.0.write_all(&bytes).context("the virtual keyboard stopped working")
    }
}

#[cfg(test)]
mod tests {
    /// Makes a real one, so only when asked: cargo test -p phosphor-system -- --ignored. Presses nothing: it lets go
    /// of a key that isn't down, which the kernel takes and drops.
    #[tokio::test]
    #[ignore = "makes a real virtual keyboard"]
    async fn the_kernel_takes_it() {
        let listed = || std::fs::read_to_string("/proc/bus/input/devices").unwrap().contains("Phosphor Keyboard");
        let mut k = super::Uinput::create().await.unwrap();
        assert!(listed());
        k.send(&[194], false).unwrap();
        drop(k);
        assert!(!listed(), "gone with it");
    }
}
