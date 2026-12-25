//! Typst 0.15 `World` implementation supporting:
//! - in-memory source overlays (for live unsaved edits)
//! - optional external VFS callback (for compiling directly from `repodrive-vfsd` or virtual trees)
//! - local filesystem fallback + standard Typst package paths

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use typst::diag::{FileError, FileResult, PackageError};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_kit::fonts::FontStore;

/// Optional C ABI callback allowing callers (e.g. D wrapping `repodrive-vfsd`)
/// to supply file bytes for any project-relative path without touching disk.
///
/// Returning `0` signals success with `*out_ptr`/`*out_len` filled; the callback
/// caller allocates with `malloc` or provides a free function (if `vfs_free_cb` is set).
/// Returning non-zero falls through to disk (or NotFound if no root_dir).
pub type VfsReadCb = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        rel_path: *const c_char,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32,
>;

pub type VfsFreeCb = Option<unsafe extern "C" fn(user_data: *mut c_void, ptr: *mut u8, len: usize)>;

#[derive(Clone, Copy)]
pub struct VfsHook {
    pub read_cb: VfsReadCb,
    pub free_cb: VfsFreeCb,
    pub user_data: usize,
}

unsafe impl Send for VfsHook {}
unsafe impl Sync for VfsHook {}

impl VfsHook {
    pub fn read(&self, rel_path: &str) -> Option<Vec<u8>> {
        let cb = self.read_cb?;
        let c_rel = CString::new(rel_path).ok()?;
        let mut out_ptr: *mut u8 = std::ptr::null_mut();
        let mut out_len: usize = 0;
        let rc = unsafe {
            cb(
                self.user_data as *mut c_void,
                c_rel.as_ptr(),
                &mut out_ptr,
                &mut out_len,
            )
        };
        if rc != 0 || out_ptr.is_null() {
            return None;
        }
        let slice = unsafe { std::slice::from_raw_parts(out_ptr, out_len) };
        let owned = slice.to_vec();
        if let Some(free) = self.free_cb {
            unsafe { free(self.user_data as *mut c_void, out_ptr, out_len) };
        }
        Some(owned)
    }

    pub fn is_present(&self) -> bool {
        self.read_cb.is_some()
    }
}

pub fn shared_fonts() -> Arc<FontStore> {
    static STORE: OnceLock<Arc<FontStore>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            let mut store = FontStore::new();
            store.extend(typst_kit::fonts::system());
            store.extend(typst_kit::fonts::embedded());
            Arc::new(store)
        })
        .clone()
}

pub fn normalize_rel(p: &str) -> String {
    p.replace('\\', "/").trim_start_matches('/').to_string()
}

pub fn make_file_id(rel_path: &str) -> Result<FileId, String> {
    let norm = normalize_rel(rel_path);
    let vp = VirtualPath::new(&norm).map_err(|e| format!("invalid virtual path '{norm}': {e}"))?;
    Ok(RootedPath::new(VirtualRoot::Project, vp).intern())
}

pub struct Entry {
    pub rel_path: String,
    pub bytes: Bytes,
    pub source: Option<Source>,
}

pub struct BridgeWorld {
    pub root_dir: Option<PathBuf>,
    pub main_id: FileId,
    pub main_rel: String,
    library: LazyHash<Library>,
    fonts: Arc<FontStore>,
    overlays: Arc<HashMap<String, String>>,
    vfs: Option<VfsHook>,
    files: Mutex<HashMap<FileId, FileResult<Entry>>>,
    today: (i32, u8, u8),
}

impl BridgeWorld {
    pub fn new(
        root_dir: Option<PathBuf>,
        main_rel: &str,
        overlays: Arc<HashMap<String, String>>,
        vfs: Option<VfsHook>,
        fonts: Arc<FontStore>,
    ) -> Result<Self, String> {
        let norm_main = normalize_rel(main_rel);
        let main_id = make_file_id(&norm_main)?;
        let today = current_utc_ymd();
        Ok(Self {
            root_dir,
            main_id,
            main_rel: norm_main,
            library: LazyHash::new(Library::default()),
            fonts,
            overlays,
            vfs,
            files: Mutex::new(HashMap::new()),
            today,
        })
    }

    pub fn file_rel_path(&self, id: FileId) -> String {
        match id.root() {
            VirtualRoot::Project => normalize_rel(id.vpath().get_with_slash()),
            VirtualRoot::Package(spec) => {
                format!("{}{}", spec, id.vpath().get_with_slash())
            }
        }
    }

    pub fn read_text(&self, id: FileId) -> Option<String> {
        self.source(id).ok().map(|s| s.text().to_string())
    }

    pub fn read_rel_text(&self, rel_path: &str) -> Option<String> {
        let id = make_file_id(rel_path).ok()?;
        self.read_text(id)
    }

    fn load_bytes(&self, id: FileId) -> FileResult<(String, Bytes)> {
        match id.root() {
            VirtualRoot::Project => {
                let rel = normalize_rel(id.vpath().get_with_slash());
                if let Some(ov) = self.overlays.get(&rel) {
                    return Ok((rel, Bytes::from_string(ov.clone())));
                }
                if let Some(vfs) = self.vfs {
                    if let Some(data) = vfs.read(&rel) {
                        return Ok((rel, Bytes::new(data)));
                    }
                }
                if let Some(root) = &self.root_dir {
                    let full = id.vpath().realize(root).map_err(FileError::from)?;
                    let meta = std::fs::metadata(&full).map_err(|e| FileError::from_io(e, &full))?;
                    if meta.is_dir() {
                        return Err(FileError::IsDirectory);
                    }
                    let data = std::fs::read(&full).map_err(|e| FileError::from_io(e, &full))?;
                    return Ok((rel, Bytes::new(data)));
                }
                Err(FileError::NotFound(PathBuf::from(rel)))
            }
            VirtualRoot::Package(spec) => {
                let sub = format!("{}/{}/{}", spec.namespace, spec.name, spec.version);
                let mut found: Option<PathBuf> = None;
                for (env_var, is_cache) in [
                    ("TYPST_PACKAGE_PATH", false),
                    ("TYPST_PACKAGE_CACHE_PATH", true),
                ] {
                    if let Some(base) = std::env::var_os(env_var)
                        .filter(|v| !v.is_empty())
                        .map(PathBuf::from)
                        .or_else(|| default_typst_pkg_dir(is_cache))
                    {
                        let candidate = base.join(&sub);
                        if candidate.is_dir() {
                            found = Some(candidate);
                            break;
                        }
                    }
                }
                let pkg_dir = found.ok_or_else(|| {
                    FileError::Package(PackageError::NotFound(spec.clone()))
                })?;
                let full = id.vpath().realize(&pkg_dir).map_err(FileError::from)?;
                let data = std::fs::read(&full).map_err(|e| FileError::from_io(e, &full))?;
                Ok((format!("{spec}{}", id.vpath().get_with_slash()), Bytes::new(data)))
            }
        }
    }

    fn with_entry<T>(&self, id: FileId, f: impl FnOnce(&mut Entry) -> FileResult<T>) -> FileResult<T> {
        let mut guard = self.files.lock().unwrap();
        let slot = guard.entry(id).or_insert_with(|| {
            let (rel_path, bytes) = self.load_bytes(id)?;
            Ok(Entry {
                rel_path,
                bytes,
                source: None,
            })
        });
        match slot {
            Ok(e) => f(e),
            Err(e) => Err(e.clone()),
        }
    }
}

impl World for BridgeWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }

    fn main(&self) -> FileId {
        self.main_id
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        self.with_entry(id, |entry| {
            if let Some(src) = &entry.source {
                return Ok(src.clone());
            }
            let text = std::str::from_utf8(entry.bytes.as_slice())
                .map_err(|_| FileError::InvalidUtf8)?
                .to_string();
            let src = Source::new(id, text);
            entry.source = Some(src.clone());
            Ok(src)
        })
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.with_entry(id, |entry| Ok(entry.bytes.clone()))
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.font(index)
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        let (y, m, d) = self.today;
        let _ = offset;
        Datetime::from_ymd(y, m, d)
    }
}

impl typst_ide::IdeWorld for BridgeWorld {
    fn upcast(&self) -> &dyn World {
        self
    }
}

pub fn line_col_at(text: &str, byte_offset: usize) -> (usize, usize) {
    let clamped = byte_offset.min(text.len());
    let prefix = if text.is_char_boundary(clamped) {
        &text[..clamped]
    } else {
        let mut idx = clamped;
        while idx > 0 && !text.is_char_boundary(idx) {
            idx -= 1;
        }
        &text[..idx]
    };
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = match prefix.rfind('\n') {
        Some(pos) => prefix[pos + 1..].chars().count() + 1,
        None => prefix.chars().count() + 1,
    };
    (line, col)
}

fn default_typst_pkg_dir(is_cache: bool) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let key = if is_cache { "LOCALAPPDATA" } else { "APPDATA" };
        std::env::var_os(key).map(|p| PathBuf::from(p).join("typst").join("packages"))
    }
    #[cfg(target_os = "macos")]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let sub = if is_cache { "Library/Caches" } else { "Library/Application Support" };
        Some(home.join(sub).join("typst").join("packages"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let key = if is_cache { "XDG_CACHE_HOME" } else { "XDG_DATA_HOME" };
        if let Some(v) = std::env::var_os(key).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(v).join("typst").join("packages"));
        }
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let sub = if is_cache { ".cache" } else { ".local/share" };
        Some(home.join(sub).join("typst").join("packages"))
    }
}

fn current_utc_ymd() -> (i32, u8, u8) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    // Howard Hinnant's civil_from_days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u8, d as u8)
}

pub fn c_str_to_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr).to_str().ok().map(str::to_string) }
}
