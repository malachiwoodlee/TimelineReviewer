# Recorded reference outputs for session parsing

These JSON files are recorded reference outputs that `tests/servicestack.rs` replays against the
session reader and writer in `src/servicestack.rs`:

- `cases*.json`: the inputs (session file texts).
- `expected*.json`: what the reference JSON library read from each input.
- `writer_cases.json`, `writer_expected.json`: sessions and the exact text the reference writer produced.
- `known_divergent.json`: the malformed inputs where this implementation reads differently. The test pins this list exactly.

The tests read only these files. No library code is stored here.
