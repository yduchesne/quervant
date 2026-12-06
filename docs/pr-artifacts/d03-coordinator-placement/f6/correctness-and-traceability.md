# D03-F6 correctness and traceability

Status: **EXECUTED / PASS** at TESTED_F6 `46b30f4c1ed3dfd132bfb41bc1947de68618f2b6`.

Fixed manifest SHA-256 `8c78692389a6271a4e0e85856680ca0c3044d2a347d037138aa6ff3badd0ce84`; `D03_F6_LEDGER_PASS cases=220 all_markers=true`.

## Manifest
```text
A0-probe
A0-cleanup
A0-real-readiness
R01-repeat
R06-observer
R06-coord
R06-node
R06-cluster
R06-tls-no-client
R06-tls-ca
R06-tls-dns
R06-tls-untrusted
R06-tls-key
R06-resign
R06-denied-election
R06-successor
R06-original-report
R03-old
R03-successor
R03-restore
R03-stale
R03-join
R04-first
R04-term2
R04-survivor
R04-restart
R04-term3
R04-write
R02-config-noop
R02-placement
R02-B-Boot
R02-B-Ready
R02-C-Boot
R02-C-Ready
R02-B-duplicate
R02-B-digest
R02-B-lower
R02-B-early-release
R02-spare
R02-D-Boot
R02-D-wrong
R02-B-match
R02-C-match
R02-mark
R02-release
R02-remove
R02-reenable
R02-leave
R02-no-spare
R05-initial
R05-expiry
R05-inc2
R05-rename
R05-reset
R05-remove
R05-history
GUARD-positive
GUARD-M-mod
GUARD-M-value
GUARD-T-mod
GUARD-T-value
GUARD-S-mod
GUARD-S-value
GUARD-L-mod
GUARD-L-value
GUARD-L-lease
GUARD-E1-mod
GUARD-V1-mod
GUARD-V1-lease
GUARD-E2-absent
GUARD-V2-absent
GUARD-L-delete
GUARD-driver-race
GUARD-successor
GUARD-node-race
PIN-old
PIN-fresh
PIN-compaction
PIN-recovery
RUN-Conflict
RUN-SnapshotExpired
RUN-AmbiguousWrite
RUN-Unavailable
RUN-Deadline
RUN-LeaseUncertain
RUN-LeaseLost
RUN-NotLeader
RUN-fatal
RUN-cancel
ENDPOINT-reader
ENDPOINT-node
ENDPOINT-coord
TIME-absolute
TIME-proof
DROP-ownership
E-identities
E-profile
E-policy
E-endpoints
E-error-map
E-range-prefix-positive
E-range-prefix-invalid
E-range-headers
E-txn-count
E-txn-bytes
E-txn-presend
E-context-key
E-context-epoch-version
E-context-live-lease
E-context-live-version
E-context-live-create
E-context-no-epoch
E-context-future-inc
E-context-old-inc
E-bridge-lease
E-bridge-association
E-bridge-schema
E-cap-config
E-cap-mode
E-cap-manage
E-cap-scheduler
E-cap-term
E-cap-inc
E-cap-report
E-priority
E-pending
E-drain
E-report-prune
B-confirm-permission
B-confirm-late
B-presend-permission
B-presend-unavailable
B-presend-compacted
B-presend-deadline
CMD-Bootstrap-Delegate
CMD-Bootstrap-FalseAtR
CMD-Bootstrap-ErrorAfterInvoke
CMD-Bootstrap-ApplyThenError
CMD-Bootstrap-ApplyThenAtDeadline
CMD-Elect-Delegate
CMD-Elect-FalseAtR
CMD-Elect-ErrorAfterInvoke
CMD-Elect-ApplyThenError
CMD-Elect-ApplyThenAtDeadline
CMD-Configure-Delegate
CMD-Configure-FalseAtR
CMD-Configure-ErrorAfterInvoke
CMD-Configure-ApplyThenError
CMD-Configure-ApplyThenAtDeadline
CMD-Register-Delegate
CMD-Register-FalseAtR
CMD-Register-ErrorAfterInvoke
CMD-Register-ApplyThenError
CMD-Register-ApplyThenAtDeadline
CMD-Manage-Delegate
CMD-Manage-FalseAtR
CMD-Manage-ErrorAfterInvoke
CMD-Manage-ApplyThenError
CMD-Manage-ApplyThenAtDeadline
CMD-Scheduler-Delegate
CMD-Scheduler-FalseAtR
CMD-Scheduler-ErrorAfterInvoke
CMD-Scheduler-ApplyThenError
CMD-Scheduler-ApplyThenAtDeadline
CMD-Report-Delegate
CMD-Report-FalseAtR
CMD-Report-ErrorAfterInvoke
CMD-Report-ApplyThenError
CMD-Report-ApplyThenAtDeadline
CMD-SetMode-Delegate
CMD-SetMode-FalseAtR
CMD-SetMode-ErrorAfterInvoke
CMD-SetMode-ApplyThenError
CMD-SetMode-ApplyThenAtDeadline
CMD-Resign-Delegate
CMD-Resign-FalseAtR
CMD-Resign-ErrorAfterInvoke
CMD-Resign-ApplyThenError
CMD-Resign-ApplyThenAtDeadline
CMD-Leave-Delegate
CMD-Leave-FalseAtR
CMD-Leave-ErrorAfterInvoke
CMD-Leave-ApplyThenError
CMD-Leave-ApplyThenAtDeadline
REPLY-Elect-FalseAtRPlus1
REPLY-Elect-FalseAtRMinus1
REPLY-Elect-TrueAtR
REPLY-Elect-TrueAtRMinus1
REPLY-Elect-ForeignNative
REPLY-Elect-ZeroNative
REPLY-Elect-ZeroRevision
REPLY-Elect-InvalidResponse
REPLY-Elect-PermissionDenied
REPLY-Elect-DeadlineAfterInvoke
REPLY-Elect-LateFalseAtDeadline
REPLY-Elect-DelegateAtDMinus1
REPLY-SetMode-FalseAtRPlus1
REPLY-SetMode-FalseAtRMinus1
REPLY-SetMode-TrueAtR
REPLY-SetMode-TrueAtRMinus1
REPLY-SetMode-ForeignNative
REPLY-SetMode-ZeroNative
REPLY-SetMode-ZeroRevision
REPLY-SetMode-InvalidResponse
REPLY-SetMode-PermissionDenied
REPLY-SetMode-DeadlineAfterInvoke
REPLY-SetMode-LateFalseAtDeadline
REPLY-SetMode-DelegateAtDMinus1
REPLY-Report-FalseAtRPlus1
REPLY-Report-FalseAtRMinus1
REPLY-Report-TrueAtR
REPLY-Report-TrueAtRMinus1
REPLY-Report-ForeignNative
REPLY-Report-ZeroNative
REPLY-Report-ZeroRevision
REPLY-Report-InvalidResponse
REPLY-Report-PermissionDenied
REPLY-Report-DeadlineAfterInvoke
REPLY-Report-LateFalseAtDeadline
REPLY-Report-DelegateAtDMinus1
```

## Ledger (TSV)
```tsv
id	source_locator	expected	actual	focus_log_path	focus_log_sha256	status
A0-probe	marker=A0-probe	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
A0-cleanup	marker=A0-cleanup	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
A0-real-readiness	marker=A0-real-readiness	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R01-repeat	marker=R01-repeat	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-observer	marker=R06-observer	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-coord	marker=R06-coord	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-node	marker=R06-node	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-cluster	marker=R06-cluster	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-tls-no-client	marker=R06-tls-no-client	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-tls-ca	marker=R06-tls-ca	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-tls-dns	marker=R06-tls-dns	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-tls-untrusted	marker=R06-tls-untrusted	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-tls-key	marker=R06-tls-key	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-resign	marker=R06-resign	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-denied-election	marker=R06-denied-election	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-successor	marker=R06-successor	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R06-original-report	marker=R06-original-report	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R03-old	marker=R03-old	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R03-successor	marker=R03-successor	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R03-restore	marker=R03-restore	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R03-stale	marker=R03-stale	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R03-join	marker=R03-join	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R04-first	marker=R04-first	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R04-term2	marker=R04-term2	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R04-survivor	marker=R04-survivor	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R04-restart	marker=R04-restart	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R04-term3	marker=R04-term3	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R04-write	marker=R04-write	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-config-noop	marker=R02-config-noop	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-placement	marker=R02-placement	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-B-Boot	marker=R02-B-Boot	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-B-Ready	marker=R02-B-Ready	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-C-Boot	marker=R02-C-Boot	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-C-Ready	marker=R02-C-Ready	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-B-duplicate	marker=R02-B-duplicate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-B-digest	marker=R02-B-digest	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-B-lower	marker=R02-B-lower	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-B-early-release	marker=R02-B-early-release	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-spare	marker=R02-spare	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-D-Boot	marker=R02-D-Boot	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-D-wrong	marker=R02-D-wrong	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-B-match	marker=R02-B-match	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-C-match	marker=R02-C-match	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-mark	marker=R02-mark	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-release	marker=R02-release	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-remove	marker=R02-remove	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-reenable	marker=R02-reenable	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-leave	marker=R02-leave	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R02-no-spare	marker=R02-no-spare	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R05-initial	marker=R05-initial	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
R05-expiry	marker=R05-expiry	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
R05-inc2	marker=R05-inc2	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
R05-rename	marker=R05-rename	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R05-reset	marker=R05-reset	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
R05-remove	marker=R05-remove	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
R05-history	marker=R05-history	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-real.log	702ecc1f5c9ae5838bcf8754e102c5f1a89731849b9b16090f17e41f6af6e996	EXECUTED-PASS
GUARD-positive	marker=GUARD-positive	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-M-mod	marker=GUARD-M-mod	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-M-value	marker=GUARD-M-value	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-T-mod	marker=GUARD-T-mod	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-T-value	marker=GUARD-T-value	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-S-mod	marker=GUARD-S-mod	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-S-value	marker=GUARD-S-value	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-L-mod	marker=GUARD-L-mod	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-L-value	marker=GUARD-L-value	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-L-lease	marker=GUARD-L-lease	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-E1-mod	marker=GUARD-E1-mod	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-V1-mod	marker=GUARD-V1-mod	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-V1-lease	marker=GUARD-V1-lease	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-E2-absent	marker=GUARD-E2-absent	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-V2-absent	marker=GUARD-V2-absent	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-L-delete	marker=GUARD-L-delete	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-driver-race	marker=GUARD-driver-race	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-successor	marker=GUARD-successor	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
GUARD-node-race	marker=GUARD-node-race	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
PIN-old	marker=PIN-old	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
PIN-fresh	marker=PIN-fresh	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
PIN-compaction	marker=PIN-compaction	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
PIN-recovery	marker=PIN-recovery	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-Conflict	marker=RUN-Conflict	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-SnapshotExpired	marker=RUN-SnapshotExpired	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-AmbiguousWrite	marker=RUN-AmbiguousWrite	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-Unavailable	marker=RUN-Unavailable	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-Deadline	marker=RUN-Deadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-LeaseUncertain	marker=RUN-LeaseUncertain	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-LeaseLost	marker=RUN-LeaseLost	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-NotLeader	marker=RUN-NotLeader	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-fatal	marker=RUN-fatal	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
RUN-cancel	marker=RUN-cancel	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
ENDPOINT-reader	marker=ENDPOINT-reader	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
ENDPOINT-node	marker=ENDPOINT-node	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
ENDPOINT-coord	marker=ENDPOINT-coord	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
TIME-absolute	marker=TIME-absolute	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
TIME-proof	marker=TIME-proof	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
DROP-ownership	marker=DROP-ownership	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-identities	marker=E-identities	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-profile	marker=E-profile	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-policy	marker=E-policy	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-endpoints	marker=E-endpoints	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-error-map	marker=E-error-map	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-range-prefix-positive	marker=E-range-prefix-positive	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-range-prefix-invalid	marker=E-range-prefix-invalid	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-range-headers	marker=E-range-headers	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-txn-count	marker=E-txn-count	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-txn-bytes	marker=E-txn-bytes	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-txn-presend	marker=E-txn-presend	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-context-key	marker=E-context-key	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-context-epoch-version	marker=E-context-epoch-version	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-context-live-lease	marker=E-context-live-lease	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-context-live-version	marker=E-context-live-version	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-context-live-create	marker=E-context-live-create	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-context-no-epoch	marker=E-context-no-epoch	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-context-future-inc	marker=E-context-future-inc	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-context-old-inc	marker=E-context-old-inc	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-bridge-lease	marker=E-bridge-lease	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-bridge-association	marker=E-bridge-association	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-bridge-schema	marker=E-bridge-schema	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-cap-config	marker=E-cap-config	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-cap-mode	marker=E-cap-mode	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-cap-manage	marker=E-cap-manage	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-cap-scheduler	marker=E-cap-scheduler	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-cap-term	marker=E-cap-term	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-cap-inc	marker=E-cap-inc	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-cap-report	marker=E-cap-report	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-priority	marker=E-priority	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-pending	marker=E-pending	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-drain	marker=E-drain	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
E-report-prune	marker=E-report-prune	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
B-confirm-permission	marker=B-confirm-permission	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
B-confirm-late	marker=B-confirm-late	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
B-presend-permission	marker=B-presend-permission	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
B-presend-unavailable	marker=B-presend-unavailable	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
B-presend-compacted	marker=B-presend-compacted	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
B-presend-deadline	marker=B-presend-deadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Bootstrap-Delegate	marker=CMD-Bootstrap-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Bootstrap-FalseAtR	marker=CMD-Bootstrap-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Bootstrap-ErrorAfterInvoke	marker=CMD-Bootstrap-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Bootstrap-ApplyThenError	marker=CMD-Bootstrap-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Bootstrap-ApplyThenAtDeadline	marker=CMD-Bootstrap-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Elect-Delegate	marker=CMD-Elect-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Elect-FalseAtR	marker=CMD-Elect-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Elect-ErrorAfterInvoke	marker=CMD-Elect-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Elect-ApplyThenError	marker=CMD-Elect-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Elect-ApplyThenAtDeadline	marker=CMD-Elect-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Configure-Delegate	marker=CMD-Configure-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Configure-FalseAtR	marker=CMD-Configure-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Configure-ErrorAfterInvoke	marker=CMD-Configure-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Configure-ApplyThenError	marker=CMD-Configure-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Configure-ApplyThenAtDeadline	marker=CMD-Configure-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Register-Delegate	marker=CMD-Register-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Register-FalseAtR	marker=CMD-Register-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Register-ErrorAfterInvoke	marker=CMD-Register-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Register-ApplyThenError	marker=CMD-Register-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Register-ApplyThenAtDeadline	marker=CMD-Register-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Manage-Delegate	marker=CMD-Manage-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Manage-FalseAtR	marker=CMD-Manage-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Manage-ErrorAfterInvoke	marker=CMD-Manage-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Manage-ApplyThenError	marker=CMD-Manage-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Manage-ApplyThenAtDeadline	marker=CMD-Manage-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Scheduler-Delegate	marker=CMD-Scheduler-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Scheduler-FalseAtR	marker=CMD-Scheduler-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Scheduler-ErrorAfterInvoke	marker=CMD-Scheduler-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Scheduler-ApplyThenError	marker=CMD-Scheduler-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Scheduler-ApplyThenAtDeadline	marker=CMD-Scheduler-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Report-Delegate	marker=CMD-Report-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Report-FalseAtR	marker=CMD-Report-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Report-ErrorAfterInvoke	marker=CMD-Report-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Report-ApplyThenError	marker=CMD-Report-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Report-ApplyThenAtDeadline	marker=CMD-Report-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-SetMode-Delegate	marker=CMD-SetMode-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-SetMode-FalseAtR	marker=CMD-SetMode-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-SetMode-ErrorAfterInvoke	marker=CMD-SetMode-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-SetMode-ApplyThenError	marker=CMD-SetMode-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-SetMode-ApplyThenAtDeadline	marker=CMD-SetMode-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Resign-Delegate	marker=CMD-Resign-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Resign-FalseAtR	marker=CMD-Resign-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Resign-ErrorAfterInvoke	marker=CMD-Resign-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Resign-ApplyThenError	marker=CMD-Resign-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Resign-ApplyThenAtDeadline	marker=CMD-Resign-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Leave-Delegate	marker=CMD-Leave-Delegate	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Leave-FalseAtR	marker=CMD-Leave-FalseAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Leave-ErrorAfterInvoke	marker=CMD-Leave-ErrorAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Leave-ApplyThenError	marker=CMD-Leave-ApplyThenError	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
CMD-Leave-ApplyThenAtDeadline	marker=CMD-Leave-ApplyThenAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-FalseAtRPlus1	marker=REPLY-Elect-FalseAtRPlus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-FalseAtRMinus1	marker=REPLY-Elect-FalseAtRMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-TrueAtR	marker=REPLY-Elect-TrueAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-TrueAtRMinus1	marker=REPLY-Elect-TrueAtRMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-ForeignNative	marker=REPLY-Elect-ForeignNative	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-ZeroNative	marker=REPLY-Elect-ZeroNative	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-ZeroRevision	marker=REPLY-Elect-ZeroRevision	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-InvalidResponse	marker=REPLY-Elect-InvalidResponse	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-PermissionDenied	marker=REPLY-Elect-PermissionDenied	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-DeadlineAfterInvoke	marker=REPLY-Elect-DeadlineAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-LateFalseAtDeadline	marker=REPLY-Elect-LateFalseAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Elect-DelegateAtDMinus1	marker=REPLY-Elect-DelegateAtDMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-FalseAtRPlus1	marker=REPLY-SetMode-FalseAtRPlus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-FalseAtRMinus1	marker=REPLY-SetMode-FalseAtRMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-TrueAtR	marker=REPLY-SetMode-TrueAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-TrueAtRMinus1	marker=REPLY-SetMode-TrueAtRMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-ForeignNative	marker=REPLY-SetMode-ForeignNative	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-ZeroNative	marker=REPLY-SetMode-ZeroNative	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-ZeroRevision	marker=REPLY-SetMode-ZeroRevision	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-InvalidResponse	marker=REPLY-SetMode-InvalidResponse	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-PermissionDenied	marker=REPLY-SetMode-PermissionDenied	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-DeadlineAfterInvoke	marker=REPLY-SetMode-DeadlineAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-LateFalseAtDeadline	marker=REPLY-SetMode-LateFalseAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-SetMode-DelegateAtDMinus1	marker=REPLY-SetMode-DelegateAtDMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-FalseAtRPlus1	marker=REPLY-Report-FalseAtRPlus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-FalseAtRMinus1	marker=REPLY-Report-FalseAtRMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-TrueAtR	marker=REPLY-Report-TrueAtR	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-TrueAtRMinus1	marker=REPLY-Report-TrueAtRMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-ForeignNative	marker=REPLY-Report-ForeignNative	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-ZeroNative	marker=REPLY-Report-ZeroNative	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-ZeroRevision	marker=REPLY-Report-ZeroRevision	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-InvalidResponse	marker=REPLY-Report-InvalidResponse	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-PermissionDenied	marker=REPLY-Report-PermissionDenied	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-DeadlineAfterInvoke	marker=REPLY-Report-DeadlineAfterInvoke	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-LateFalseAtDeadline	marker=REPLY-Report-LateFalseAtDeadline	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
REPLY-Report-DelegateAtDMinus1	marker=REPLY-Report-DelegateAtDMinus1	fixed F6 expected	asserted marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	bd727f64bd8c13bae3423c7bf2137977225d07ae7f5a26f6e034ec38dc18d759	EXECUTED-PASS
```

## Counts

- Library 301, 0 failed; D03 real 6/20; D02 real 10/25; QA 108.
- Coverage 13343/14161 = 94.2236%.
- 85 prior D03 functions retained; production frozen.
