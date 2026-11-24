// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Generator gates and determinism (M6 acceptance 1, 2, 6, 8).

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .unwrap()
}

#[test]
fn generator_is_deterministic_and_the_checked_in_files_match() {
    let (a, report) = super::generate(&root()).unwrap();
    let (b, _) = super::generate(&root()).unwrap();
    assert_eq!(a, b, "two runs differ");
    // Gates: 194 types, 222 header lines, 145/145, 190 layouts (generate fails otherwise).
    assert_eq!(report.types, 194);
    assert_eq!(
        (report.shared, report.hand_parsed, report.generic),
        (178, 15, 1)
    );
    assert_eq!(report.header_lines, 222);
    assert_eq!(
        (report.current_headers_matched, report.current_headers_total),
        (145, 145)
    );
    assert_eq!(report.layouts, 190);
    // What is committed is what the generator writes (CI's diff check).
    super::write_or_check(&root(), &a, true).unwrap();
}

/// A copy of the pinned snapshot in a scratch folder (never `third_party/`), with one source
/// file edited. Returns the generator's error.
fn fixture_error(name: &str, file: &str, edit: impl FnOnce(String) -> String) -> String {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let dest = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copy(&e.path(), &dest);
            } else {
                std::fs::copy(e.path(), dest).unwrap();
            }
        }
    }
    let scratch =
        std::env::temp_dir().join(format!("tle_gen_fixture_{}_{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    copy(&root().join(super::UPSTREAM), &scratch);
    let path = scratch.join(file);
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    let edited = edit(text.clone());
    assert_ne!(edited, text, "the fixture edit changed nothing");
    std::fs::write(&path, edited).unwrap();
    let result = super::generate_from(&root(), &scratch);
    let _ = std::fs::remove_dir_all(&scratch);
    match result {
        Ok(_) => panic!("the generator accepted the {name} fixture"),
        Err(e) => e,
    }
}

#[test]
fn a_partial_row_class_fails_naming_the_file_and_class() {
    let e = fixture_error("partial", "TLEFileTimelines/Timelines.cs", |t| {
        t.replace(
            "public class MacTimeData :",
            "public partial class MacTimeData :",
        )
    });
    assert_eq!(
        e,
        "TLEFileTimelines/Timelines.cs:770: class MacTimeData is partial; the generator reads one declaration and cannot merge the others"
    );
}

#[test]
fn a_base_class_on_a_row_class_fails_naming_the_file_and_class() {
    let e = fixture_error("base", "TLEFileEZTools/EZTools.cs", |t| {
        t.replace(
            "public class JData : IFileSpecData",
            "public class JData : RowBase, IFileSpecData",
        )
    });
    assert_eq!(
        e,
        "TLEFileEZTools/EZTools.cs:144: row class JData lists [\"RowBase\"] beyond IFileSpecData; a base class would contribute properties the generator does not read"
    );
}

#[test]
fn a_csvhelper_attribute_on_a_row_property_fails_naming_the_file_and_class() {
    for attr in ["[Name(\"other\")]", "[Index(3)]", "[Ignore]"] {
        let e = fixture_error("attribute", "TLEFileEZTools/EZTools.cs", |t| {
            t.replacen(
                "    public class JData : IFileSpecData\n    {\n        public string Name { get; set; }",
                &format!(
                    "    public class JData : IFileSpecData\n    {{\n        {attr}\n        public string Name {{ get; set; }}"
                ),
                1,
            )
        });
        assert_eq!(
            e,
            format!(
                "TLEFileEZTools/EZTools.cs:146: row class JData: property Name has the attribute {attr}; [Name], [Index], and [Ignore] change which header feeds a column and are not supported"
            )
        );
    }
}
