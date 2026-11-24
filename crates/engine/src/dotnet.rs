// Ported in part from dotnet/runtime v10.0.0 (MIT, Copyright (c) .NET Foundation and Contributors).
// See licenses/LICENSE-dotnet-runtime.txt. Modified: reimplemented in Rust.
//! .NET's text for file errors, so a Messages line reads as TLE's would on Windows.
//!
//! TLE reads files with `File.ReadAllText` and `FileStream`. On failure .NET throws an
//! exception whose `Message` comes from `System.Private.CoreLib`'s resources
//! (`Strings.resx`):
//! - `IO_FileNotFound_FileName`: "Could not find file '{0}'."
//! - `IO_PathNotFound_Path`: "Could not find a part of the path '{0}'."
//! - `UnauthorizedAccess_IODenied_Path`: "Access to the path '{0}' is denied."
//! - `IO_PathTooLong_Path`: "The path '{0}' is too long, or a component of the specified path
//!   is too long."
//!
//! UNVERIFIED (the runtime source is not in this repo): on Unix .NET picks the exception from
//! the errno in `Interop.GetExceptionForIoErrno` (dotnet/runtime, `Interop.IOErrors.cs`):
//! `ENOENT` is `FileNotFoundException`, or `DirectoryNotFoundException` when the file's
//! directory does not exist; `ENOTDIR` (a path component is a file) is
//! `DirectoryNotFoundException` too; `EACCES`, `EBADF`, `EPERM`, and a directory opened as a file
//! (`EISDIR`) are `UnauthorizedAccessException`; `ENAMETOOLONG` is `PathTooLongException`;
//! anything else is a plain `IOException` with `"{strerror} : '{path}'"`. The path in each
//! message is the full path (`Path.GetFullPath`).

use std::io::ErrorKind;
use std::path::Path;

/// The `Message` .NET gives for `source` raised while opening `path`.
pub fn io_message(path: &str, source: &std::io::Error) -> String {
    let full = full_path(path);
    let errno = source.raw_os_error();
    if errno == Some(libc::ENOTDIR) {
        return not_found_path(&full);
    }
    if errno == Some(libc::ENAMETOOLONG) {
        return format!(
            "The path '{full}' is too long, or a component of the specified path is too long."
        );
    }
    if errno == Some(libc::EISDIR) {
        return denied(&full);
    }
    match source.kind() {
        ErrorKind::NotFound => {
            let parent_exists = Path::new(&full).parent().is_none_or(Path::is_dir);
            if parent_exists {
                format!("Could not find file '{full}'.")
            } else {
                not_found_path(&full)
            }
        }
        ErrorKind::PermissionDenied | ErrorKind::IsADirectory => denied(&full),
        _ => format!("{} : '{full}'", strerror(source)),
    }
}

fn not_found_path(full: &str) -> String {
    format!("Could not find a part of the path '{full}'.")
}

/// .NET's `Path.GetFullPath` on Unix: a relative path joins the current directory, then
/// `.` and `..` fold lexically (no symlink lookup; `..` at the root stays at the root),
/// repeated separators collapse, and a trailing separator stays. `std::path::absolute`
/// would leave `..` in place.
fn full_path(path: &str) -> String {
    let joined = if path.starts_with('/') {
        path.to_string()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => format!("{}/{path}", cwd.display()),
            Err(_) => return path.to_string(),
        }
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let mut out = format!("/{}", parts.join("/"));
    let last = joined.rsplit('/').next().unwrap_or("");
    if joined.ends_with('/') && !parts.is_empty() && !matches!(last, "." | "..") {
        out.push('/');
    }
    out
}

fn denied(full: &str) -> String {
    format!("Access to the path '{full}' is denied.")
}

/// `strerror` text: Rust's `Display` of an OS error minus its " (os error N)" suffix.
fn strerror(e: &std::io::Error) -> String {
    let t = e.to_string();
    match t.rfind(" (os error ") {
        Some(i) if e.raw_os_error().is_some() => t[..i].to_string(),
        _ => t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Error;

    #[test]
    fn maps_the_common_errors_to_the_dotnet_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.tle_sess");
        let f = file.display().to_string();
        let nf = Error::from_raw_os_error(libc::ENOENT);
        assert_eq!(io_message(&f, &nf), format!("Could not find file '{f}'."));
        let deep = dir
            .path()
            .join("no")
            .join("a.tle_sess")
            .display()
            .to_string();
        assert_eq!(
            io_message(&deep, &nf),
            format!("Could not find a part of the path '{deep}'.")
        );
        assert_eq!(
            io_message(&f, &Error::from_raw_os_error(libc::EACCES)),
            format!("Access to the path '{f}' is denied.")
        );
        let d = dir.path().display().to_string();
        assert_eq!(
            io_message(&d, &Error::from_raw_os_error(libc::EISDIR)),
            format!("Access to the path '{d}' is denied.")
        );
        assert_eq!(
            io_message(&f, &Error::from_raw_os_error(libc::ENAMETOOLONG)),
            format!(
                "The path '{f}' is too long, or a component of the specified path is too long."
            )
        );
        assert_eq!(
            io_message(&f, &Error::from_raw_os_error(libc::EIO)),
            format!("Input/output error : '{f}'")
        );
    }

    #[test]
    fn enotdir_is_directory_not_found() {
        // A path component that is a file: `ENOTDIR`, .NET's `DirectoryNotFoundException`.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plain");
        std::fs::write(&file, b"x").unwrap();
        let under = format!("{}/a.tle_sess", file.display());
        let err = std::fs::File::open(&under).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::ENOTDIR));
        assert_eq!(
            io_message(&under, &err),
            format!("Could not find a part of the path '{under}'.")
        );
    }

    #[test]
    fn full_path_folds_dots_like_get_full_path() {
        let nf = Error::from_raw_os_error(libc::EACCES);
        let msg = |p: &str| io_message(p, &nf);
        let denied = |p: &str| format!("Access to the path '{p}' is denied.");
        assert_eq!(msg("/a/b/../c/./d"), denied("/a/c/d"));
        assert_eq!(msg("/a//b/"), denied("/a/b/"));
        assert_eq!(msg("/a/b/.."), denied("/a"));
        assert_eq!(msg("/a/b/../"), denied("/a/"));
        assert_eq!(msg("/../../x"), denied("/x"));
        let cwd = std::env::current_dir().unwrap();
        let cwd = cwd.display();
        assert_eq!(msg("rel/../x.txt"), denied(&format!("{cwd}/x.txt")));
        assert_eq!(msg("./x.txt"), denied(&format!("{cwd}/x.txt")));
    }
}
