# D03-F6 commands and coverage

UTC 2026-12-06 at TESTED_F6 `51652d5f8d8b2ccb9af7de9b96911b7e54af7dc2`.

| Gate | Result |
|---|---|
| toolchain policy / protoc | PASS (1.98.1 / libprotoc 31.1) |
| fmt / Clippy `-D warnings` / rustdoc / shell | PASS |
| QA unittest | 108/108 |
| library list | 302 |
| D03 real / D02 real | 6 / 10 |

Merged coverage (fresh owned target):
`COVERAGE_PASS package=quervant-distributed lines=14161 covered=13370 percent=94.4142`.
D02 10 parents/25 children; D03 6 parents/20 members; validators exact.

| Artifact | SHA-256 |
|---|---|
| `f6-ordinary.log` | `2558423aa257eb859034bf61824d2407b0d8bec3d36e1fa172bf4211f53d0bda` |
| `f6-d02-real.log` | `5015f8faec7c8abca41b386390e649fbef6e3908c95481c05d370ffd8708c264` |
| `f6-d03-real.log` | `833c1cf3579b6b9d676cc24c77290d284f678efb330d593f8033960f455e1e72` |
| `f6-coverage-summary.json` | `04e23a5d747f2d45d6f6d6dcabe67eea20318861f69a634fc62b7b2901a9bc74` |
| `f6-coverage-lines.json` | `77379db77b04871d812c9930035611a18d48da495248247c76568cf7ed24301d` |
