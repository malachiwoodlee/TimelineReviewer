//! B-3: `z`, `zz`, `zzz`, and `K` follow the column's DateTimeKind like .NET, over the Windows
//! rules of `core::wintz`. Zones are pinned per thread, or through
//! the process setting; the host's zone is never read.

use std::path::Path;
use timeline_reviewer_core::wintz::{self, ZoneSpec};
use timeline_reviewer_core::{ColumnType, Ticks, Value};
use timeline_reviewer_export::{
    DateKind, DateTimeFormat, ExportColumn, ExportError, ExportOptions, Row, RowSource, export_csv,
    export_xlsx,
};

/// 2021-03-04 17:06:07 (winter) and 2021-07-04 17:06:07 (summer), as ticks.
const WINTER: i64 = 637_504_743_670_000_000;
const SUMMER: i64 = WINTER + 122 * 864_000_000_000;

struct One {
    cols: Vec<ExportColumn>,
    rows: Vec<Vec<Value>>,
    next: usize,
}

impl RowSource for One {
    fn columns(&self) -> &[ExportColumn] {
        &self.cols
    }
    fn row_count(&self) -> u64 {
        self.rows.len() as u64
    }
    fn next_row(&mut self) -> Result<Option<&[Value]>, ExportError> {
        self.next += 1;
        Ok(self.rows.get(self.next - 1).map(Vec::as_slice))
    }
}

fn csv_of(kind: DateKind, fmt: &str, dir: &Path, name: &str) -> String {
    let mut c = ExportColumn::new("When", ColumnType::Ticks);
    c.date_format = Some(DateTimeFormat::parse(fmt));
    c.date_kind = kind;
    let mut src = One {
        cols: vec![c],
        rows: vec![
            vec![Value::Ticks(Ticks(WINTER))],
            vec![Value::Ticks(Ticks(SUMMER))],
        ],
        next: 0,
    };
    let path = dir.join(name);
    export_csv(&mut src, &path, ExportOptions::default()).unwrap();
    let text = String::from_utf8(std::fs::read(&path).unwrap()).unwrap();
    text.trim_start_matches('\u{feff}')
        .lines()
        .skip(1)
        .collect::<Vec<_>>()
        .join("|")
}

#[test]
fn z_and_k_follow_the_date_kind_in_a_pinned_zone() {
    let dir = std::env::temp_dir().join(format!("tle-datekind-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = "HH:mm z zz zzz K";

    let pin = wintz::pin_thread(ZoneSpec::Windows("Pacific Standard Time"));
    // Default column kind is Unspecified.
    assert_eq!(
        ExportColumn::new("x", ColumnType::Ticks).date_kind,
        DateKind::Unspecified
    );
    // Unspecified: z is the local offset, K is empty.
    assert_eq!(
        csv_of(DateKind::Unspecified, f, &dir, "u.csv"),
        "17:06 -8 -08 -08:00 |17:06 -7 -07 -07:00 "
    );
    // Utc: z is +00:00, K is Z, whatever the local zone.
    assert_eq!(
        csv_of(DateKind::Utc, f, &dir, "z.csv"),
        "17:06 +0 +00 +00:00 Z|17:06 +0 +00 +00:00 Z"
    );
    // Local: the local offset for z and K.
    assert_eq!(
        csv_of(DateKind::Local, f, &dir, "l.csv"),
        "17:06 -8 -08 -08:00 -08:00|17:06 -7 -07 -07:00 -07:00"
    );

    // A half-hour zone, and a zone at UTC.
    drop(pin);
    let pin = wintz::pin_thread(ZoneSpec::Windows("India Standard Time"));
    assert_eq!(
        csv_of(DateKind::Local, "zzz K", &dir, "k.csv"),
        "+05:30 +05:30|+05:30 +05:30"
    );
    drop(pin);
    let _pin = wintz::pin_thread(ZoneSpec::Windows("UTC"));
    assert_eq!(
        csv_of(DateKind::Unspecified, "zzz K", &dir, "utc.csv"),
        "+00:00 |+00:00 "
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

fn ticks_of(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
    wintz::ticks_of_date(y, mo, d) + h * wintz::TICKS_PER_HOUR + mi * wintz::TICKS_PER_MINUTE
}

fn fmt(f: &str, ticks: i64, kind: DateKind) -> String {
    DateTimeFormat::parse(f).format_kind(ticks, kind)
}

/// The spring gap and the repeated fall-back hour, in US Eastern (review finding: `mktime`
/// took daylight time for both). An Unspecified or plain Local value there is standard time;
/// only a Local value with the ambiguous bit is daylight.
#[test]
fn gap_and_repeated_hour_take_the_standard_offset() {
    let _p = wintz::pin_thread(ZoneSpec::Windows("Eastern Standard Time"));
    let gap = ticks_of(2024, 3, 10, 2, 30);
    let rep = ticks_of(2024, 11, 3, 1, 30);
    for kind in [DateKind::Unspecified, DateKind::Local] {
        assert_eq!(fmt("zzz", gap, kind), "-05:00");
        assert_eq!(fmt("zzz", rep, kind), "-05:00");
    }
    assert_eq!(fmt("zzz K", rep, DateKind::Local), "-05:00 -05:00");
    assert_eq!(
        fmt("zzz K", rep, DateKind::LocalAmbiguousDst),
        "-04:00 -04:00"
    );
    // Either side of the hour is unambiguous.
    assert_eq!(
        fmt("zzz", ticks_of(2024, 11, 3, 0, 59), DateKind::Unspecified),
        "-04:00"
    );
    assert_eq!(
        fmt("zzz", ticks_of(2024, 11, 3, 2, 0), DateKind::Unspecified),
        "-05:00"
    );
    assert_eq!(
        fmt("zzz", ticks_of(2024, 3, 10, 3, 0), DateKind::Unspecified),
        "-04:00"
    );
    // Utc ignores the zone.
    assert_eq!(fmt("zzz K", rep, DateKind::Utc), "+00:00 Z");
}

/// Windows has no local mean time and keeps the first rule back to year 1, so dates before 1900
/// get the zone's rule offset (the old `mktime` path gave 0 for 1601, then a 1883 LMT).
#[test]
fn old_dates_use_the_windows_rule_not_local_mean_time() {
    let _p = wintz::pin_thread(ZoneSpec::Windows("Eastern Standard Time"));
    // FILETIME zero.
    assert_eq!(
        fmt("zzz", ticks_of(1601, 1, 1, 0, 0), DateKind::Unspecified),
        "-05:00"
    );
    // The 2006 rule (DST from the first Sunday in April) applies to 1850 too.
    assert_eq!(
        fmt("zzz", ticks_of(1850, 6, 1, 12, 0), DateKind::Unspecified),
        "-04:00"
    );
    assert_eq!(fmt("zzz", 0, DateKind::Unspecified), "-05:00");
}

/// A time-only format of a 0001-01-01 value uses the current offset (DateTimeFormat.cs:795).
#[test]
fn z_before_any_date_token_on_a_time_only_value_uses_now() {
    let _p = wintz::pin_thread(ZoneSpec::Windows("Eastern Standard Time"));
    let time_only = 12 * wintz::TICKS_PER_HOUR;
    {
        let _n = wintz::pin_now(ticks_of(2024, 7, 15, 12, 0));
        assert_eq!(fmt("HH zzz", time_only, DateKind::Unspecified), "12 -04:00");
        // A date token first clears the rule: 0001-01-01 is standard time.
        assert_eq!(
            fmt("yyyy HH zzz", time_only, DateKind::Unspecified),
            "0001 12 -05:00"
        );
    }
    let _n = wintz::pin_now(ticks_of(2024, 1, 15, 12, 0));
    assert_eq!(fmt("HH zzz", time_only, DateKind::Unspecified), "12 -05:00");
}

/// The shell's zone setting reaches export, and a thread pin still wins over it.
#[test]
fn the_process_zone_setting_reaches_export() {
    wintz::set_process_zone(Some(ZoneSpec::Windows("India Standard Time")));
    assert_eq!(fmt("zzz", WINTER, DateKind::Unspecified), "+05:30");
    {
        let _p = wintz::pin_thread(ZoneSpec::Windows("GMT Standard Time"));
        assert_eq!(fmt("zzz", SUMMER, DateKind::Unspecified), "+01:00");
    }
    // "Adjust for daylight saving time automatically" off: a fixed offset at the base.
    let off = ZoneSpec::windows_dst_off("Pacific Standard Time").unwrap();
    wintz::set_process_zone(Some(off));
    assert_eq!(fmt("zzz", SUMMER, DateKind::Unspecified), "-08:00");
    wintz::set_process_zone(None);
}

/// A source whose rows carry a kind per cell, the way the engine hands over a mixed as-written
/// column (TIMEZONES 5.4, superseded: kinds are recomputed per record, not stored).
struct PerCell {
    cols: Vec<ExportColumn>,
    rows: Vec<(Vec<Value>, Vec<DateKind>)>,
    next: usize,
}

impl RowSource for PerCell {
    fn columns(&self) -> &[ExportColumn] {
        &self.cols
    }
    fn row_count(&self) -> u64 {
        self.rows.len() as u64
    }
    fn next_row(&mut self) -> Result<Option<&[Value]>, ExportError> {
        unreachable!("the writers call next_row_ex")
    }
    fn next_row_ex(&mut self) -> Result<Option<Row<'_>>, ExportError> {
        self.next += 1;
        Ok(self.rows.get(self.next - 1).map(|(v, k)| Row {
            values: v,
            outline_level: 0,
            styles: &[],
            kinds: k,
        }))
    }
}

fn percell_csv(rows: Vec<(Vec<Value>, Vec<DateKind>)>, col_kind: DateKind, fmt: &str) -> String {
    let mut c = ExportColumn::new("When", ColumnType::Ticks);
    c.date_format = Some(DateTimeFormat::parse(fmt));
    c.date_kind = col_kind;
    let mut src = PerCell {
        cols: vec![c],
        rows,
        next: 0,
    };
    let path = std::env::temp_dir().join(format!(
        "tle-percell-{}-{}.csv",
        std::process::id(),
        fmt.len()
    ));
    export_csv(&mut src, &path, ExportOptions::default()).unwrap();
    let text = String::from_utf8(std::fs::read(&path).unwrap()).unwrap();
    let _ = std::fs::remove_file(path);
    text.trim_start_matches('\u{feff}')
        .lines()
        .skip(1)
        .collect::<Vec<_>>()
        .join("|")
}

/// One as-written column holding UTC, offset (Local), and unspecified cells: `zzz` and `K` differ
/// per cell, and the column's own kind is used only for a row with no kinds.
#[test]
fn a_mixed_column_shows_each_cells_own_kind() {
    let _p = wintz::pin_thread(ZoneSpec::Windows("Pacific Standard Time"));
    let v = |t: i64| vec![Value::Ticks(Ticks(t))];
    let rows = vec![
        (v(WINTER), vec![DateKind::Utc]),
        (v(WINTER), vec![DateKind::Local]),
        (v(WINTER), vec![DateKind::Unspecified]),
        (v(SUMMER), vec![DateKind::Local]),
        (v(SUMMER), vec![]), // no kinds: the column's kind (Utc here)
    ];
    assert_eq!(
        percell_csv(rows, DateKind::Utc, "zzz K"),
        "+00:00 Z|-08:00 -08:00|-08:00 |-07:00 -07:00|+00:00 Z"
    );
}

/// TIMEZONES vectors: in the repeated hour of 2024-11-03 (US Eastern) a cell flagged as the
/// daylight copy shows the daylight offset under `zzz` and `K`; the same wall time as a plain
/// Local or Unspecified cell shows the standard offset.
#[test]
fn a_cell_in_the_ambiguous_hour_shows_the_daylight_offset() {
    let _p = wintz::pin_thread(ZoneSpec::Windows("Eastern Standard Time"));
    let rep = vec![Value::Ticks(Ticks(ticks_of(2024, 11, 3, 1, 30)))];
    let rows = vec![
        (rep.clone(), vec![DateKind::LocalAmbiguousDst]),
        (rep.clone(), vec![DateKind::Local]),
        (rep, vec![DateKind::Unspecified]),
    ];
    assert_eq!(
        percell_csv(rows, DateKind::Unspecified, "HH:mm zzz K"),
        "01:30 -04:00 -04:00|01:30 -05:00 -05:00|01:30 -05:00 "
    );
}

#[test]
fn xlsx_and_csv_reject_a_kinds_list_of_the_wrong_length() {
    let row = || {
        (
            vec![Value::Ticks(Ticks(WINTER))],
            vec![DateKind::Utc, DateKind::Utc],
        )
    };
    let path = std::env::temp_dir().join(format!("tle-badkinds-{}.xlsx", std::process::id()));
    let mk = || PerCell {
        cols: vec![ExportColumn::new("When", ColumnType::Ticks)],
        rows: vec![row()],
        next: 0,
    };
    assert!(matches!(
        export_xlsx(&mut mk(), &path, ExportOptions::default()),
        Err(ExportError::Source(_))
    ));
    assert!(matches!(
        export_csv(&mut mk(), &path, ExportOptions::default()),
        Err(ExportError::Source(_))
    ));
    let _ = std::fs::remove_file(path);
}
