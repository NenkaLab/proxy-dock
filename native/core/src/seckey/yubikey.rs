//! A YubiKey's HMAC-SHA1 challenge-response (slot 2, as KeePassXC and others use it): a fixed challenge goes in,
//! the key answers with HMAC-SHA1(its secret, challenge) after a touch when the slot asks for one. The slot is set
//! up with YubiKey Manager ("Challenge-response", HMAC-SHA1); RouteDock does not write to the key.
//!
//! The talk is the YubiKey's OTP interface: 8-byte HID feature reports carrying a 70-byte frame (64 bytes of data,
//! the command, a CRC-16) seven bytes at a time, and the answer read back the same way ([`exchange`], over any
//! [`Port`]; tested against [`SoftKey`]).

use super::KeyError;
use std::time::{Duration, Instant};

/// what is sent (the slot's own salt goes into the key made from the answer)
pub const CHALLENGE: &[u8] = b"proxydock-app-lock-yubikey-v1";
/// HMAC-SHA1 challenge to slot 2
pub const CMD_HMAC_SLOT2: u8 = 0x38;
const DATA: usize = 64;
const FRAME: usize = 70;
const REPORT_DATA: usize = 7;
/// the key is still taking a report
const WRITE_FLAG: u8 = 0x80;
/// an answer is waiting
const PENDING_FLAG: u8 = 0x40;
/// waiting for a touch
const TOUCH_FLAG: u8 = 0x20;
const SEQ_MASK: u8 = 0x1f;
/// a frame's CRC over data and CRC together
const CRC_RESIDUAL: u16 = 0xf0b8;
/// how long a touch is waited for
const TOUCH_WAIT: Duration = Duration::from_secs(20);

/// one HID feature report, both ways (without the report ID)
pub trait Port {
    fn set(&mut self, report: &[u8; 8]) -> Result<(), KeyError>;
    fn get(&mut self) -> Result<[u8; 8], KeyError>;
}

/// ISO 13239 CRC-16 (as the YubiKey computes it)
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xffff;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            let low = crc & 1;
            crc >>= 1;
            if low != 0 {
                crc ^= 0x8408;
            }
        }
    }
    crc
}

/// the challenge in 64 bytes, padded with a byte unlike its last (the key may cut trailing copies of it)
fn padded(challenge: &[u8]) -> [u8; DATA] {
    let mut out = [0u8; DATA];
    let n = challenge.len().min(DATA);
    out[..n].copy_from_slice(&challenge[..n]);
    let pad = if challenge.last() == Some(&0) { 1 } else { 0 };
    out[n..].fill(pad);
    out
}

fn frame(cmd: u8, challenge: &[u8]) -> [u8; FRAME] {
    let mut f = [0u8; FRAME];
    let data = padded(challenge);
    f[..DATA].copy_from_slice(&data);
    f[DATA] = cmd;
    f[DATA + 1..DATA + 3].copy_from_slice(&(!crc16(&data)).to_le_bytes());
    f
}

fn wait_writable(port: &mut dyn Port) -> Result<(), KeyError> {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        if port.get()?[7] & WRITE_FLAG == 0 {
            return Ok(());
        }
        if Instant::now() > until {
            return Err(KeyError::Other("the key does not take the report".into()));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Send `cmd` with `challenge` and read the answer's `len` bytes (checked with its CRC).
pub fn exchange(port: &mut dyn Port, cmd: u8, challenge: &[u8], len: usize) -> Result<Vec<u8>, KeyError> {
    let f = frame(cmd, challenge);
    for (seq, chunk) in f.chunks(REPORT_DATA).enumerate() {
        // (all-zero chunks in the middle are left out: the key fills them in)
        if seq == 0 || seq == FRAME / REPORT_DATA - 1 || chunk.iter().any(|&b| b != 0) {
            let mut r = [0u8; 8];
            r[..REPORT_DATA].copy_from_slice(chunk);
            r[7] = WRITE_FLAG | seq as u8;
            wait_writable(port)?;
            port.set(&r)?;
        }
    }
    let mut answer = Vec::new();
    let mut seq = 0u8;
    let mut until = Instant::now() + Duration::from_secs(2);
    loop {
        let r = port.get()?;
        let status = r[7];
        if status & PENDING_FLAG != 0 {
            if status & SEQ_MASK == seq {
                answer.extend_from_slice(&r[..REPORT_DATA]);
                seq += 1;
            } else if status & SEQ_MASK == 0 {
                // all read: the key's state back to idle
                port.set(&[0, 0, 0, 0, 0, 0, 0, 0x8f])?;
                break;
            }
        } else if status == 0 {
            // nothing pending and nothing coming: slot 2 is not set up for challenge-response
            return Err(KeyError::Missing);
        } else if status & TOUCH_FLAG != 0 {
            until = until.max(Instant::now() + Duration::from_millis(500)).min(Instant::now() + TOUCH_WAIT);
        }
        if Instant::now() > until {
            return Err(KeyError::Timeout);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if answer.len() < len + 2 || crc16(&answer[..len + 2]) != CRC_RESIDUAL {
        return Err(KeyError::Other("the answer's CRC is wrong".into()));
    }
    answer.truncate(len);
    Ok(answer)
}

/// The answer to [`CHALLENGE`] from the YubiKey plugged in (a touch when the slot asks for one). Blocks: call it on
/// a thread of its own.
pub fn respond() -> Result<zeroize::Zeroizing<Vec<u8>>, KeyError> {
    if super::mock() {
        return exchange(&mut SoftKey::new(b"routedock mock yubikey"), CMD_HMAC_SLOT2, CHALLENGE, 20)
            .map(zeroize::Zeroizing::new);
    }
    let mut port = imp::open()?;
    exchange(&mut port, CMD_HMAC_SLOT2, CHALLENGE, 20).map(zeroize::Zeroizing::new)
}

/// [`respond`] as the text the lock's "yubikey" way takes (base64)
pub fn respond_text() -> Result<zeroize::Zeroizing<String>, KeyError> {
    respond().map(|r| zeroize::Zeroizing::new(super::b64(&r)))
}

/// whether YubiKeys can be used here at all (not whether one is plugged in)
pub fn available() -> bool {
    super::mock() || cfg!(windows)
}

/// A software YubiKey with slot 2 set to HMAC-SHA1 (variable-length challenges): the tests' and the debug mock's.
pub struct SoftKey {
    secret: Vec<u8>,
    frame: [u8; FRAME],
    out: Vec<[u8; 8]>,
}

impl SoftKey {
    pub fn new(secret: &[u8]) -> SoftKey {
        SoftKey { secret: secret.to_vec(), frame: [0; FRAME], out: Vec::new() }
    }

    fn answer(&mut self) {
        let data = &self.frame[..DATA];
        let crc = u16::from_le_bytes([self.frame[DATA + 1], self.frame[DATA + 2]]);
        if crc != !crc16(data) || self.frame[DATA] != CMD_HMAC_SLOT2 {
            return;
        }
        // (the variable-length mode: trailing copies of the last byte are padding)
        let last = data[DATA - 1];
        let len = data.iter().rposition(|&b| b != last).map_or(0, |i| i + 1);
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &self.secret);
        let mut resp = ring::hmac::sign(&key, &data[..len]).as_ref().to_vec();
        let crc = !crc16(&resp);
        resp.extend_from_slice(&crc.to_le_bytes());
        for (i, chunk) in resp.chunks(REPORT_DATA).enumerate() {
            let mut r = [0u8; 8];
            r[..chunk.len()].copy_from_slice(chunk);
            r[7] = PENDING_FLAG | i as u8;
            self.out.push(r);
        }
        // (then "all read")
        self.out.push([0, 0, 0, 0, 0, 0, 0, PENDING_FLAG]);
    }
}

impl Port for SoftKey {
    fn set(&mut self, r: &[u8; 8]) -> Result<(), KeyError> {
        if r[7] == 0x8f {
            self.out.clear();
            return Ok(());
        }
        let seq = (r[7] & SEQ_MASK) as usize;
        if seq == 0 {
            self.frame = [0; FRAME];
        }
        let at = seq * REPORT_DATA;
        self.frame[at..at + REPORT_DATA].copy_from_slice(&r[..REPORT_DATA]);
        if seq == FRAME / REPORT_DATA - 1 {
            self.answer();
        }
        Ok(())
    }

    fn get(&mut self) -> Result<[u8; 8], KeyError> {
        Ok(if self.out.is_empty() { [0; 8] } else { self.out.remove(0) })
    }
}

#[cfg(windows)]
mod imp {
    //! The YubiKey's OTP interface on Windows: the HID device with Yubico's vendor ID that is a keyboard
    //! (usage page 1, usage 6) with 8-byte feature reports. Opened without read or write access, which is all
    //! feature reports need (and all Windows allows for a keyboard).
    use super::{KeyError, Port};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
        SetupDiGetDeviceInterfaceDetailW,
    };
    use windows_sys::Win32::Devices::HumanInterfaceDevice::{
        HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid,
        HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps, PHIDP_PREPARSED_DATA,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};

    const YUBICO: u16 = 0x1050;

    pub struct HidPort(HANDLE);

    impl Drop for HidPort {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Port for HidPort {
        fn set(&mut self, report: &[u8; 8]) -> Result<(), KeyError> {
            // (report ID 0 first)
            let mut buf = [0u8; 9];
            buf[1..].copy_from_slice(report);
            if !unsafe { HidD_SetFeature(self.0, buf.as_mut_ptr().cast(), 9) } {
                return Err(KeyError::Other(format!("HidD_SetFeature: {}", std::io::Error::last_os_error())));
            }
            Ok(())
        }

        fn get(&mut self) -> Result<[u8; 8], KeyError> {
            let mut buf = [0u8; 9];
            if !unsafe { HidD_GetFeature(self.0, buf.as_mut_ptr().cast(), 9) } {
                return Err(KeyError::Other(format!("HidD_GetFeature: {}", std::io::Error::last_os_error())));
            }
            let mut r = [0u8; 8];
            r.copy_from_slice(&buf[1..]);
            Ok(r)
        }
    }

    /// whether the HID device at `h` is a YubiKey's OTP interface
    unsafe fn is_otp(h: HANDLE) -> bool {
        unsafe {
            let mut attrs: HIDD_ATTRIBUTES = std::mem::zeroed();
            attrs.Size = std::mem::size_of::<HIDD_ATTRIBUTES>() as u32;
            if !HidD_GetAttributes(h, &mut attrs) || attrs.VendorID != YUBICO {
                return false;
            }
            let mut pre: PHIDP_PREPARSED_DATA = 0;
            if !HidD_GetPreparsedData(h, &mut pre) {
                return false;
            }
            let mut caps: HIDP_CAPS = std::mem::zeroed();
            let ok = HidP_GetCaps(pre, &mut caps) >= 0;
            HidD_FreePreparsedData(pre);
            ok && caps.UsagePage == 1 && caps.Usage == 6 && caps.FeatureReportByteLength == 9
        }
    }

    pub fn open() -> Result<HidPort, KeyError> {
        unsafe {
            let mut guid = std::mem::zeroed();
            HidD_GetHidGuid(&mut guid);
            let set = SetupDiGetClassDevsW(
                &guid,
                std::ptr::null(),
                std::ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            );
            if set == INVALID_HANDLE_VALUE as isize {
                return Err(KeyError::Missing);
            }
            let mut found = None;
            let mut i = 0;
            loop {
                let mut iface: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
                iface.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
                if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &guid, i, &mut iface) == 0 {
                    break;
                }
                i += 1;
                let mut need = 0u32;
                SetupDiGetDeviceInterfaceDetailW(set, &iface, std::ptr::null_mut(), 0, &mut need, std::ptr::null_mut());
                if need == 0 {
                    continue;
                }
                // (u64s: the detail struct must be aligned)
                let mut buf = vec![0u64; (need as usize).div_ceil(8)];
                let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
                (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                if SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &iface,
                    detail,
                    need,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ) == 0
                {
                    continue;
                }
                let path = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
                let h = CreateFileW(
                    path,
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                );
                if h == INVALID_HANDLE_VALUE {
                    continue;
                }
                if is_otp(h) {
                    found = Some(HidPort(h));
                    break;
                }
                CloseHandle(h);
            }
            SetupDiDestroyDeviceInfoList(set);
            found.ok_or(KeyError::Missing)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{KeyError, Port};

    pub struct NoPort;

    impl Port for NoPort {
        fn set(&mut self, _: &[u8; 8]) -> Result<(), KeyError> {
            Err(KeyError::Unavailable)
        }
        fn get(&mut self) -> Result<[u8; 8], KeyError> {
            Err(KeyError::Unavailable)
        }
    }

    pub fn open() -> Result<NoPort, KeyError> {
        Err(KeyError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_frames() {
        // a frame's data with its complemented CRC after it checks out to the residual
        let f = frame(CMD_HMAC_SLOT2, b"abc");
        let mut with_crc = f[..DATA].to_vec();
        with_crc.extend_from_slice(&f[DATA + 1..DATA + 3]);
        assert_eq!(crc16(&with_crc), CRC_RESIDUAL);
        assert_eq!(&padded(b"ab\0")[..4], b"ab\0\x01", "padding unlike the last byte");
    }

    #[test]
    fn challenge_response_with_a_software_key() {
        let mut key = SoftKey::new(b"secret of the key");
        let answer = exchange(&mut key, CMD_HMAC_SLOT2, CHALLENGE, 20).unwrap();
        let expect = ring::hmac::sign(
            &ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, b"secret of the key"),
            CHALLENGE,
        );
        assert_eq!(answer, expect.as_ref());
        // the same every time; another key answers otherwise
        assert_eq!(exchange(&mut key, CMD_HMAC_SLOT2, CHALLENGE, 20).unwrap(), answer);
        let mut other = SoftKey::new(b"another key");
        assert_ne!(exchange(&mut other, CMD_HMAC_SLOT2, CHALLENGE, 20).unwrap(), answer);
        // a slot not set up answers nothing
        assert_eq!(exchange(&mut key, 0x30, CHALLENGE, 20), Err(KeyError::Missing));
    }
}
