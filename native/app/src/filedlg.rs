//! Windows' own open / save / folder dialogs (Python `QFileDialog.getOpenFileName / getSaveFileName`). They block
//! the thread they run on, so the window runs them on a thread of their own with itself as the owner.

/// Qt's filter text ("Certificates (*.crt *.pem);;All files (*)") as Windows wants it: (label, patterns) pairs
pub fn filter_pairs(qt: &str) -> Vec<(String, String)> {
    qt.split(";;")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|part| {
            let patterns =
                part.rfind('(').and_then(|a| part[a + 1..].find(')').map(|b| &part[a + 1..a + 1 + b])).unwrap_or("*");
            let patterns: Vec<&str> = patterns.split_whitespace().map(|p| if p == "*" { "*.*" } else { p }).collect();
            (part.to_string(), patterns.join(";"))
        })
        .collect()
}

/// What a dialog asks for
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open,
    Save,
    Folder,
}

/// Windows' common item dialog (IFileOpenDialog / IFileSaveDialog), called through its COM table: windows-sys has
/// no COM wrappers. `folder`: where it opens (None = where Windows remembers).
#[cfg(windows)]
fn run(
    owner: usize,
    title: &str,
    filter: &str,
    name: &str,
    kind: Kind,
    folder: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    use std::ffi::c_void;
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::SHCreateItemFromParsingName;
    use windows_sys::core::GUID;

    type Raw = *mut *const usize;
    // the n-th function of a COM object's table
    unsafe fn slot<F: Copy>(obj: Raw, n: usize) -> F {
        unsafe { std::mem::transmute_copy(&*(*obj).add(n)) }
    }
    unsafe fn release(obj: Raw) {
        if !obj.is_null() {
            unsafe { slot::<unsafe extern "system" fn(Raw) -> u32>(obj, 2)(obj) };
        }
    }
    #[repr(C)]
    struct Spec {
        name: *const u16,
        spec: *const u16,
    }
    const OPEN: GUID = GUID::from_u128(0xdc1c5a9c_e88a_4dde_a5a1_60f82a20aef7);
    const SAVE: GUID = GUID::from_u128(0xc0b4e2f3_ba21_4773_8dba_335ec946eb8b);
    const IID_OPEN: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
    const IID_SAVE: GUID = GUID::from_u128(0x84bccd23_5fde_4cdb_aea4_af64b83d78ab);
    const IID_ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);
    const FOS_OVERWRITEPROMPT: u32 = 0x2;
    const FOS_NOCHANGEDIR: u32 = 0x8;
    const FOS_PICKFOLDERS: u32 = 0x20;
    const FOS_FORCEFILESYSTEM: u32 = 0x40;
    const FOS_PATHMUSTEXIST: u32 = 0x800;
    const FOS_FILEMUSTEXIST: u32 = 0x1000;
    const SIGDN_FILESYSPATH: i32 = 0x80058000u32 as i32;
    // IFileDialog's table: IUnknown (0-2), Show 3, SetFileTypes 4, SetFileTypeIndex 5, SetOptions 9, GetOptions 10,
    // SetFolder 12, SetFileName 15, SetTitle 17, GetResult 20, SetDefaultExtension 22. IShellItem: GetDisplayName 5
    type SetU32 = unsafe extern "system" fn(Raw, u32) -> i32;
    type SetText = unsafe extern "system" fn(Raw, *const u16) -> i32;

    let wide = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let pairs: Vec<(Vec<u16>, Vec<u16>)> = filter_pairs(filter).iter().map(|(n, s)| (wide(n), wide(s))).collect();
    let specs: Vec<Spec> = pairs.iter().map(|(n, s)| Spec { name: n.as_ptr(), spec: s.as_ptr() }).collect();
    let title = wide(title);
    let file_name = wide(name);
    let ext = wide(std::path::Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or(""));
    unsafe {
        let init = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        let (clsid, iid) = if kind == Kind::Save { (&SAVE, &IID_SAVE) } else { (&OPEN, &IID_OPEN) };
        let mut dlg: Raw = std::ptr::null_mut();
        let mut out = None;
        if CoCreateInstance(clsid, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, iid, &mut dlg as *mut Raw as _) >= 0
            && !dlg.is_null()
        {
            let mut opts = 0u32;
            slot::<unsafe extern "system" fn(Raw, *mut u32) -> i32>(dlg, 10)(dlg, &mut opts);
            opts |= FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_PATHMUSTEXIST;
            opts |= match kind {
                Kind::Open => FOS_FILEMUSTEXIST,
                Kind::Save => FOS_OVERWRITEPROMPT,
                Kind::Folder => FOS_PICKFOLDERS,
            };
            slot::<SetU32>(dlg, 9)(dlg, opts);
            if kind != Kind::Folder && !specs.is_empty() {
                slot::<unsafe extern "system" fn(Raw, u32, *const Spec) -> i32>(dlg, 4)(
                    dlg,
                    specs.len() as u32,
                    specs.as_ptr(),
                );
                slot::<SetU32>(dlg, 5)(dlg, 1);
            }
            if !name.is_empty() {
                slot::<SetText>(dlg, 15)(dlg, file_name.as_ptr());
            }
            if kind == Kind::Save && ext.len() > 1 {
                slot::<SetText>(dlg, 22)(dlg, ext.as_ptr());
            }
            slot::<SetText>(dlg, 17)(dlg, title.as_ptr());
            if let Some(dir) = folder {
                let _ = std::fs::create_dir_all(dir);
                let path = wide(&dir.to_string_lossy());
                let mut item: Raw = std::ptr::null_mut();
                if SHCreateItemFromParsingName(
                    path.as_ptr(),
                    std::ptr::null_mut(),
                    &IID_ITEM,
                    &mut item as *mut Raw as _,
                ) >= 0
                {
                    // SetFolder: always there (SetDefaultFolder loses to the folder used last)
                    slot::<unsafe extern "system" fn(Raw, Raw) -> i32>(dlg, 12)(dlg, item);
                    release(item);
                }
            }
            if slot::<unsafe extern "system" fn(Raw, usize) -> i32>(dlg, 3)(dlg, owner) >= 0 {
                let mut item: Raw = std::ptr::null_mut();
                if slot::<unsafe extern "system" fn(Raw, *mut Raw) -> i32>(dlg, 20)(dlg, &mut item) >= 0
                    && !item.is_null()
                {
                    let mut text: *mut u16 = std::ptr::null_mut();
                    if slot::<unsafe extern "system" fn(Raw, i32, *mut *mut u16) -> i32>(item, 5)(
                        item,
                        SIGDN_FILESYSPATH,
                        &mut text,
                    ) >= 0
                        && !text.is_null()
                    {
                        let len = (0..).take_while(|i| *text.add(*i) != 0).count();
                        out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(text, len)).into());
                        CoTaskMemFree(text as *const c_void);
                    }
                    release(item);
                }
            }
            release(dlg);
        }
        if init >= 0 {
            CoUninitialize();
        }
        out
    }
}

#[cfg(not(windows))]
fn run(
    _owner: usize,
    _title: &str,
    _filter: &str,
    _name: &str,
    _kind: Kind,
    _folder: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    None
}

/// "Open": the chosen file, or None when cancelled. `owner` = the window's HWND (0 = none).
pub fn open(owner: usize, title: &str, filter: &str) -> Option<std::path::PathBuf> {
    run(owner, title, filter, "", Kind::Open, None)
}

/// "Open", starting in `folder`
pub fn open_in(owner: usize, title: &str, filter: &str, folder: &std::path::Path) -> Option<std::path::PathBuf> {
    run(owner, title, filter, "", Kind::Open, Some(folder))
}

/// "Save as", starting with the suggested file name; asks before replacing a file.
pub fn save(owner: usize, title: &str, filter: &str, name: &str) -> Option<std::path::PathBuf> {
    run(owner, title, filter, name, Kind::Save, None)
}

/// "Save as", starting in `folder`
pub fn save_in(
    owner: usize,
    title: &str,
    filter: &str,
    name: &str,
    folder: &std::path::Path,
) -> Option<std::path::PathBuf> {
    run(owner, title, filter, name, Kind::Save, Some(folder))
}

/// A folder, starting in `folder` (None when cancelled, and on macOS / Linux, where the path is typed)
pub fn pick_folder(owner: usize, title: &str, folder: &std::path::Path) -> Option<std::path::PathBuf> {
    run(owner, title, "", "", Kind::Folder, Some(folder))
}

#[cfg(test)]
mod tests {
    #[test]
    fn filter() {
        let p = super::filter_pairs("Certificates (*.crt *.pem);;All files (*)");
        assert_eq!(
            p,
            vec![
                ("Certificates (*.crt *.pem)".to_string(), "*.crt;*.pem".to_string()),
                ("All files (*)".to_string(), "*.*".to_string())
            ]
        );
    }
}
