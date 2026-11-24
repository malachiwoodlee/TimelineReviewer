// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Claiming a file (SPEC §3.5.1, §3.5.2). TLE first tests three hard-coded
//! first-line prefixes, then takes the first plugin whose `ExpectedHeaders` holds the whole
//! first line (ignoring case), and falls back to Generic CSV.

use crate::generated::FILE_TYPES;
use crate::model::{Family, FileTypeDef, HeaderSignature};
use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

pub struct Matcher {
    types: &'static [FileTypeDef],
    /// Lowercased header line to the index of the type that claims it.
    exact: HashMap<String, usize>,
    /// (prefix, type index) in TLE's test order.
    prefixes: Vec<(&'static str, usize)>,
    generic: usize,
}

impl Matcher {
    pub fn new(types: &'static [FileTypeDef]) -> Self {
        let mut exact = HashMap::new();
        let mut prefixes = Vec::new();
        for (i, t) in types.iter().enumerate() {
            for s in t.signatures {
                match s {
                    HeaderSignature::ExactLine(l) => {
                        exact.entry(l.to_lowercase()).or_insert(i);
                    }
                    HeaderSignature::FirstLinePrefix(p) => prefixes.push((*p, i)),
                }
            }
        }
        let generic = types
            .iter()
            .position(|t| t.family == Family::GenericCsv)
            .expect("table holds Generic CSV");
        Self {
            types,
            exact,
            prefixes,
            generic,
        }
    }

    /// The type for a first line: BOM and trailing CR/LF stripped, prefixes first (ordinal),
    /// then the lowercased whole line, else Generic CSV.
    pub fn match_first_line(&self, line: &str) -> &'static FileTypeDef {
        let line = line
            .trim_start_matches('\u{feff}')
            .trim_end_matches(['\r', '\n']);
        for (p, i) in &self.prefixes {
            if line.starts_with(p) {
                return &self.types[*i];
            }
        }
        match self.exact.get(&line.to_lowercase()) {
            Some(i) => &self.types[*i],
            None => &self.types[self.generic],
        }
    }

    pub fn generic(&self) -> &'static FileTypeDef {
        &self.types[self.generic]
    }

    pub fn by_id(&self, id: &str) -> Option<&'static FileTypeDef> {
        self.types.iter().find(|t| t.id.0 == id)
    }
}

pub fn builtin() -> &'static Matcher {
    static M: OnceLock<Matcher> = OnceLock::new();
    M.get_or_init(|| Matcher::new(FILE_TYPES))
}

/// The encodings `StreamReader` detects from a byte order mark (`detectEncodingFromByteOrderMarks`),
/// with the byte count of the mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bom {
    None,
    Utf8,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Utf32Be,
}

/// .NET's `StreamReader.DetectEncoding`: FE FF is UTF-16 BE; FF FE is UTF-16 LE unless two zero
/// bytes follow (UTF-32 LE); EF BB BF is UTF-8; 00 00 FE FF is UTF-32 BE. Anything else keeps
/// the default, UTF-8.
pub fn detect_bom(b: &[u8]) -> (Bom, usize) {
    if b.len() < 2 {
        return (Bom::None, 0);
    }
    if b[0] == 0xFE && b[1] == 0xFF {
        (Bom::Utf16Be, 2)
    } else if b[0] == 0xFF && b[1] == 0xFE {
        if b.len() >= 4 && b[2] == 0 && b[3] == 0 {
            (Bom::Utf32Le, 4)
        } else {
            (Bom::Utf16Le, 2)
        }
    } else if b.len() >= 3 && b[0] == 0xEF && b[1] == 0xBB && b[2] == 0xBF {
        (Bom::Utf8, 3)
    } else if b.len() >= 4 && b[0] == 0 && b[1] == 0 && b[2] == 0xFE && b[3] == 0xFF {
        (Bom::Utf32Be, 4)
    } else {
        (Bom::None, 0)
    }
}

/// Decodes bytes in the detected encoding, with U+FFFD for what is invalid (a trailing partial
/// unit is dropped).
fn decode_with(enc: Bom, b: &[u8]) -> String {
    match enc {
        Bom::None | Bom::Utf8 => String::from_utf8_lossy(b).into_owned(),
        Bom::Utf16Le | Bom::Utf16Be => {
            let units = b.as_chunks::<2>().0.iter().map(|c| {
                if enc == Bom::Utf16Le {
                    u16::from_le_bytes(*c)
                } else {
                    u16::from_be_bytes(*c)
                }
            });
            char::decode_utf16(units)
                .map(|r| r.unwrap_or('\u{FFFD}'))
                .collect()
        }
        Bom::Utf32Le | Bom::Utf32Be => b
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                let v = if enc == Bom::Utf32Le {
                    u32::from_le_bytes(*c)
                } else {
                    u32::from_be_bytes(*c)
                };
                char::from_u32(v).unwrap_or('\u{FFFD}')
            })
            .collect(),
    }
}

/// The first line of a file as `File.ReadLines(path).First` reads it: the encoding comes
/// from the byte order mark (UTF-8 without one), the mark is dropped, and the line ends at the
/// first CR or LF. Invalid bytes become U+FFFD.
pub fn read_first_line(path: &str) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 64 * 1024];
    let n = f.read(&mut buf)?;
    buf.truncate(n);
    let (enc, skip) = detect_bom(&buf);
    let text = decode_with(enc, &buf[skip..]);
    let end = text.find(['\r', '\n']).unwrap_or(text.len());
    Ok(text[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_beat_headers_and_case_is_ignored() {
        let m = builtin();
        assert_eq!(
            m.match_first_line("(0.5) | C:\\x").id.0,
            "TLEFileMisc.DensityScout"
        );
        assert_eq!(
            m.match_first_line("pescan - something").id.0,
            "TLEFileTzWorks.PeScan"
        );
        assert_eq!(m.match_first_line("wisp - v1").id.0, "TLEFileTzWorks.Wisp");
        assert_eq!(m.match_first_line("PESCAN - x").family, Family::GenericCsv);
        let boot = m.match_first_line("\u{feff}ENTRYPOINT,signature,BytesPerSector,SectorsPerCluster,ClusterSize,ReservedSectors,TotalSectors,MftClusterBlockNumber,MftMirrClusterBlockNumber,MftEntrySize,IndexEntrySize,VolumeSerialNumberRaw,VolumeSerialNumber,VolumeSerialNumber32,VolumeSerialNumber32Reverse,SectorSignature,SourceFile\r\n");
        assert_eq!(boot.id.0, "TLEFileEZTools.Boot");
        assert_eq!(m.match_first_line("a,b,c").family, Family::GenericCsv);
    }

    const BOOT: &str = "EntryPoint,signature,BytesPerSector,SectorsPerCluster,ClusterSize,ReservedSectors,TotalSectors,MftClusterBlockNumber,MftMirrClusterBlockNumber,MftEntrySize,IndexEntrySize,VolumeSerialNumberRaw,VolumeSerialNumber,VolumeSerialNumber32,VolumeSerialNumber32Reverse,SectorSignature,SourceFile";

    fn temp_file(tag: &str, bytes: &[u8]) -> String {
        let p = std::env::temp_dir().join(format!("tle_matcher_{}_{tag}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn bom_detection_is_streamreaders() {
        assert_eq!(detect_bom(b"\xEF\xBB\xBFa"), (Bom::Utf8, 3));
        assert_eq!(detect_bom(b"\xFF\xFEa\0"), (Bom::Utf16Le, 2));
        assert_eq!(detect_bom(b"\xFE\xFF\0a"), (Bom::Utf16Be, 2));
        assert_eq!(detect_bom(b"\xFF\xFE\0\0"), (Bom::Utf32Le, 4));
        assert_eq!(detect_bom(b"\0\0\xFE\xFF"), (Bom::Utf32Be, 4));
        // FF FE with fewer than four bytes is UTF-16 LE, as in .NET.
        assert_eq!(detect_bom(b"\xFF\xFE"), (Bom::Utf16Le, 2));
        assert_eq!(detect_bom(b"a,b"), (Bom::None, 0));
        assert_eq!(detect_bom(b"a"), (Bom::None, 0));
    }

    #[test]
    fn a_utf16_or_utf32_file_matches_its_type() {
        let text = format!("{BOOT}\r\n1,2,3\r\n");
        let le: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        let u32le: Vec<u8> = [0xFF, 0xFE, 0, 0]
            .into_iter()
            .chain(text.chars().flat_map(|c| (c as u32).to_le_bytes()))
            .collect();
        let u32be: Vec<u8> = [0, 0, 0xFE, 0xFF]
            .into_iter()
            .chain(text.chars().flat_map(|c| (c as u32).to_be_bytes()))
            .collect();
        let utf8: Vec<u8> = [0xEF, 0xBB, 0xBF].into_iter().chain(text.bytes()).collect();
        for (tag, bytes) in [
            ("le", le),
            ("be", be),
            ("u32le", u32le),
            ("u32be", u32be),
            ("u8", utf8),
        ] {
            let path = temp_file(tag, &bytes);
            let line = read_first_line(&path).unwrap();
            assert_eq!(line, BOOT, "{tag}");
            assert_eq!(
                builtin().match_first_line(&line).id.0,
                "TLEFileEZTools.Boot",
                "{tag}"
            );
            let _ = std::fs::remove_file(path);
        }
    }
}
