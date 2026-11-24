//! Seeded data generators for benchmarks and fixtures (SPEC §4.6 "2M MFT file", M2 item 9).
//!
//! `GENERATOR_VERSION` goes into every benchmark JSON (SPEC §5 item 8). Version 1 was the M0 spike's
//! generator, whose timestamps landed near year 3600. Version 2 draws every
//! timestamp from 2005-01-01 to 2026-12-31. Version 3 writes MFTECmd's exact `$MFT` header (33
//! columns) so the file loads typed, and adds the EvtxECmd generator.

pub mod evtx;
pub mod l2t;
pub mod mft;
pub mod schema;
pub mod ticks;
pub mod xlsx;

pub const GENERATOR_VERSION: u32 = 3;

/// Excel's row limit, header included.
pub const XLSX_MAX_SHEET_ROWS: u64 = 1_048_576;

#[cfg(test)]
mod tests {
    use super::mft::{gen_row_base, generate};
    use super::schema::{COLS, Kind};
    use super::ticks::{TICKS_PER_DAY, days_since_year_1, parse_ts, year_of};
    use timeline_reviewer_ingest::scan::{ScanOptions, Scratch, record_range, scan};

    fn range_ticks() -> (i64, i64) {
        (
            days_since_year_1(2005, 1, 1) * TICKS_PER_DAY,
            days_since_year_1(2027, 1, 1) * TICKS_PER_DAY, // exclusive: all of 2026-12-31 is in
        )
    }

    /// Item 9: parse every timestamp column of a 10,000-row sample and check the range.
    #[test]
    fn timestamps_fall_between_2005_and_2026() {
        let mut buf = Vec::new();
        generate(&mut buf, 10_000, 42).unwrap();
        let s = scan(&buf, &ScanOptions::new(b',')).unwrap();
        assert_eq!(s.index.len(), 10_000);
        assert_eq!(s.header.len(), COLS.len());
        let ts_cols: Vec<usize> = COLS
            .iter()
            .enumerate()
            .filter(|(_, c)| c.1 == Kind::Ticks)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(ts_cols.len(), 8);
        let (lo, hi) = range_ticks();
        let mut sc = Scratch::new(b',');
        let (mut seen, mut empty) = (0u64, 0u64);
        let (mut min_y, mut max_y) = (i64::MAX, i64::MIN);
        for line in 1..=10_000u32 {
            let r = record_range(&s.index, buf.len(), line).unwrap();
            sc.parse(&buf[r]);
            assert_eq!(sc.nfields(), COLS.len(), "line {line}");
            for &c in &ts_cols {
                let f = sc.field(c);
                if f.is_empty() {
                    empty += 1; // some "0x30" columns are blank by design
                    continue;
                }
                let t = parse_ts(f).unwrap_or_else(|| {
                    panic!("line {line} col {c}: {:?}", String::from_utf8_lossy(f))
                });
                assert!(
                    (lo..hi).contains(&t),
                    "line {line} col {}: {}",
                    COLS[c].0,
                    String::from_utf8_lossy(f)
                );
                min_y = min_y.min(year_of(t));
                max_y = max_y.max(year_of(t));
                seen += 1;
            }
        }
        assert!(seen > 70_000, "seen {seen}, empty {empty}");
        // The sample spans the window instead of clustering at one end.
        assert!(min_y <= 2006 && max_y >= 2022, "years {min_y}..{max_y}");
    }

    /// The M0 spike's bug: its generator computed
    /// `(2005 * 365 + d) * TICKS_PER_DAY + 584_388 * TICKS_PER_DAY`. Ticks count from year 1, so
    /// adding 2005 years of days on top of the 584,388-day FILETIME offset (1601) landed near
    /// year 3600. This test reproduces the old arithmetic, shows it is out of range, and shows the
    /// fixed generator never produces such a date.
    #[test]
    fn m0_year_3600_bug_regression() {
        let old_base = |d: i64| (2005 * 365 + d) * TICKS_PER_DAY + 584_388 * TICKS_PER_DAY;
        for d in [0, 365, 5 * 365, 20 * 365] {
            let y = year_of(old_base(d));
            assert!((3500..3700).contains(&y), "old formula, day {d}: year {y}");
        }
        let (lo, hi) = range_ticks();
        let mut scratch = Vec::new();
        for seed in [0u64, 1, 42, u64::MAX] {
            for row in 1..=5_000u64 {
                scratch.clear();
                let base = gen_row_base(seed, row, &mut scratch);
                assert!(
                    (lo..hi).contains(&base),
                    "seed {seed} row {row}: year {}",
                    year_of(base)
                );
            }
        }
        // And through the whole pipeline: no 4-digit year above 2026 appears in the text.
        let mut buf = Vec::new();
        generate(&mut buf, 2_000, 7).unwrap();
        let s = String::from_utf8_lossy(&buf);
        for bad in ["3600-", "3599-", "3601-", "3602-", "2027-", "2100-"] {
            assert!(!s.contains(bad), "generated text holds {bad}");
        }
    }

    #[test]
    fn generator_is_deterministic_and_row_independent() {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        generate(&mut a, 25_000, 9).unwrap();
        generate(&mut b, 25_000, 9).unwrap();
        assert_eq!(a, b);
        let mut c = Vec::new();
        generate(&mut c, 25_000, 10).unwrap();
        assert_ne!(a, c);
    }

    #[test]
    fn scanner_and_generator_agree_on_records() {
        let mut buf = Vec::new();
        generate(&mut buf, 20_000, 7).unwrap();
        let s = scan(&buf, &ScanOptions::new(b',')).unwrap();
        assert_eq!(s.index.len(), 20_000);
        assert_eq!(s.ragged_rows, 0);
        let mut sc = Scratch::new(b',');
        for &i in &[1u32, 2, 5_000, 20_000] {
            sc.parse(&buf[record_range(&s.index, buf.len(), i).unwrap()]);
            assert_eq!(sc.field(0), i.to_string().as_bytes());
        }
        // Quoted-newline records exist and stay one record.
        assert!(
            buf.windows(11)
                .any(|w| w == b"ZoneId=3\nHo" || w == b"[ZoneTransf")
        );
    }

    /// The file loads typed: the matcher claims the generated header as the MFTECmd `$MFT` type
    /// (the header is the table's signature in MFTECmd's casing), and the type's loader accepts
    /// every row of a sample, quoted newlines included.
    #[test]
    fn mft_header_is_mftecmds_and_loads_typed() {
        use timeline_reviewer_filetypes::{
            loader::VecSink, matcher::builtin, model::HeaderSignature,
        };
        let mut buf = Vec::new();
        generate(&mut buf, 5_000, 3).unwrap();
        let first = String::from_utf8_lossy(&buf)
            .lines()
            .next()
            .unwrap()
            .to_string();
        let def = builtin().match_first_line(&first);
        assert_eq!(def.id.0, "TLEFileEZTools.MFT");
        let HeaderSignature::ExactLine(sig) = def.signatures[0] else {
            panic!("MFT signature is an exact line")
        };
        assert_eq!(first.to_lowercase(), sig);
        assert_eq!(first.split(',').count(), 33);
        assert_eq!(super::mft::header().trim_end(), first);
        typed_scan(&buf, &first, 5_000, &mut VecSink::default());
    }

    #[test]
    fn evtx_header_is_evtxecmds_and_loads_typed() {
        use timeline_reviewer_filetypes::{
            loader::VecSink, matcher::builtin, model::HeaderSignature,
        };
        let mut buf = Vec::new();
        super::evtx::generate(&mut buf, 5_000, 3).unwrap();
        let first = String::from_utf8_lossy(&buf)
            .lines()
            .next()
            .unwrap()
            .to_string();
        let def = builtin().match_first_line(&first);
        assert_eq!(def.id.0, "TLEFileEZTools.EvtxECmd");
        let HeaderSignature::ExactLine(sig) = def.signatures[0] else {
            panic!("EvtxECmd signature is an exact line")
        };
        assert_eq!(first, sig);
        assert_eq!(first.split(',').count(), 27);
        typed_scan(&buf, &first, 5_000, &mut VecSink::default());
        // Deterministic, and the timestamps stay in 2005..=2026.
        let mut b2 = Vec::new();
        super::evtx::generate(&mut b2, 5_000, 3).unwrap();
        assert_eq!(buf, b2);
        let text = String::from_utf8_lossy(&buf);
        for bad in ["2027-", "2100-", "3600-"] {
            assert!(
                !text
                    .lines()
                    .skip(1)
                    .any(|l| l.split(',').nth(2).unwrap().starts_with(bad))
            );
        }
        let years: Vec<i64> = text
            .lines()
            .skip(1)
            .map(|l| l.split(',').nth(2).unwrap()[..4].parse().unwrap())
            .collect();
        assert!(years.iter().all(|y| (2005..=2026).contains(y)));
        assert!(years.iter().min().unwrap() <= &2006 && years.iter().max().unwrap() >= &2025);
    }

    #[test]
    fn l2t_header_is_plasos_and_loads_typed() {
        use timeline_reviewer_filetypes::{loader::VecSink, matcher::builtin};
        let mut buf = Vec::new();
        super::l2t::generate(&mut buf, 5_000, 3).unwrap();
        let first = String::from_utf8_lossy(&buf)
            .lines()
            .next()
            .unwrap()
            .to_string();
        let def = builtin().match_first_line(&first);
        assert_eq!(def.id.0, "TLEFileTimelines.SuperTimeline");
        assert_eq!(first.split(',').count(), 17);
        typed_scan(&buf, &first, 5_000, &mut VecSink::default());
        let mut b2 = Vec::new();
        super::l2t::generate(&mut b2, 5_000, 3).unwrap();
        assert_eq!(buf, b2);
        // Dates are MM/dd/yyyy inside 2005..=2026.
        let text = String::from_utf8_lossy(&buf);
        for l in text.lines().skip(1) {
            let d = l.split(',').next().unwrap();
            let y: i64 = d[6..10].parse().unwrap();
            assert!((2005..=2026).contains(&y), "{d}");
            assert_eq!(&d[2..3], "/");
        }
    }

    fn typed_scan(
        buf: &[u8],
        first: &str,
        want: usize,
        sink: &mut timeline_reviewer_filetypes::loader::VecSink,
    ) {
        use timeline_reviewer_core::{RecordIndex, SourceFile};
        use timeline_reviewer_filetypes::{loader_for, matcher::builtin};
        let dir =
            std::env::temp_dir().join(format!("tle_bench_{}_{}", std::process::id(), buf.len()));
        std::fs::write(&dir, buf).unwrap();
        let def = builtin().match_first_line(first);
        // Shared-loader types and hand-parsed ones (SuperTimeline) both come through `loader_for`.
        let loader = loader_for(def, dir.to_str().unwrap(), first).unwrap();
        let mut index = RecordIndex::default();
        let src = SourceFile {
            path: dir.to_str().unwrap().to_string(),
            size: buf.len() as u64,
            mtime: 0,
        };
        loader.scan(&src, def, &mut index, sink).unwrap();
        let _ = std::fs::remove_file(dir);
        assert!(sink.0.is_empty(), "{:?}", sink.0);
        assert_eq!(index.len(), want);
    }
}
