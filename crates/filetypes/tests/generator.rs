// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! The generated table's counts and the 145-header fixture (M6 acceptance 1, 2, 6, 8). The
//! generator's own gates and determinism test live in xtask (`filetype_gen::tests`).

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use timeline_reviewer_filetypes::model::{Family, LoaderKind};
use timeline_reviewer_filetypes::{FILE_TYPES, matcher};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

#[test]
fn table_counts_and_unique_guids() {
    assert_eq!(FILE_TYPES.len(), 194);
    let lines: usize = FILE_TYPES.iter().map(|d| d.exact_lines().count()).sum();
    assert_eq!(lines, 222);
    let guids: BTreeSet<&str> = FILE_TYPES.iter().map(|d| d.guid).collect();
    assert_eq!(guids.len(), 194);
    assert_eq!(
        FILE_TYPES
            .iter()
            .filter(|d| matches!(d.loader, LoaderKind::Shared(_)))
            .count(),
        178
    );
    assert_eq!(
        FILE_TYPES
            .iter()
            .filter(|d| matches!(d.loader, LoaderKind::HandParsed(_)))
            .count(),
        15
    );
    assert_eq!(
        FILE_TYPES
            .iter()
            .filter(|d| d.family == Family::GenericCsv)
            .count(),
        1
    );
    let fam = |f| FILE_TYPES.iter().filter(|d| d.family == f).count();
    // P-03: EZTools 144, Misc 35, Timelines 5, Microsoft 4, KAPE 3, TzWorks 2, Generic 1.
    assert_eq!(
        (
            fam(Family::EzTools),
            fam(Family::Misc),
            fam(Family::Timelines),
            fam(Family::Microsoft),
            fam(Family::Kape),
            fam(Family::TzWorks)
        ),
        (144, 35, 5, 4, 3, 2)
    );
}

#[test]
fn all_145_current_tool_headers_match_exactly_one_type() {
    let tsv = std::fs::read_to_string(
        root().join("third_party/TLEFilePlugins/TLEFile.Test/TestFiles/CurrentHeaders.tsv"),
    )
    .unwrap();
    let m = matcher::builtin();
    let mut n = 0;
    for l in tsv.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        n += 1;
        let header = l.splitn(3, '\t').nth(2).unwrap();
        let claimed: Vec<_> = FILE_TYPES
            .iter()
            .filter(|d| d.exact_lines().any(|h| h.eq_ignore_ascii_case(header)))
            .collect();
        assert_eq!(claimed.len(), 1, "{header}");
        assert_eq!(m.match_first_line(header).id, claimed[0].id);
        assert_ne!(m.match_first_line(header).family, Family::GenericCsv);
    }
    assert_eq!(n, 145);
}

#[test]
fn no_header_line_is_claimed_twice_and_headers_are_ascii() {
    let mut seen = BTreeSet::new();
    for d in FILE_TYPES {
        for h in d.exact_lines() {
            assert!(h.is_ascii(), "{}", d.id.0);
            assert!(seen.insert(h.to_lowercase()), "{h} claimed twice");
        }
    }
}

#[test]
fn bundled_layouts_are_byte_identical_to_the_originals() {
    // Q5 (rev 2.3): all 190, leftovers included.
    let src = root().join("third_party/TLEFilePlugins/Layouts/Default");
    let mut n = 0;
    for def in FILE_TYPES {
        let Some(bytes) = timeline_reviewer_filetypes::default_layout(def) else {
            continue;
        };
        let orig = std::fs::read(src.join(def.default_layout.unwrap())).unwrap();
        assert_eq!(bytes, &orig[..], "{}", def.id.0);
        n += 1;
    }
    assert_eq!(n, 190);
    // The leftovers are still there.
    let psort =
        timeline_reviewer_filetypes::default_layout(common::def("TLEFileTimelines.PsortTimeline"))
            .unwrap();
    assert!(
        String::from_utf8_lossy(psort)
            .contains("<property name=\"ActiveFilterString\">[Color] = 'WebHistory'</property>")
    );
    let mft =
        timeline_reviewer_filetypes::default_layout(common::def("TLEFileMisc.AnalyzeMft")).unwrap();
    assert!(
        String::from_utf8_lossy(mft).contains("<property name=\"FindFilterText\">a.exe</property>")
    );
    assert!(timeline_reviewer_filetypes::ACKNOWLEDGEMENTS.contains("byte-identical"));
    assert!(timeline_reviewer_filetypes::LICENSE_TLE_FILE_PLUGINS.contains("Eric R. Zimmerman"));
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn every_ported_rust_file_carries_the_mit_attribution() {
    let mut files = Vec::new();
    rust_files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    rust_files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"),
        &mut files,
    );
    assert!(files.len() > 25);
    for f in files {
        let head: String = std::fs::read_to_string(&f)
            .unwrap()
            .lines()
            .take(3)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            head.contains("Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt."),
            "{} lacks the attribution header",
            f.display()
        );
    }
}
