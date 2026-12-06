# D03-F6 correctness and traceability

Status: **EXECUTED / PASS** at TESTED_F6 `2e9b4e6808def181916ea0d5f450e3614428830a`.

Fixed manifest SHA-256 `8c78692389a6271a4e0e85856680ca0c3044d2a347d037138aa6ff3badd0ce84`; `D03_F6_LEDGER_PASS cases=220`. Full manifest and ledger follow verbatim.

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
A0-probe	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
A0-cleanup	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
A0-real-readiness	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R01-repeat	reuse=d03_r01_atomic_bootstrap_and_leader_election span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-observer	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-coord	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-node	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-cluster	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-tls-no-client	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-tls-ca	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-tls-dns	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-tls-untrusted	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-tls-key	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-resign	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-denied-election	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-successor	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R06-original-report	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R03-old	reuse=d03_r03_client_partition_and_automatic_coordinator_failover span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R03-successor	reuse=d03_r03_client_partition_and_automatic_coordinator_failover span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R03-restore	reuse=d03_r03_client_partition_and_automatic_coordinator_failover span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R03-stale	reuse=d03_r03_client_partition_and_automatic_coordinator_failover span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R03-join	reuse=d03_r03_client_partition_and_automatic_coordinator_failover span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R04-first	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R04-term2	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R04-survivor	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R04-restart	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R04-term3	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R04-write	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-config-noop	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-placement	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-B-Boot	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-B-Ready	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-C-Boot	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-C-Ready	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-B-duplicate	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-B-digest	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-B-lower	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-B-early-release	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-spare	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-D-Boot	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-D-wrong	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-B-match	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-C-match	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-mark	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-release	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-remove	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-reenable	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-leave	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R02-no-spare	reuse=d03_r02_deterministic_placement_reports_and_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R05-initial	reuse=d03_r05_node_incarnation_schema_and_tombstone_reconcile span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R05-expiry	reuse=d03_r05_node_incarnation_schema_and_tombstone_reconcile span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R05-inc2	reuse=d03_r05_node_incarnation_schema_and_tombstone_reconcile span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R05-rename	reuse=d03_r05_node_incarnation_schema_and_tombstone_reconcile span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R05-reset	reuse=d03_r05_node_incarnation_schema_and_tombstone_reconcile span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R05-remove	reuse=d03_r05_node_incarnation_schema_and_tombstone_reconcile span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
R05-history	reuse=d03_r05_node_incarnation_schema_and_tombstone_reconcile span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-real.log	287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b	EXECUTED-PASS
GUARD-positive	marker=GUARD-positive test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-M-mod	marker=GUARD-M-mod test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-M-value	marker=GUARD-M-value test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-T-mod	marker=GUARD-T-mod test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-T-value	marker=GUARD-T-value test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-S-mod	marker=GUARD-S-mod test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-S-value	marker=GUARD-S-value test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-L-mod	marker=GUARD-L-mod test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-L-value	marker=GUARD-L-value test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-L-lease	marker=GUARD-L-lease test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-E1-mod	marker=GUARD-E1-mod test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-V1-mod	marker=GUARD-V1-mod test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-V1-lease	marker=GUARD-V1-lease test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-E2-absent	marker=GUARD-E2-absent test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-V2-absent	marker=GUARD-V2-absent test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-L-delete	marker=GUARD-L-delete test=d03_f3_u09_guard_isolation_and_pinning	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-driver-race	reuse=d03_u08_desired_fence_full_compare_set span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-successor	reuse=d03_f3_u09_guard_isolation_and_pinning span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
GUARD-node-race	reuse=d03_u09_registration_epoch_and_live_lease span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
PIN-old	reuse=d03_f3_u09_guard_isolation_and_pinning span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
PIN-fresh	reuse=d03_f3_u09_guard_isolation_and_pinning span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
PIN-compaction	reuse=d03_f3_u09_guard_isolation_and_pinning span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
PIN-recovery	reuse=d03_f3_u09_guard_isolation_and_pinning span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-Conflict	reuse=d03_f3_u01_run_actual_transient_paths span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-SnapshotExpired	reuse=d03_f3_u01_run_actual_transient_paths span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-AmbiguousWrite	reuse=d03_f3_u01_run_actual_transient_paths span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-Unavailable	reuse=d03_f3_u01_run_actual_transient_paths span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-Deadline	reuse=d03_f3_u01_run_actual_transient_paths span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-LeaseUncertain	reuse=d03_f3_u01_run_actual_transient_paths span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-LeaseLost	reuse=d03_f3_u01_run_actual_transient_paths span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-NotLeader	reuse=d03_f3_u01_run_actual_transient_paths span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-fatal	reuse=d03_f4_run_fatal_variants span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
RUN-cancel	reuse=d03_f3_u03_cancellation_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
ENDPOINT-reader	reuse=d03_f3_u02_endpoint_rotation_and_deadlines span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
ENDPOINT-node	reuse=d03_f3_u02_endpoint_rotation_and_deadlines span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
ENDPOINT-coord	reuse=d03_f3_u02_endpoint_rotation_and_deadlines span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
TIME-absolute	reuse=d03_f2_u02_all_deadline_boundaries span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
TIME-proof	reuse=d03_f2_u01_renewed_conflict_bound span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
DROP-ownership	reuse=d03_f3_u03_cancellation_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-identities	marker=E-identities test=d03_f6_constructors_and_error_map	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-profile	marker=E-profile test=d03_f6_constructors_and_error_map	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-policy	marker=E-policy test=d03_f6_constructors_and_error_map	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-endpoints	reuse=d03_u33_endpoint_and_error_provenance span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-error-map	marker=E-error-map test=d03_f6_constructors_and_error_map	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-range-prefix-positive	marker=E-range-prefix-positive test=d03_f6_range_prefix_and_headers	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-range-prefix-invalid	marker=E-range-prefix-invalid test=d03_f6_range_prefix_and_headers	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-range-headers	marker=E-range-headers test=d03_f6_range_prefix_and_headers	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-txn-count	reuse=d03_u34_control_txn_bounds_and_key_policy span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-txn-bytes	reuse=d03_u34_control_txn_bounds_and_key_policy span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-txn-presend	reuse=d03_u34_control_txn_bounds_and_key_policy span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-context-key	reuse=d03_f1_u09_control_context_and_codec span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-context-epoch-version	reuse=d03_f1_u09_control_context_and_codec span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-context-live-lease	reuse=d03_f1_u09_control_context_and_codec span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-context-live-version	reuse=d03_f1_u09_control_context_and_codec span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-context-live-create	reuse=d03_f1_u09_control_context_and_codec span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-context-no-epoch	reuse=d03_f1_u09_control_context_and_codec span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-context-future-inc	reuse=d03_f1_u09_control_context_and_codec span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-context-old-inc	reuse=d03_f1_u10_stale_observation_and_diagnostics span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-bridge-lease	reuse=d03_u35_bridge_uses_real_d02_validation span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-bridge-association	reuse=d03_u35_bridge_uses_real_d02_validation span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-bridge-schema	reuse=d03_u35_bridge_uses_real_d02_validation span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-cap-config	reuse=d03_f3_u10_remaining_caps span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-cap-mode	reuse=d03_f3_u10_remaining_caps span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-cap-manage	reuse=d03_f3_u10_remaining_caps span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-cap-scheduler	reuse=d03_f3_u10_remaining_caps span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-cap-term	reuse=d03_u05_stale_leader_fence_and_term_exhaustion span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-cap-inc	reuse=d03_f1_u08_state_revision_and_term_caps span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-cap-report	reuse=d03_f3_u10_remaining_caps span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-priority	reuse=d03_u24_priority_and_stickiness span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-pending	reuse=d03_u21_bootstrap_pending_budget span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-drain	reuse=d03_u25_activate_before_drain span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
E-report-prune	reuse=d03_f2_u04_record_context_and_pruning span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
B-confirm-permission	marker=B-confirm-permission test=d03_f6_bootstrap_confirmation_and_presend	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
B-confirm-late	marker=B-confirm-late test=d03_f6_bootstrap_confirmation_and_presend	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
B-presend-permission	marker=B-presend-permission test=d03_f6_bootstrap_confirmation_and_presend	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
B-presend-unavailable	marker=B-presend-unavailable test=d03_f6_bootstrap_confirmation_and_presend	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
B-presend-compacted	marker=B-presend-compacted test=d03_f6_bootstrap_confirmation_and_presend	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
B-presend-deadline	marker=B-presend-deadline test=d03_f6_bootstrap_confirmation_and_presend	fixed F6 case expected result	asserted with marker	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Bootstrap-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Bootstrap-FalseAtR	reuse=d03_f3_u08_bootstrap_elect_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Bootstrap-ErrorAfterInvoke	reuse=d03_f3_u08_bootstrap_elect_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Bootstrap-ApplyThenError	reuse=d03_f3_u08_bootstrap_elect_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Bootstrap-ApplyThenAtDeadline	reuse=d03_f3_u08_bootstrap_elect_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Elect-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Elect-FalseAtR	reuse=d03_f3_u08_bootstrap_elect_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Elect-ErrorAfterInvoke	reuse=d03_f3_u08_bootstrap_elect_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Elect-ApplyThenError	reuse=d03_f3_u08_bootstrap_elect_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Elect-ApplyThenAtDeadline	reuse=d03_f3_u08_bootstrap_elect_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Configure-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Configure-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Configure-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Configure-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Configure-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Register-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Register-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Register-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Register-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Register-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Manage-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Manage-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Manage-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Manage-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Manage-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Scheduler-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Scheduler-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Scheduler-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Scheduler-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Scheduler-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Report-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Report-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Report-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Report-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Report-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-SetMode-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-SetMode-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-SetMode-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-SetMode-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-SetMode-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Resign-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Resign-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Resign-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Resign-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Resign-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Leave-Delegate	reuse=d03_f4_cmd_literal_specs span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Leave-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Leave-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Leave-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
CMD-Leave-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-FalseAtRPlus1	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-FalseAtRMinus1	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-TrueAtR	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-TrueAtRMinus1	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-ForeignNative	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-ZeroNative	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-ZeroRevision	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-InvalidResponse	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-PermissionDenied	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-DeadlineAfterInvoke	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-LateFalseAtDeadline	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Elect-DelegateAtDMinus1	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-FalseAtRPlus1	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-FalseAtRMinus1	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-TrueAtR	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-TrueAtRMinus1	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-ForeignNative	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-ZeroNative	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-ZeroRevision	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-InvalidResponse	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-PermissionDenied	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-DeadlineAfterInvoke	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-LateFalseAtDeadline	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-SetMode-DelegateAtDMinus1	reuse=d03_f3_u08_extended_reply_matrix span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-FalseAtRPlus1	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-FalseAtRMinus1	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-TrueAtR	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-TrueAtRMinus1	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-ForeignNative	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-ZeroNative	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-ZeroRevision	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-InvalidResponse	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-PermissionDenied	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-DeadlineAfterInvoke	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-LateFalseAtDeadline	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
REPLY-Report-DelegateAtDMinus1	reuse=d03_f4_reply_matrix_elect_and_report span=asserted	fixed F6 case expected result	asserted in focused parent	/tmp/quervant-d03f6.XmOADo/f6-lib.log	ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03	EXECUTED-PASS
```

## Counts

- Library: 290 registered/executed, 0 failed, 0 ignored.
- D03 real: 6/6, 20 READY+REAP; D02 real: 10/10, 25 READY+REAP; QA 108/108.
- Coverage: 13328/14161 = 94.1176%.
- All 85 prior D03 function names retained; production frozen versus START.
