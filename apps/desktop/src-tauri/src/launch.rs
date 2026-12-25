//! Command-line argument helpers for launching Inkline by double-clicking `.epub` files.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Whether `path` has an `.epub` extension (case-insensitive).
pub(crate) fn is_epub_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
}

/// Filters an argument sequence down to `.epub` file paths, preserving order.
pub(crate) fn epub_paths_from_args<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .map(|arg| PathBuf::from(arg.as_ref()))
        .filter(|path| !path.as_os_str().is_empty() && is_epub_path(path))
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

/// Resolves a forwarded argument from a second instance against its working directory.
pub(crate) fn resolve_with_cwd(arg: &str, cwd: &str) -> PathBuf {
    let path = Path::new(arg);
    if cwd.is_empty() || path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(cwd).join(path)
    }
}
