//! timeline-reviewer-sessions (SPEC §3.8): `.tle_sess` in TLE's exact shape,
//! `{"SessionFiles": {"<path>": [<tagged line numbers>]}}`, and nothing else. View state
//! lives in each file type's layout, not in the session.
//!
//! TLE saves with ServiceStack.Text's compact `ToJson` (TLE's session save), so the writer emits no whitespace: `{"SessionFiles":{"/a":[1]}}`. `tests/` replays
//! outputs measured from the bundled library.

mod servicestack;

use std::io::Write;
use std::path::Path;
use thiserror::Error;

/// File extension, without the dot.
pub const SESSION_EXTENSION: &str = "tle_sess";

/// .NET's `NullReferenceException.Message`, for [`SessionError::UncaughtNullReference`].
pub const NULL_REFERENCE_MESSAGE: &str = "Object reference not set to an instance of an object.";

/// Why a `.tle_sess` did not open, split by what TLE's TLE's session open does
/// next. The engine must branch on [`SessionError::is_uncaught`], not on the variant's name:
///
/// - **Caught** ([`Caught`](Self::Caught), and [`Io`](Self::Io) when it comes from reading the
///   file): TLE's outer `catch (System.Exception)` takes it, logs
///   `Serilog.Log.Error` "Could not open session {File}: {Message}", shows Messages and
///   returns. **No state change**: the active project, the load queue, the load generation
///   and the open tabs all stay as they were.
/// - **Uncaught** ([`UncaughtNullReference`](Self::UncaughtNullReference)): the
///   `NullReferenceException` escapes after `_activeProjectFile = path`,
///   `_loadQueue.Clear`, `_loadGeneration++` and `CloseAllTabs`. The engine applies those four changes, then raises the crash-report alert.
#[derive(Debug, Error)]
pub enum SessionError {
    /// An exception TLE's outer `catch` takes. `exception` is the .NET type's full name and
    /// `message` its exact `.Message`, as the bundled ServiceStack.Text 10.4.0 (or, for the
    /// null key, the BCL) gives them. Three sources:
    ///
    /// - `FromJson<SessionInfo>` threw something other than a `SerializationException`
    ///   (`IndexOutOfRangeException`, `ArgumentOutOfRangeException`, `FormatException`).
    ///   TLE's inner `catch` takes only `SerializationException`, so there is no legacy read.
    /// - The legacy `List<string>` read threw (same three types).
    /// - The legacy read returned a list holding a null (`null`, `[null]`, `["a",]`) and TLE's
    ///   own `ContainsKey(null)` threw `System.ArgumentNullException`, "Value cannot be null.
    ///   (Parameter 'key')".
    ///
    /// A text for which `FromJson` returns an object, even an empty one, is `Ok`, never this.
    #[error("{exception}: {message}")]
    Caught { exception: String, message: String },
    /// `FromJson` returned null (an empty or BOM-only file) or `"SessionFiles": null`: TLE's
    /// `loc0.SessionFiles.Keys` throws `NullReferenceException`, outside any
    /// `try`. UNCAUGHT: see the type doc for the four state changes that precede it. How the
    /// UI surfaces the unhandled exception is UNVERIFIED (Q8).
    #[error("{}", NULL_REFERENCE_MESSAGE)]
    UncaughtNullReference,
    /// A file read or write failed. On a read this is `File.ReadAllText` throwing inside the
    /// outer `try`, so it is Caught: logged with the OS message, nothing changes.
    #[error("session I/O on {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

impl SessionError {
    /// True only for the `NullReferenceException` that escapes `session open`. Everything else
    /// is caught and changes nothing.
    pub fn is_uncaught(&self) -> bool {
        matches!(self, SessionError::UncaughtNullReference)
    }

    /// The `{Message}` of "Could not open session {File}: {Message}" (or of the crash
    /// alert, for the uncaught case).
    pub fn dotnet_message(&self) -> String {
        match self {
            SessionError::Caught { message, .. } => message.clone(),
            SessionError::UncaughtNullReference => NULL_REFERENCE_MESSAGE.to_string(),
            SessionError::Io { source, .. } => source.to_string(),
        }
    }
}

/// One open file and its tagged Line numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFile {
    pub path: String,
    pub tagged_lines: Vec<i32>,
}

/// A session: files in `SessionFiles` order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub files: Vec<SessionFile>,
}

/// Title-bar suffix while a session is open: ` | Session: <path>` (N-03). The shell puts it
/// after the product name and version.
pub fn title_suffix(session_path: &Path) -> String {
    format!(" | Session: {}", session_path.display())
}

/// A Windows path (`C:\temp\x.csv`, `\\server\share`) never resolves on a Mac; Messages
/// reports the file and the open skips it (N-05).
pub fn is_windows_path(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || path.starts_with("\\\\")
}

/// Parse a `.tle_sess`.
///
/// TLE's TLE's session open reads the file with ServiceStack.Text's `FromJson`
/// (`StringExtensions.FromJson`), not Json.NET, and never sets `ThrowOnError`. TLE bundles
/// **ServiceStack.Text 10.4.0, commit da90504** (AGPL: this crate describes its behavior and
/// copies no code). `servicestack.rs` emulates that build; its module doc lists the rules, and
/// `tests/fixtures/servicestack/` holds the harness and the 1,800+ measured outputs the tests
/// replay (the build is the `net10.0` `ServiceStack.Text.dll` inside TLE's own bundle). In
/// short:
///
/// - `members.json` types `SessionInfo.SessionFiles` as `Dictionary<string, List<int>>`, and
///   the `SessionInfo` constructor already made it an empty dictionary. A property that fails to
///   convert is **swallowed**: `{"SessionFiles":{"/a":[1.5]}}` is an empty session, and so is a
///   file where one bad tag sits beside good files. No "Could not open session" line.
/// - The conversions are lenient: a string tag (`["5"]`) is a number, `5` or `"1,2"` is a
///   list, a trailing comma is dropped. `1.5`, `1e3`, `true`, `null`, nested arrays, objects,
///   and values past the `i32` range fail the dictionary, so no file opens.
/// - A repeated path: the last value replaces the first, the key keeps its first position
///   (`to[mapKey] = value`). The legacy plain-array format keeps the first (`ContainsKey`
///   then `Add`).
/// - An empty path (`""`) and other key quirks are reproduced as measured; see the module doc.
/// - A null list (`"/a": null`) opens the file with no tags: TLE's file open and `AddTab` both
///   guard `taggedRows != null`. The `Session` here carries it as an empty list.
/// - Only a `SerializationException` from the object read (text whose first non-blank
///   character is not `{`) falls back to the legacy `List<string>` read. Any other throw
///   (`{"SessionFiles":"`, `{{"Sessio`, `{"\u12"}`, blank-only text) is
///   [`SessionError::Caught`] with no legacy read.
/// - `SessionFiles: null`, or an empty or BOM-only file, makes `loc0.SessionFiles.Keys` throw a
///   `NullReferenceException` outside the `try`, after TLE cleared the tabs.
///   [`SessionError::UncaughtNullReference`] is that case.
///
/// A BOM is stripped (`File.ReadAllText` does). Other top-level keys are ignored.
pub fn from_json(text: &str) -> Result<Session, SessionError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match servicestack::load(text) {
        Ok(servicestack::Loaded::Files(entries)) => Ok(Session {
            files: entries
                .into_iter()
                .map(|e| SessionFile {
                    path: e.path,
                    tagged_lines: e.tags.unwrap_or_default(),
                })
                .collect(),
        }),
        Ok(_) => Err(SessionError::UncaughtNullReference),
        Err(servicestack::Thrown(exc)) => Err(match exc {
            // `load` consumes it (legacy read); it cannot leave. Reported as the type it is.
            servicestack::Exc::Serialization => caught(
                "System.Runtime.Serialization.SerializationException",
                "Type definitions should start with a '{'",
            ),
            servicestack::Exc::NullKey => caught(
                "System.ArgumentNullException",
                "Value cannot be null. (Parameter 'key')",
            ),
            servicestack::Exc::Index => caught(
                "System.IndexOutOfRangeException",
                "Index was outside the bounds of the array.",
            ),
            servicestack::Exc::OutOfRange => caught(
                "System.ArgumentOutOfRangeException",
                "Specified argument was out of the range of valid values.",
            ),
            servicestack::Exc::Format(digits) => SessionError::Caught {
                exception: "System.FormatException".into(),
                message: format!("The input string '{digits}' was not in a correct format."),
            },
        }),
    }
}

fn caught(exception: &str, message: &str) -> SessionError {
    SessionError::Caught {
        exception: exception.into(),
        message: message.into(),
    }
}

/// Serialize as ServiceStack.Text's compact `ToJson` does: no whitespace, keys in insertion
/// order. A string escapes `"` and `\`, the short forms `\b \t \n \f \r`, every other control
/// character below U+0020 and U+007F to U+009F as `\uXXXX` (upper-case hex), and nothing else:
/// `/`, U+2028 and astral characters stay raw.
///
/// Never fails; the `Result` keeps the signature callers already use.
pub fn to_json(session: &Session) -> Result<String, SessionError> {
    let mut o = String::from("{\"SessionFiles\":{");
    for (i, f) in session.files.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        push_json_string(&mut o, &f.path);
        o.push_str(":[");
        for (j, n) in f.tagged_lines.iter().enumerate() {
            if j > 0 {
                o.push(',');
            }
            o.push_str(&n.to_string());
        }
        o.push(']');
    }
    o.push_str("}}");
    Ok(o)
}

fn push_json_string(o: &mut String, s: &str) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\u{8}' => o.push_str("\\b"),
            '\t' => o.push_str("\\t"),
            '\n' => o.push_str("\\n"),
            '\u{c}' => o.push_str("\\f"),
            '\r' => o.push_str("\\r"),
            '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}' => {
                o.push_str(&format!("\\u{:04X}", u32::from(c)));
            }
            c => o.push(c),
        }
    }
    o.push('"');
}

fn io_err(path: &Path, source: std::io::Error) -> SessionError {
    SessionError::Io {
        path: path.display().to_string(),
        source,
    }
}

pub fn read_session(path: &Path) -> Result<Session, SessionError> {
    from_json(&std::fs::read_to_string(path).map_err(|e| io_err(path, e))?)
}

/// Write atomically (temp file in the same folder, then rename).
pub fn write_session(path: &Path, session: &Session) -> Result<(), SessionError> {
    let json = to_json(session)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "session".into());
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let mut f = std::fs::File::create(&tmp).map_err(|e| io_err(&tmp, e))?;
    f.write_all(json.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| io_err(&tmp, e))?;
    std::fs::rename(&tmp, path).map_err(|e| io_err(path, e))
}
