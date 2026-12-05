# D01-F1 decision log (plan §12 matrix)

Source `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` (tree `afeb2e24d81056ff2ebc937abdecb2037849f848`), previous head `26b65672166f6602e82f08ec4823db00d3d71271`, base `42cee207737f6c6f3680e90615fbda71bfaa93a3`.

| ID | Trigger (observed) | Action taken | Prohibited alternative avoided | Gate impact |
|---|---|---|---|---|
| P0 | Branch clean, `START` == remote head, `BASE` ancestor, PR #148 OPEN/non-draft | Proceeded with no rebase, no new branch/PR, PR state preserved | Force-push, duplicate PR, draft-state change | Identities recorded in `preflight.md` |
| M03 | Prescribed generic seam needed a `Stream` bound; pinned `Streaming<T>` is `Unpin` | Used `S: Stream<Item = Result<wire::ProbeFrame, Status>> + Unpin` directly; the `Pin<Box<S>>` fallback was unnecessary | Inventing a transport abstraction | `ProbeReaderCore<S>` |
| M04 | Pinned Tokio/Tonic/Tracing source all available and semantics confirm the design | Proceeded; no architectural change | Alternate TLS/transport, fake EOF, later-bound validation | P0 proof table |
| M06 | Two F1 tests initially asserted the wrong thing (a helper that canonicalizes `enabled`; a reused paused clock base) | Corrected the test stimuli/expectations, not the production contract; recorded the failed attempts | Treating zero/wrong selection as pass, weakening assertions | `f1_c18`, `f1_c20` |
| M10 | Trace collector emitted the event message unquoted, breaking `name=value` parsing | Quoted whitespace-bearing values in the **test collector** only; production field values unchanged | Changing production log content, unbounded capture, substring-only checks | `f1_n05` passes |
| M13 | Clippy rejected `drop(Pin<&mut F>)` (does not cancel) and `.err().expect()` patterns | Replaced with `Box::pin` so dropping the future really cancels the source; used `match`/`expect_err` | An `#[allow]`, or keeping a test that does not cancel | QF02 clean, `f1_c24`/`f1_n02` valid |
| M16 | QF05 returned `scope=FULL`, `reason=LOCK_UNPROVEN` for the whole-PR delta | Accepted `FULL`; no classifier/workflow change; hosted runs all selected jobs | Editing `tests/qa`, forcing RPC scope, splitting the PR | QF05 + HF |
| M17 | RustSec: two pre-existing advisories (`time 0.3.45`, `url 2.5.8`); lock byte-identical to START | Preserved the documented maintenance follow-up; no upgrade, no new affected API use | Running `cargo update` or waiving silently | QF01 |
| D17/M15 | Evidence-only F1 report after `TESTED_F1` | Artifact Markdown only; executable inputs proven unchanged by diff | Re-running package gates for docs, or labelling source changes as evidence | `FINAL_F1` proof |

No M01/M02/M05/M08/M09/M19 stop was reached. No architecture, dependency, scope or
threshold decision was required.
