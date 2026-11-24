# IANA time zone database

The data files of one tzdata release, unmodified, for `cargo xtask gen-wintz`
The generated rules in `crates/core/src/wintz_data.rs`
come from these files, so results never depend on the host's macOS tz version.

| | |
|--|--|
| Source | https://data.iana.org/time-zones/releases/tzdata2026f.tar.gz |
| Release | `2026f` (the `version` file) |
| Tarball SHA-256 | `01b4a91cec5167ed48c11e8ab78f2048cead78ce94b0cafcad0ae8c5a3044d3d` |
| Fetched | 2026-11-18 |
| License | Public domain (`LICENSE`, as shipped in the tarball) |

## Files kept

`africa antarctica asia australasia europe northamerica southamerica etcetera backward` (the
zone and rule data, `backward` holds the legacy names), `ziguard.awk` (the converter to rearguard
form), `version`, `LICENSE`, `README`. Nothing else from the tarball is needed.

## How the generator reads them

1. Each data file runs through `awk -v DATAFORM=rearguard -f ziguard.awk`. The rearguard form
   keeps DST saves positive, the way Windows models them. The main form uses negative saves for
   Dublin, Casablanca, and Windhoek.
2. `zic -b fat` compiles the result into TZif files in a temporary directory. Fat output holds
   explicit transitions through 2037 and a POSIX footer rule after that.
3. The generator reads the transitions and the footer of each Windows zone's golden IANA zone.

The generator needs `zic` and `awk` on the path (macOS ships both), or `--zic <path>`. The
output was produced with the system `zic` 2022g. The tzdata source is compiled with that older
`zic` without trouble; a newer one should give the same transitions.

## Updating

1. Download the new `tzdata<version>.tar.gz` from the release directory and record its SHA-256.
2. Replace the files listed above and update this table.
3. Run `cargo xtask gen-wintz` and read the diff of `crates/core/src/wintz_data.rs`. A zone
   that gains a year with more than two transitions lands in `UNREPRESENTABLE`.
4. Run the `core` tests.
