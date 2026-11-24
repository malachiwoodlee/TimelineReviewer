# Licenses of bundled and derived work

TimelineReviewer is MIT licensed (see `../LICENSE`). This folder holds the license texts of work
the project derives from, ports, or bundles. All of it ships in the app at
`Contents/Resources/Licenses/third-party/`. `../THIRD-PARTY-NOTICES.md` lists everything else
(generated from the lockfiles) and says where each of these applies.

| File | Applies to |
| --- | --- |
| `LICENSE-TimelineExplorer.txt` | Eric R. Zimmerman's Timeline Explorer distribution license (MIT). Covers the 190 default layouts that ship byte-identical to the distribution. |
| `LICENSE-TLEFilePlugins.txt` | EricZimmerman/TLEFilePlugins (MIT). Source of the file-type layer, which is ported from it; the vendored copy is `third_party/TLEFilePlugins`. |
| `LICENSE-Serilog.txt` | Serilog (Apache-2.0). `crates/core/src/serilog.rs` is derived from it and modified. |
| `LICENSE-CsvHelper.txt` | CsvHelper (MS-PL OR Apache-2.0, used under Apache-2.0). CSV parser and converter rules in `crates/ingest` and `crates/filetypes` are ported from it and modified. |
| `LICENSE-dotnet-runtime.txt` | dotnet/runtime (MIT). Time zone, number, and case-mapping algorithms are ported from it and modified. |
| `../src-tauri/icons/LICENSE.md` | App icon (CC BY-SA 3.0). The magnifying glass is by Franziska Sponsel (RRZE); the shipped icon is resized and placed on a green tile. |
| `duckdb/` | DuckDB (MIT) and the libraries bundled inside it (fetched at tag v1.5.6, the version `libduckdb-sys` 1.10506.1 builds). The `mbedtls` file offers Apache-2.0 or GPL-2.0-or-later; this project takes it under Apache-2.0. |

Not here on purpose:

- **ServiceStack.Text** is not bundled, linked, or copied. `crates/sessions` reproduces its measured behavior; the library's license terms are at <https://servicestack.net/terms>.
- **DevExpress** code and assemblies are never copied.

Other notices live next to the code they cover: `third_party/rust_xlsxwriter/` (MIT and Apache-2.0, with `PATCH.md`), `third_party/cldr/LICENSE` (Unicode-3.0), `third_party/tzdata/` (public domain), `third_party/TLEFilePlugins/LICENSE`.
