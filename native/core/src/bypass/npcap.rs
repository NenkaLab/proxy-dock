//! Npcap (the user installs it from npcap.com: its free edition may not be shipped with other programs), loaded while
//! the app runs: whole frames read from and put on a network card, below Windows' IP stack.

use crate::i18n::tr;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};

pub const PAGE: &str = "https://npcap.com/#download";

type Pcap = *mut c_void;

#[repr(C)]
struct Header {
    sec: i32,
    usec: i32,
    caplen: u32,
    len: u32,
}

struct Api {
    create: extern "C" fn(*const c_char, *mut c_char) -> Pcap,
    set_snaplen: extern "C" fn(Pcap, c_int) -> c_int,
    set_buffer_size: extern "C" fn(Pcap, c_int) -> c_int,
    set_immediate_mode: extern "C" fn(Pcap, c_int) -> c_int,
    set_timeout: extern "C" fn(Pcap, c_int) -> c_int,
    activate: extern "C" fn(Pcap) -> c_int,
    next_ex: extern "C" fn(Pcap, *mut *mut Header, *mut *const u8) -> c_int,
    sendpacket: extern "C" fn(Pcap, *const u8, c_int) -> c_int,
    geterr: extern "C" fn(Pcap) -> *const c_char,
    close: extern "C" fn(Pcap),
}

fn dll() -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join("Npcap").join("wpcap.dll")
}

/// Npcap is on this PC.
pub fn installed() -> bool {
    dll().is_file()
}

// (the types are the fields' own)
#[allow(clippy::missing_transmute_annotations)]
fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let path: Vec<u16> = dll().as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a full path of the system's own folder; the functions are wpcap's, with their documented signatures
        unsafe {
            let m = LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH);
            if m.is_null() {
                return None;
            }
            macro_rules! get {
                ($name:literal) => {
                    std::mem::transmute(GetProcAddress(m, concat!($name, "\0").as_ptr())?)
                };
            }
            Some(Api {
                create: get!("pcap_create"),
                set_snaplen: get!("pcap_set_snaplen"),
                set_buffer_size: get!("pcap_set_buffer_size"),
                set_immediate_mode: get!("pcap_set_immediate_mode"),
                set_timeout: get!("pcap_set_timeout"),
                activate: get!("pcap_activate"),
                next_ex: get!("pcap_next_ex"),
                sendpacket: get!("pcap_sendpacket"),
                geterr: get!("pcap_geterr"),
                close: get!("pcap_close"),
            })
        }
    })
    .as_ref()
    .ok_or_else(|| tr("Npcap is not installed. QEMU needs it to reach the network card directly"))
}

/// One opened network card.
pub struct Card {
    api: &'static Api,
    p: Pcap,
}

// SAFETY: a pcap handle may move between threads; it is used by one at a time (`&mut self`)
unsafe impl Send for Card {}

impl Card {
    /// `guid`: the adapter's InterfaceGuid, with its braces. Not promiscuous: what the card gets for itself.
    pub fn open(guid: &str) -> Result<Card, String> {
        let api = api()?;
        let name = CString::new(format!(r"\Device\NPF_{guid}")).map_err(|e| e.to_string())?;
        let mut err = [0 as c_char; 256];
        let p = (api.create)(name.as_ptr(), err.as_mut_ptr());
        if p.is_null() {
            // SAFETY: pcap ends its message with a NUL inside its 256 bytes
            return Err(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned());
        }
        let card = Card { api, p };
        (api.set_snaplen)(p, 65535);
        (api.set_buffer_size)(p, 8 << 20);
        // (each frame at once; the timeout only bounds the wait when there is none)
        (api.set_immediate_mode)(p, 1);
        (api.set_timeout)(p, 200);
        if (api.activate)(p) < 0 { Err(card.error()) } else { Ok(card) }
    }

    pub fn error(&self) -> String {
        // SAFETY: the handle's own message, NUL terminated
        unsafe { CStr::from_ptr((self.api.geterr)(self.p)) }.to_string_lossy().trim().to_string()
    }

    /// The next frame into `buf`: Ok(0) = none came for a while, Err = the card is gone.
    pub fn read(&mut self, buf: &mut Vec<u8>) -> Result<usize, String> {
        let (mut h, mut d) = (std::ptr::null_mut(), std::ptr::null());
        buf.clear();
        match (self.api.next_ex)(self.p, &mut h, &mut d) {
            1 if !h.is_null() && !d.is_null() => {
                // SAFETY: a frame came, so both are set, and valid until the next call; copied here
                buf.extend_from_slice(unsafe { std::slice::from_raw_parts(d, (*h).caplen as usize) });
                Ok(buf.len())
            }
            0 => Ok(0),
            _ => Err(self.error()),
        }
    }

    pub fn write(&mut self, frame: &[u8]) -> Result<(), String> {
        match (self.api.sendpacket)(self.p, frame.as_ptr(), frame.len() as c_int) {
            0 => Ok(()),
            _ => Err(self.error()),
        }
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        (self.api.close)(self.p);
    }
}
