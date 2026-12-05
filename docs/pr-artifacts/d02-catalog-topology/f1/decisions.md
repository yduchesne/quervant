# D02-F1 matrix decisions

| Rule | Trigger | Action |
|---|---|---|
| M02 | exactly the pre-recorded untracked `perf-06-b` path, untracked, not overwritten | left untouched; explicit `git add` paths only |
| M03 | START == planned, branch fast-forward no-op | adopt actual START |
| M07 | F-U03 view was admitted before the seeded record, and F-U10 surfaced a real codec misclassification | reordered the fixture to a correct literal expectation; fixed codec zero-identity classification to `CorruptMetadata` |
| M08 | F-U tests initially exposed a `InvalidInput` leak from persisted identity decode | narrow codec fix, no contract change |
