// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
// Derived in part from CsvHelper v33.1.0 (https://github.com/JoshClose/CsvHelper), Copyright 2009-2024
// Josh Close, dual licensed under MS-PL and Apache-2.0; this project uses it under the Apache License,
// Version 2.0 (licenses/LICENSE-CsvHelper.txt). The rules below are ported from CsvHelper's parser and
// converters (read at commit 5dad8b8) into Rust and are MODIFIED from the original.
//! The loader contract (SPEC §3.5.2) and the error and message types it uses.
//!
//! A plugin that throws mid-file still yields every row read before the failure, with the error
//! and the raw record in Messages (X1). So `scan` never fails on bad data: it stops
//! indexing at the first record that would not convert, reports it through the sink, and
//! returns `Ok`. Only I/O trouble is an `Err`.

use crate::model::FileTypeDef;
use std::fmt;
use std::io::{Read, Seek};
use timeline_reviewer_core::serilog;
use timeline_reviewer_core::wintz;
use timeline_reviewer_core::{Line, RecordIndex, RecordRef, RowValues, SourceFile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageLevel {
    Debug,
    Information,
    Warning,
    Error,
}

/// Receives Messages lines (the engine forwards them as `StreamEvent::Log`).
pub trait MessageSink {
    fn message(&mut self, level: MessageLevel, text: String);
}

/// Collects messages, for tests and for callers that print them later.
#[derive(Debug, Default)]
pub struct VecSink(pub Vec<(MessageLevel, String)>);

impl MessageSink for VecSink {
    fn message(&mut self, level: MessageLevel, text: String) {
        self.0.push((level, text));
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IngestError {
    #[error("{path}: {message}")]
    Io { path: String, message: String },
    /// A record that won't convert. `scan` reports these through the sink; `materialize` returns
    /// one only for a record that scan did not accept.
    #[error("Error loading data on line {line}: {message}")]
    Load { line: Line, message: String },
}

/// What a loader scans: any `Read + Seek` that starts at the file's first byte and ends at
/// its last. The engine passes the reader over the descriptor `ingest::open` holds, so a scan
/// reads the inode that was indexed whatever the path names by then (amendment 12.7 R-B). A
/// scan may seek back to the start (the failure report re-reads the file).
pub trait ScanInput: Read + Seek {}

impl<T: Read + Seek + ?Sized> ScanInput for T {}

pub trait RecordLoader: Send + Sync {
    /// Walks the input once; decides which records exist and their Line numbers. `name` is
    /// the file's name for Messages lines (the engine passes the path the user opened); the
    /// input is what is read, never `name`.
    fn scan_input(
        &self,
        name: &str,
        input: &mut dyn ScanInput,
        def: &FileTypeDef,
        index: &mut RecordIndex,
        msgs: &mut dyn MessageSink,
    ) -> Result<(), IngestError>;
    /// [`scan_input`](Self::scan_input) over the file at `src.path`, opened here. For callers
    /// that have only a path (tests, the bench); the engine scans from a held descriptor.
    fn scan(
        &self,
        src: &SourceFile,
        def: &FileTypeDef,
        index: &mut RecordIndex,
        msgs: &mut dyn MessageSink,
    ) -> Result<(), IngestError> {
        let mut file = std::fs::File::open(&src.path).map_err(|e| IngestError::Io {
            path: src.path.clone(),
            message: e.to_string(),
        })?;
        self.scan_input(&src.path, &mut file, def, index, msgs)
    }
    /// Stateless: turns one record into typed values. Runs at ingest and again when pages are built.
    fn materialize(
        &self,
        rec: RecordRef<'_>,
        def: &FileTypeDef,
        row: &mut RowValues,
    ) -> Result<(), IngestError>;
    /// As [`materialize`](Self::materialize), also filling `kinds` with the `DateTime` kind of
    /// each column's value (one entry per column, Unspecified for non-timestamps). Kinds are
    /// recomputed from the record, never stored (TIMEZONES 5.4). A loader that leaves `kinds`
    /// empty has no per-cell kind: callers use the column's kind instead.
    fn materialize_kinds(
        &self,
        rec: RecordRef<'_>,
        def: &FileTypeDef,
        row: &mut RowValues,
        kinds: &mut Vec<wintz::Kind>,
    ) -> Result<(), IngestError> {
        kinds.clear();
        self.materialize(rec, def, row)
    }
    /// Converts the columns in `cols` (indexes into `def.columns`); a loader that can skip the
    /// rest leaves them `Null`, in a row that still has one value per column. The requested values equal what
    /// [`materialize`](Self::materialize) gives; the default converts every column.
    fn materialize_columns(
        &self,
        rec: RecordRef<'_>,
        def: &FileTypeDef,
        cols: &[usize],
        row: &mut RowValues,
    ) -> Result<(), IngestError> {
        let _ = cols;
        self.materialize(rec, def, row)
    }
    /// True only for loaders that break rule 2 in SPEC §3.2. No ported loader does.
    fn needs_stored_display(&self) -> bool {
        false
    }
}

/// The exception a plugin throws on one record (D-1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// A `CsvHelperException` built with a context (`TypeConverterException`,
    /// `MissingFieldException`): its message is `message`, a line break, then CsvHelper's
    /// `AddDetails` block. `index` is the reader's `CurrentIndex`.
    Csv { message: String, index: usize },
    /// An exception from the plugin's own code (`DateTime.Parse`, `long.Parse`): the message
    /// alone, with no raw record appended.
    Plain(String),
}

impl Failure {
    pub fn plain(m: impl Into<String>) -> Self {
        Failure::Plain(m.into())
    }
}

impl Failure {
    /// The exception's own message, without CsvHelper's details block.
    pub fn text(&self) -> &str {
        match self {
            Failure::Csv { message, .. } => message,
            Failure::Plain(m) => m,
        }
    }
}

impl From<String> for Failure {
    fn from(m: String) -> Self {
        Failure::Plain(m)
    }
}

/// The CsvParser and CsvReader state CsvHelper 33.1.0 prints in an exception message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParserState {
    /// The reader's `HeaderRecord` as read (not lowercased); `None` before a header is read.
    pub header: Option<Vec<String>>,
    /// UTF-16 code units the parser has consumed, through the end of the current record's
    /// line break (a BOM is not counted).
    pub char_count: u64,
    /// `IParser.Row`: lines so far, counting blank lines, from 1.
    pub row: u64,
    /// `IParser.RawRow`: `row` plus the line breaks inside quoted fields.
    pub raw_row: u64,
    /// `IParser.Count`: fields in the record.
    pub count: usize,
    /// `IParser.RawRecord`: the record's text including its line break.
    pub raw_record: String,
}

const NL: &str = "\r\n";

/// `CsvHelperException.AddDetails` (CsvHelper 33.1.0): the details block after a message.
/// `ByteCount` is 0 because the plugins never set `CountBytes`.
fn add_details(st: &ParserState, index: usize) -> String {
    let mut d = String::new();
    d.push_str(&format!("IReader state:{NL}"));
    d.push_str(&format!("   ColumnCount: {}{NL}", st.count));
    d.push_str(&format!("   CurrentIndex: {index}{NL}"));
    let header = st
        .header
        .as_ref()
        .map_or(String::new(), |h| format!("[\"{}\"]", h.join("\",\"")));
    d.push_str(&format!("   HeaderRecord:{NL}{header}{NL}"));
    d.push_str(&format!("IParser state:{NL}"));
    d.push_str(&format!("   ByteCount: 0{NL}"));
    d.push_str(&format!("   CharCount: {}{NL}", st.char_count));
    d.push_str(&format!("   Row: {}{NL}", st.row));
    d.push_str(&format!("   RawRow: {}{NL}", st.raw_row));
    d.push_str(&format!("   Count: {}{NL}", st.count));
    d.push_str(&format!("   RawRecord:{NL}{}{NL}", st.raw_record));
    d
}

/// `exception.Message` as TLE reads it: for a `CsvHelperException`, the message, a line break,
/// and the details block.
pub fn exception_message(f: &Failure, st: &ParserState) -> String {
    match f {
        Failure::Csv { message, index } => format!("{message}{NL}{}", add_details(st, *index)),
        Failure::Plain(m) => m.clone(),
    }
}

/// What a loader decides about one record while scanning.
pub enum Verdict {
    Accept,
    /// Dropped without using a Line number (BAAD MFT Record, a non-date first field).
    Skip,
    /// End of data (SuperTimeline's `Processing` trailer).
    Stop,
    /// The plugin throws here: keep the rows so far and report.
    Fail(Failure),
}

/// The hint line TLE logs after every plugin failure (TLE's plugin-failure handling).
pub const FAILURE_HINT: &str = "For more information, enable debug messages via View | Show Debug messages. Each successfully processed row is shown in the debug output (plugin dependent), so the bad data is generally the row following the last row shown in debug output";

/// TLE's plugin-failure handling: `Log.Error("Error processing {Filename}: {Msg}", ...)` (the
/// literal TLE logs). Both arguments are strings, so Serilog quotes them.
pub const ERROR_PROCESSING_TEMPLATE: &str = "Error processing {Filename}: {Msg}";

/// TLE's wording for a plugin exception (TLE's plugin-failure handling), rendered through
/// Serilog and the sink the way TLE's message sink does (`core::serilog`): `Msg` is the exception
/// message, and for a `CsvHelperException` with a parser context, a blank line and the parser's
/// `RawRecord`; both strings are quoted and the sink drops every `\r\n`. Then the hint at
/// Information level.
pub fn report_load_failure(msgs: &mut dyn MessageSink, path: &str, f: &Failure, st: &ParserState) {
    let mut msg = exception_message(f, st);
    if matches!(f, Failure::Csv { .. }) && !st.raw_record.is_empty() {
        msg.push_str(&format!("{NL}{NL}{}", st.raw_record));
    }
    msgs.message(
        MessageLevel::Error,
        serilog::render_for_sink(ERROR_PROCESSING_TEMPLATE, &[path.into(), msg.into()]),
    );
    msgs.message(
        MessageLevel::Information,
        serilog::render_for_sink(FAILURE_HINT, &[]),
    );
}

/// `MissingFieldFound`'s default exception for `GetField(index)` (CsvHelper 33.1.0
/// `ConfigurationFunctions.MissingFieldFound`).
pub fn missing_field(index: usize) -> Failure {
    Failure::Csv {
        message: format!(
            "Field at index '{index}' does not exist. You can ignore missing fields by setting MissingFieldFound to null."
        ),
        index,
    }
}

/// `CsvHelper.TypeConversion.DefaultTypeConverter.CreateTypeConverterException`'s message
/// (CsvHelper 33.1.0), before `AddDetails`. `member` is the property name; `clr` the C# type.
/// For a nullable column the converter is `NullableConverter` and the member type is
/// `Nullable<T>`, written the way `Type.FullName` writes it on .NET 10.
pub fn conversion_message(text: &str, member: &str, clr: &str) -> String {
    let (base, nullable) = match clr.strip_suffix('?') {
        Some(b) => (b, true),
        None => (clr, false),
    };
    let (ty, converter) = match base {
        "int" => ("System.Int32", "Int32Converter"),
        "long" => ("System.Int64", "Int64Converter"),
        "uint" => ("System.UInt32", "UInt32Converter"),
        "ulong" => ("System.UInt64", "UInt64Converter"),
        "short" => ("System.Int16", "Int16Converter"),
        "ushort" => ("System.UInt16", "UInt16Converter"),
        "float" => ("System.Single", "SingleConverter"),
        "double" => ("System.Double", "DoubleConverter"),
        "bool" => ("System.Boolean", "BooleanConverter"),
        "DateTime" => ("System.DateTime", "DateTimeConverter"),
        "TimeSpan" => ("System.TimeSpan", "TimeSpanConverter"),
        other => (other, "DefaultTypeConverter"),
    };
    let (member_type, converter) = if nullable {
        (
            format!(
                "System.Nullable`1[[{ty}, System.Private.CoreLib, Version=10.0.0.0, Culture=neutral, PublicKeyToken=7cec85d7bea7798e]]"
            ),
            "NullableConverter",
        )
    } else {
        (ty.to_string(), converter)
    };
    format!(
        "The conversion cannot be performed.{NL}    Text: '{text}'{NL}    MemberName: {member}{NL}    MemberType: {member_type}{NL}    TypeConverter: 'CsvHelper.TypeConversion.{converter}'"
    )
}

/// The Messages line TLE logs when a plugin claims a file.
pub fn found_plugin_message(def: &FileTypeDef) -> String {
    serilog::render_for_sink(serilog::FOUND_PLUGIN_TEMPLATE, &[def.description.into()])
}

impl fmt::Display for MessageLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MessageLevel::Debug => "Debug",
            MessageLevel::Information => "Information",
            MessageLevel::Warning => "Warning",
            MessageLevel::Error => "Error",
        })
    }
}
