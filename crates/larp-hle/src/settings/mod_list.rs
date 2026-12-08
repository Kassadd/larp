//! Mod discovery, startup load results and the saved decisions for the next run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod view;
use super::menu::{CONFIRM, DOWN, UP};

pub(super) struct Screen {
    cursor: usize,
    language: &'static str,
    note: Option<String>,
    rescan_at: Instant,
}

impl Screen {
    pub fn open() -> Self {
        let mut cursor = 0;
        refresh(&mut cursor);
        let language = super::language::title_language().unwrap_or("en");
        tracing::info!(language, "Mods screen follows title language");
        Self { cursor, language, note: None, rescan_at: Instant::now() + Duration::from_secs(10) }
    }

    pub(super) fn defer_rescan(&mut self) {
        self.rescan_at = Instant::now() + Duration::from_secs(10);
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        if now < self.rescan_at { return false; }
        let changed = refresh(&mut self.cursor);
        self.defer_rescan();
        changed
    }

    pub fn act(&mut self, act: u32) {
        let mut catalog = CATALOG.lock().unwrap_or_else(|e| e.into_inner());
        let count = catalog.entries.len();
        if count == 0 { return; }
        if act & UP != 0 {
            self.cursor = (self.cursor + count - 1) % count;
        } else if act & DOWN != 0 {
            self.cursor = (self.cursor + 1) % count;
        } else if act & CONFIRM != 0 && !catalog.blocked && catalog.error.is_none()
            && catalog.entries.get(self.cursor).is_some_and(|entry| entry.available && !entry.managed)
        {
            self.note = catalog.toggle(self.cursor).err().map(|error| {
                let text = larp_core::i18n::text_for(self.language, "mods.save_error");
                format!("{text}: {error}")
            });
        }
    }

    pub fn show(&self, pad: bool) {
        view::show(self, pad);
    }
}

pub type Discovery = (Vec<(PathBuf, bool)>, Vec<(PathBuf, bool, bool)>);

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub path: PathBuf,
    pub shown_path: String,
    pub status: &'static str,
    pub available: bool,
    pub managed: bool,
}

#[derive(Default)]
pub(super) struct Catalog {
    pub entries: Vec<Entry>,
    pub searched: Vec<(String, bool, bool)>,
    pub blocked: bool,
    pub error: Option<String>,
    file: Option<PathBuf>,
    disabled: BTreeSet<String>,
    discover: Option<fn() -> Discovery>,
    startup: BTreeMap<PathBuf, &'static str>,
}

pub(super) static CATALOG: Mutex<Catalog> = Mutex::new(Catalog {
    entries: Vec::new(), searched: Vec::new(), blocked: false, error: None, file: None, disabled: BTreeSet::new(),
    discover: None, startup: BTreeMap::new(),
});

fn key(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase()
}

fn parse(text: &str) -> BTreeSet<String> {
    text.lines().filter(|line| !line.is_empty()).map(str::to_ascii_lowercase).collect()
}

impl Catalog {
    fn update(&mut self, (files, searched): Discovery, cursor: &mut usize) -> bool {
        let available: BTreeSet<_> = files.iter().map(|(path, _)| path).collect();
        let mut entries: Vec<Entry> = files.iter().map(|(path, managed)| {
            let status = self.startup.get(path).copied().unwrap_or("mods.not_loaded");
            Entry { shown_path: shown_path(path), path: path.clone(), status, available: true, managed: *managed }
        }).collect();
        entries.extend(self.entries.iter().filter(|entry| !available.contains(&entry.path)).map(|entry| {
            Entry { available: false, ..entry.clone() }
        }));
        let searched = searched.into_iter().map(|(path, explicit, readable)| (shown_path(&path), explicit, readable)).collect();
        if self.entries == entries && self.searched == searched { return false; }
        *cursor = self.entries.get(*cursor)
            .and_then(|selected| entries.iter().position(|entry| entry.path == selected.path))
            .unwrap_or_else(|| (*cursor).min(entries.len().saturating_sub(1)));
        self.entries = entries;
        self.searched = searched;
        true
    }

    pub fn enabled(&self, path: &Path) -> bool {
        !self.disabled.contains(&key(path))
    }

    pub fn toggle(&mut self, at: usize) -> std::io::Result<()> {
        let Some(entry) = self.entries.get(at).filter(|entry| entry.available && !entry.managed) else { return Ok(()) };
        let file = self.file.as_ref().ok_or_else(|| std::io::Error::other("no settings directory"))?;
        let name = key(&entry.path);
        let mut next = self.disabled.clone();
        if !next.remove(&name) {
            next.insert(name);
        }
        std::fs::create_dir_all(file.parent().unwrap())?;
        super::save(file, &next.iter().map(|name| format!("{name}\n")).collect::<String>())?;
        self.disabled = next;
        Ok(())
    }
}

#[cfg(windows)]
fn linux_path(path: &Path) -> Option<String> {
    use std::ffi::{CStr, c_char};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapFree};

    const NTDLL: &[u16] = &[110, 116, 100, 108, 108, 0];
    const KERNEL32: &[u16] = &[107, 101, 114, 110, 101, 108, 51, 50, 0];
    type HostVersion = unsafe extern "C" fn(*mut *const c_char, *mut *const c_char);
    type UnixName = unsafe extern "C" fn(*const u16) -> *mut c_char;
    // SAFETY: the optional Wine exports have these ABIs. The returned Unix name is
    // NUL-terminated and Wine allocates it on the process heap.
    unsafe {
        let ntdll = GetModuleHandleW(NTDLL.as_ptr());
        if ntdll.is_null() { return None; }
        let host_version: HostVersion = std::mem::transmute(GetProcAddress(ntdll, c"wine_get_host_version".as_ptr().cast())?);
        let (mut system, mut release) = (std::ptr::null(), std::ptr::null());
        host_version(&mut system, &mut release);
        if system.is_null() || CStr::from_ptr(system).to_bytes() != b"Linux" { return None; }
        let kernel32 = GetModuleHandleW(KERNEL32.as_ptr());
        if kernel32.is_null() { return None; }
        let unix_name: UnixName = std::mem::transmute(GetProcAddress(kernel32, c"wine_get_unix_file_name".as_ptr().cast())?);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let name = unix_name(wide.as_ptr());
        if name.is_null() { return None; }
        let result = CStr::from_ptr(name).to_string_lossy().into_owned();
        HeapFree(GetProcessHeap(), 0, name.cast());
        result.starts_with('/').then_some(result)
    }
}

fn shown_path(path: &Path) -> String {
    #[cfg(windows)]
    if let Some(path) = linux_path(path) {
        return path;
    }
    path.display().to_string()
}

fn refresh(cursor: &mut usize) -> bool {
    let discover = CATALOG.lock().unwrap_or_else(|e| e.into_inner()).discover;
    let Some(discover) = discover else { return false };
    let found = discover();
    CATALOG.lock().unwrap_or_else(|e| e.into_inner()).update(found, cursor)
}

// Only startup gets the DLL loader. Refresh stores and calls discovery alone.
pub fn start(
    discover: fn() -> Discovery,
    found: Discovery,
    blocked: bool,
    load: impl FnOnce(&dyn Fn(&Path) -> bool, &mut dyn FnMut(&Path, &'static str)),
) {
    let mut catalog = Catalog { blocked, discover: Some(discover), ..Catalog::default() };
    match larp_core::Config::load().and_then(|cfg| {
        let file = cfg.data_dir.join("disabled-mods.txt");
        larp_core::policy::ensure_outside_repo(&file)?;
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        Ok((file, text))
    }) {
        Ok((file, text)) => {
            catalog.file = Some(file);
            catalog.disabled = parse(&text);
        }
        Err(error) => {
            tracing::warn!(%error, "cannot read mod selection; skipping mod loading");
            catalog.error = Some(error.to_string());
        }
    }
    if !blocked && catalog.error.is_none() {
        let disabled = &catalog.disabled;
        let startup = &mut catalog.startup;
        load(&|path| !disabled.contains(&key(path)), &mut |path, status| {
            startup.insert(path.to_owned(), status);
        });
        for (path, managed) in &found.0 {
            if !managed && !catalog.enabled(path) {
                tracing::info!(path = %path.display(), "mod disabled by saved selection");
                catalog.startup.insert(path.clone(), "mods.disabled");
            }
        }
    }
    catalog.update(found, &mut 0);
    *CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = catalog;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_tracks_new_and_missing_paths_without_reusing_load_status_by_name() {
        let original = PathBuf::from("default/old.dll");
        let new = PathBuf::from("shared/old.dll");
        let kept = PathBuf::from("default/kept.asi");
        let mut catalog = Catalog::default();
        catalog.startup.insert(original.clone(), "mods.loaded");
        catalog.startup.insert(kept.clone(), "mods.loaded");
        let mut cursor = 0;
        catalog.update((vec![(original.clone(), false), (kept.clone(), false)], vec![]), &mut cursor);
        cursor = 1;
        assert!(catalog.update((vec![(kept.clone(), false), (new.clone(), true)], vec![]), &mut cursor));
        assert_eq!(cursor, 0);
        assert_eq!(catalog.entries[0].path, kept);
        assert_eq!(catalog.entries[0].status, "mods.loaded");
        assert_eq!(catalog.entries[1].status, "mods.not_loaded");
        assert!(catalog.entries[1].managed && catalog.enabled(&new));
        assert_eq!(catalog.entries[2].path, original);
        assert!(!catalog.entries[2].available);
        assert_eq!(catalog.entries[2].status, "mods.loaded");
        catalog.toggle(2).unwrap();
        assert!(catalog.enabled(&original));
        assert!(!catalog.update((vec![(kept.clone(), false), (new.clone(), true)], vec![]), &mut cursor));
        assert!(catalog.update((vec![(original, false), (kept, false)], vec![]), &mut cursor));
        assert!(catalog.entries[0].available);
        assert_eq!(catalog.entries[0].status, "mods.loaded");
        assert_eq!(catalog.entries[2].path, new);
        assert!(!catalog.entries[2].available);
    }

    #[test]
    fn toggle_persists_and_can_be_undone() {
        let dir = std::env::temp_dir().join(format!("larp-mod-list-{}", std::process::id()));
        let file = dir.join("disabled-mods.txt");
        let path = PathBuf::from("Example.DLL");
        let mut catalog = Catalog {
            file: Some(file.clone()),
            entries: vec![Entry { path: path.clone(), shown_path: shown_path(&path), status: "mods.loaded", available: true, managed: false }],
            ..Catalog::default()
        };
        catalog.toggle(0).unwrap();
        assert!(!catalog.enabled(&path));
        assert_eq!(catalog.entries[0].status, "mods.loaded");
        assert_eq!(parse(&std::fs::read_to_string(&file).unwrap()), parse("example.dll\n"));
        catalog.toggle(0).unwrap();
        assert!(catalog.enabled(&path));
        assert!(std::fs::read_to_string(file).unwrap().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn displayed_path_is_native_to_the_host() {
        let cwd = std::env::current_dir().unwrap();
        let shown = shown_path(&cwd);
        if let Ok(expected) = std::env::var("LARP_TEST_HOST_CWD") {
            assert_eq!(shown, expected);
        } else if !shown.starts_with('/') {
            assert_eq!(shown, cwd.display().to_string());
        }
    }

    #[test]
    fn disabled_names_ignore_ascii_case_but_keep_extensions() {
        let catalog = Catalog { disabled: parse("Example.DLL\r\n\nother.asi\n"), ..Catalog::default() };
        assert!(!catalog.enabled(Path::new("mods/example.dll")));
        assert!(catalog.enabled(Path::new("mods/example.asi")));
    }
}
