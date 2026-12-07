//! Adds a native pause menu entry which opens LARP settings.

mod resources;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use larp_loader::{
    LoadedImage,
    callhook::{self, Regs},
    detour,
};

// Series 1.0.2.1: StateDispatchScriptEvent::Enter, slot 8.
// The same binding is used by ReVIctory's GPL-3.0-or-later exit_game module.
const EVENT_SLOT: u32 = 0x062f_1010;
const ENTER_RVA: u32 = 0x027d_d320;
const EVENT_HASH_OFFSET: usize = 0x20;
const OPEN_LARP_SETTINGS: u32 = 0xb7feaa4a;

type Enter = unsafe extern "system" fn(*mut u8);

static ORIGINAL: OnceLock<Enter> = OnceLock::new();
const LABEL_KEY: u32 = 0x53860577;
// The stock pause row's PM_INDX_SET text key, resolved by the game's language.
const SETTINGS_LABEL_KEY: u32 = 0x2226fb22;
static LABELS: Mutex<Vec<std::ffi::CString>> = Mutex::new(Vec::new());
type LookupText = unsafe extern "system" fn(*mut u8, u32, u32) -> *const std::ffi::c_char;
static ORIGINAL_LOOKUP: AtomicUsize = AtomicUsize::new(0);
type ReadStream = unsafe extern "system" fn(*mut u64, *mut u8, u32) -> u32;
static READ_STREAM: OnceLock<ReadStream> = OnceLock::new();
static STREAMS: Mutex<Vec<Box<[u64; 6]>>> = Mutex::new(Vec::new());
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Installs the action receiver before the title executes.
///
/// # Safety
///
/// The image must be the mapped, relocated Series 1.0.2.1 build. No title
/// thread may use the dispatch slot until this returns.
pub unsafe fn install(image: &LoadedImage) -> Result<(), &'static str> {
    let entry = image
        .code_address(ENTER_RVA)
        .map_err(|_| "invalid event entry")?;
    // SAFETY: the title is not running and the slot address is image-checked.
    if unsafe { image.read_pointer(EVENT_SLOT) }.ok() != Some(entry) {
        return Err("unexpected pause event dispatch slot");
    }
    let prologue = [
        0x56, 0x57, 0x48, 0x83, 0xec, 0x38, 0x48, 0x8d, 0x7c, 0x24, 0x20,
    ];
    // SAFETY: the caller identified the image, and the entry is validated.
    if unsafe { std::slice::from_raw_parts(entry as *const u8, prologue.len()) } != prologue {
        return Err("unexpected pause event dispatcher");
    }
    // SAFETY: we checked the entry against the known dispatcher's address and code.
    let original = unsafe { std::mem::transmute::<usize, Enter>(entry) };
    ORIGINAL
        .set(original)
        .map_err(|_| "pause receiver already installed")?;
    let read = image
        .code_address(0x051d_2260)
        .map_err(|_| "invalid RBF stream reader")?;
    // SAFETY: this is the stream's read function on the identified build.
    let read = unsafe { std::mem::transmute::<usize, ReadStream>(read) };
    READ_STREAM
        .set(read)
        .map_err(|_| "pause resource reader already configured")?;
    // SAFETY: the slot is checked and the title is not running.
    unsafe { image.write_pointer(EVENT_SLOT, entered as *const () as usize) }
        .map_err(|_| "failed to install pause event receiver")?;
    let destructor = image
        .code_address(0x0164_2120)
        .map_err(|_| "invalid RBF reader destructor")?;
    // SAFETY: the title is stopped and the entry's whole instructions are checked.
    unsafe {
        callhook::hook_entry(
            destructor,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
            release_rbf_stream,
        )
    }
    .map_err(|_| "failed to hook RBF reader destructor")?;
    let text = image
        .code_address(0x0375_d280)
        .map_err(|_| "invalid UI text resolver")?;
    // SAFETY: the title is stopped and the original instructions and ABI are known.
    unsafe {
        detour(
            text,
            &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40],
            &[],
            lookup_text as *const () as usize,
            &ORIGINAL_LOOKUP,
        )
    }
    .map_err(|_| "failed to install pause label resolver")?;
    // SAFETY: both verified calls construct the RBF reader before reading
    // its input stream, and the title is still stopped.
    for rva in [0x0406_5888, 0x016b_31e8] {
        let site = image
            .code_address(rva)
            .map_err(|_| "invalid RBF constructor call")?;
        let constructor = image
            .code_address(0x016b_3200)
            .map_err(|_| "invalid RBF constructor")?;
        unsafe { callhook::redirect_call(site, constructor, observe_rbf_stream) }
            .map_err(|_| "failed to trace RBF input stream")?;
    }
    ACTIVE.store(true, Ordering::Release);
    Ok(())
}

unsafe extern "C" fn observe_rbf_stream(regs: *mut Regs) {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: the verified calls pass a live stream as argument two.
    let stream = unsafe { (*regs).rdx as *const [u64; 6] };
    if stream.is_null() {
        return;
    }
    // SAFETY: this prefix of the stream includes the pointer, file offset,
    // buffer cursor, filled length and capacity used by the title reader.
    let fields = unsafe { stream.read_unaligned() };
    let buffer = fields[2] as *const u8;
    let position = fields[4] as u32;
    let size = (fields[4] >> 32) as usize;
    let capacity = fields[5] as u32 as usize;
    if buffer.is_null()
        || fields[3] != 0
        || position != 4
        || size < resources::PREFIX_LEN
        || !(size..=65_536).contains(&capacity)
    {
        return;
    }
    // SAFETY: the title's buffer reports `size` initialized bytes.
    let first = unsafe { std::slice::from_raw_parts(buffer, size) };
    if !first.starts_with(b"RBF0") {
        return;
    }
    let prefix = blake3::hash(&first[..resources::PREFIX_LEN]);
    let Some(resource) = resources::RESOURCES.iter().find(|r| r.matches(prefix)) else {
        return;
    };
    let patched = if let Some(patched) = resource.patched.get() {
        patched
    } else {
        let Some(read) = READ_STREAM.get() else {
            return;
        };
        // Read through a copy of the position and a separate refill buffer.
        // The title passes the stream's explicit byte offset to its backing reader.
        let mut staging = vec![0u8; capacity];
        staging[..size].copy_from_slice(first);
        let mut reader = fields;
        reader[2] = staging.as_mut_ptr() as u64;
        let mut original = vec![0u8; resource.size];
        // SAFETY: the copied stream refers to the same live backing reader,
        // uses our refill buffer and writes within `original`.
        let read_count = unsafe {
            read(
                reader.as_mut_ptr(),
                original.as_mut_ptr().add(position as usize),
                (original.len() - position as usize) as u32,
            )
        };
        if read_count as usize != original.len() - position as usize {
            tracing::warn!("pause menu: incomplete RBF resource read");
            return;
        }
        original[..position as usize].copy_from_slice(b"RBF0");
        let Some(patched) = resource.patch(&original) else {
            tracing::warn!("pause menu: RBF resource failed its content check");
            return;
        };
        tracing::info!(
            bytes = patched.len(),
            "pause menu: patched native RBF resource"
        );
        resource.patched.get_or_init(|| patched)
    };
    let mut shadow = Box::new(fields);
    shadow[2] = patched.as_ptr() as u64;
    shadow[4] = ((patched.len() as u64) << 32) | u64::from(position);
    // SAFETY: the constructor stores argument two as its input stream.
    unsafe { (*regs).rdx = shadow.as_ptr() as u64 };
    STREAMS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(shadow);
}

unsafe extern "C" fn release_rbf_stream(regs: *mut Regs) {
    // SAFETY: the destructor takes a live reader with its stream at offset 8.
    let stream = unsafe { ((*regs).rcx as *const u64).add(1).read_unaligned() };
    let mut streams = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(index) = streams
        .iter()
        .position(|shadow| shadow.as_ptr() as u64 == stream)
    {
        streams.swap_remove(index);
    }
}

unsafe extern "system" fn lookup_text(
    cache: *mut u8,
    key: u32,
    policy: u32,
) -> *const std::ffi::c_char {
    // SAFETY: the detour publishes the original trampoline before it patches
    // the entry, and the trampoline has the title's text lookup ABI.
    let original = unsafe {
        std::mem::transmute::<usize, LookupText>(ORIGINAL_LOOKUP.load(Ordering::Acquire))
    };
    // SAFETY: the replacement receives the original three arguments. The
    // stock settings key is valid in the same pause-menu text catalog.
    let stock = unsafe {
        original(
            cache,
            if key == LABEL_KEY {
                SETTINGS_LABEL_KEY
            } else {
                key
            },
            policy,
        )
    };
    if key != LABEL_KEY {
        return stock;
    }
    if stock.is_null() {
        return c"LARP Settings".as_ptr();
    }
    // SAFETY: a successful title lookup returns a NUL-terminated string.
    let stock = unsafe { std::ffi::CStr::from_ptr(stock) }.to_bytes();
    localized_label(stock)
}

fn localized_label(stock: &[u8]) -> *const std::ffi::c_char {
    match stock {
        b"" | b"Settings" => c"LARP Settings".as_ptr(),
        b"Ajustes" => c"Ajustes de LARP".as_ptr(),
        localized => {
            let suffix = b" (LARP)";
            let mut labels = LABELS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(label) = labels
                .iter()
                .find(|label| label.as_bytes().strip_suffix(suffix) == Some(localized))
            {
                return label.as_ptr();
            }
            // CString owns a separate allocation. Its bytes stay live for the
            // title even when it retains a pointer across language changes.
            let mut label = localized.to_vec();
            label.extend_from_slice(suffix);
            let Ok(label) = std::ffi::CString::new(label) else {
                return c"LARP Settings".as_ptr();
            };
            let ptr = label.as_ptr();
            labels.push(label);
            ptr
        }
    }
}

unsafe extern "system" fn entered(state: *mut u8) {
    // SAFETY: slot 8 is called with the title's live script event state.
    let event = unsafe { state.add(EVENT_HASH_OFFSET).cast::<u32>().read_unaligned() };
    if ACTIVE.load(Ordering::Acquire) && event == OPEN_LARP_SETTINGS {
        tracing::info!("pause menu: opening LARP settings");
        super::menu::request_open();
    } else if let Some(original) = ORIGINAL.get() {
        // SAFETY: this is the original entry and the title's own argument.
        unsafe { original(state) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn pause_label_follows_the_titles_translation() {
        for (stock, expected) in [
            (c"Settings", c"LARP Settings"),
            (c"Ajustes", c"Ajustes de LARP"),
            (c"Paramètres", c"Paramètres (LARP)"),
            (c"設定", c"設定 (LARP)"),
        ] {
            let label = localized_label(stock.to_bytes());
            assert_eq!(unsafe { CStr::from_ptr(label) }, expected);
            assert_eq!(localized_label(stock.to_bytes()), label);
        }
    }
}
