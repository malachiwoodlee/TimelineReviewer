# Unicode CLDR time zone files

Two files from the Unicode CLDR repository, unmodified. They map IANA time zone names to
Windows zone IDs for `crates/core/src/wintz.rs`.

| | |
|--|--|
| Source | https://github.com/unicode-org/cldr |
| Release tag | `release-49` (CLDR 49, published 2026-10-21), commit `96e54b273d2da4ec6fbad350ba19ff23fa24a588` |
| Fetched | 2026-11-18, from `https://raw.githubusercontent.com/unicode-org/cldr/release-49/<path>` |
| License | Unicode License v3 (`LICENSE`, the repository's license file at that tag; SPDX `Unicode-3.0`) |

## Files

| Path here | Path upstream | SHA-256 |
|--|--|--|
| `common/supplemental/windowsZones.xml` | `common/supplemental/windowsZones.xml` | `5f902f94106a396cb7774f0b0e1ca4dfecb686494045350c0b4935d378e3913b` |
| `common/bcp47/timezone.xml` | `common/bcp47/timezone.xml` | `1f63924aba623465ad487bc3452bdc269f01fa787477610f8f526e9ad25efcae` |
| `LICENSE` | `LICENSE` | `65eb33419e22a297550a811b5b535f5e532f9a7e0114b516c0ea18afd53c3804` |

`VERSION` holds the tag name. `cargo xtask gen-wintz` reads it for the header of the generated
file.

## Use

- `windowsZones.xml`: each `mapZone` row names a Windows zone ID, a territory, and the IANA
  zones in it. Territory `001` is the golden zone: the generator takes the zone's rules from
  that IANA zone.
- `timezone.xml`: the `alias` lists tie IANA names that mean one zone (`Asia/Calcutta` and
  `Asia/Kolkata`). macOS reports the newer name, CLDR's golden zones use the older one.

## Updating

1. Pick the new release tag. Fetch both files and `LICENSE` from that tag.
2. Update `VERSION`, the tag, the commit, and the hashes above.
3. Run `cargo xtask gen-wintz` and read the diff of `crates/core/src/wintz_data.rs`. A new
   Windows zone ID gets the default anchor year in `xtask/src/wintz_gen/anchor.rs`.
4. Run the `core` tests.
