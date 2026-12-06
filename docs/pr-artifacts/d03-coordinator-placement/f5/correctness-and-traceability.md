# D03-F5 correctness and traceability

Status: **EXECUTED / PASS** at TESTED_F5 `49e5d34cec4a5f701393b36eb6ac783c67ca3a1c`.

Objective checker: `D03_F5_LEDGER_PASS cases=152` on the external manifest and ledger. The full manifest and ledger follow verbatim; every row carries an exact locator, expected/actual result, focus log path and SHA-256, and EXECUTED-PASS status.

## Manifest
```text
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
CMD-Register-Delegate
CMD-Register-FalseAtR
CMD-Register-ErrorAfterInvoke
CMD-Register-ApplyThenError
CMD-Register-ApplyThenAtDeadline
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
CMD-SetMode-FalseAtR-own
CMD-Manage-ApplyThenError-own
CMD-Configure-ErrorAfterInvoke-own
CMD-Resign-ApplyThenError-own
CMD-Leave-ErrorAfterInvoke-own
CMD-Register-ApplyThenError-own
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
RESTORE-U02
RESTORE-U03
RESTORE-U04
RACE-positive-replay
RACE-M-mod
RACE-M-value
RACE-T-mod
RACE-T-value
RACE-S-mod
RACE-S-value
RACE-L-deleted
RACE-L-value
RACE-L-lease
RACE-E1-mod
RACE-V1-mod
RACE-V1-lease
RACE-E2-absent
RACE-V2-absent
PIN-old
PIN-fresh
PIN-compaction
RUN-eight-transients
RUN-fatal-variants
RUN-endpoints
RUN-cancellation
TRACE-committed-fields
TRACE-loss-outcomes
U02-all-kind
U02-record-context
U02-body
U15-context
U14-store-range
U34-txn
U35-bridge
U17-inventory
U10-caps
U10-report
U11-report
U12-report
U19-candidates
U20-resources
U22-ties
U23-oracle
U24-priority
U25-drain
U26-lease
U27-stale
U01-bounds
U33-endpoints
R01
R02
R03
R04
R05
R06
R06-mismatch
A01-probe
A02-restart
A03-drain
A04-owned-run
```

## Ledger (TSV)
```tsv
id	source_locator	expected	actual	focus_log_path	focus_log_sha256	status
CMD-Bootstrap-Delegate	reuse=d03_f4_cmd_literal_specs	Bootstrap Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Bootstrap-FalseAtR	reuse=d03_f3_u08_bootstrap_elect_outcomes	Bootstrap FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Bootstrap-ErrorAfterInvoke	reuse=d03_f3_u08_bootstrap_elect_outcomes	Bootstrap ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Bootstrap-ApplyThenError	reuse=d03_f3_u08_bootstrap_elect_outcomes	Bootstrap ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Bootstrap-ApplyThenAtDeadline	reuse=d03_f3_u08_bootstrap_elect_outcomes	Bootstrap ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Elect-Delegate	reuse=d03_f4_cmd_literal_specs	Elect Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Elect-FalseAtR	reuse=d03_f3_u08_bootstrap_elect_outcomes	Elect FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Elect-ErrorAfterInvoke	reuse=d03_f3_u08_bootstrap_elect_outcomes	Elect ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Elect-ApplyThenError	reuse=d03_f3_u08_bootstrap_elect_outcomes	Elect ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Elect-ApplyThenAtDeadline	reuse=d03_f3_u08_bootstrap_elect_outcomes	Elect ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Configure-Delegate	reuse=d03_f4_cmd_literal_specs	Configure Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Configure-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes	Configure FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Configure-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes	Configure ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Configure-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes	Configure ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Configure-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes	Configure ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Manage-Delegate	reuse=d03_f4_cmd_literal_specs	Manage Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Manage-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes	Manage FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Manage-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes	Manage ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Manage-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes	Manage ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Manage-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes	Manage ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Scheduler-Delegate	reuse=d03_f4_cmd_literal_specs	Scheduler Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Scheduler-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes	Scheduler FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Scheduler-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes	Scheduler ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Scheduler-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes	Scheduler ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Scheduler-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes	Scheduler ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Register-Delegate	reuse=d03_f4_cmd_literal_specs	Register Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Register-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes	Register FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Register-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes	Register ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Register-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes	Register ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Register-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes	Register ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Report-Delegate	reuse=d03_f4_cmd_literal_specs	Report Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Report-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes	Report FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Report-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes	Report ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Report-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes	Report ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Report-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes	Report ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-SetMode-Delegate	reuse=d03_f4_cmd_literal_specs	SetMode Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-SetMode-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes	SetMode FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-SetMode-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes	SetMode ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-SetMode-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes	SetMode ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-SetMode-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes	SetMode ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Resign-Delegate	reuse=d03_f4_cmd_literal_specs	Resign Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Resign-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes	Resign FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Resign-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes	Resign ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Resign-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes	Resign ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Resign-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes	Resign ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Leave-Delegate	reuse=d03_f4_cmd_literal_specs	Leave Delegate typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Leave-FalseAtR	reuse=d03_f3_u08_remaining_command_outcomes	Leave FalseAtR typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Leave-ErrorAfterInvoke	reuse=d03_f3_u08_remaining_command_outcomes	Leave ErrorAfterInvoke typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Leave-ApplyThenError	reuse=d03_f3_u08_remaining_command_outcomes	Leave ApplyThenError typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Leave-ApplyThenAtDeadline	reuse=d03_f3_u08_remaining_command_outcomes	Leave ApplyThenAtDeadline typed outcome and full image	matches asserted outcome	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-SetMode-FalseAtR-own	marker=CMD-SetMode-FalseAtR-own test=d03_f5_command_ownership	same-handle ownership after outcome	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Manage-ApplyThenError-own	marker=CMD-Manage-ApplyThenError-own test=d03_f5_command_ownership	same-handle ownership after outcome	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Configure-ErrorAfterInvoke-own	marker=CMD-Configure-ErrorAfterInvoke-own test=d03_f5_command_ownership	same-handle ownership after outcome	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Resign-ApplyThenError-own	marker=CMD-Resign-ApplyThenError-own test=d03_f5_ownership_resign_leave_register	same-handle ownership after outcome	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Leave-ErrorAfterInvoke-own	marker=CMD-Leave-ErrorAfterInvoke-own test=d03_f5_ownership_resign_leave_register	same-handle ownership after outcome	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
CMD-Register-ApplyThenError-own	marker=CMD-Register-ApplyThenError-own test=d03_f5_ownership_resign_leave_register	same-handle ownership after outcome	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-FalseAtRPlus1	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply FalseAtRPlus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-FalseAtRMinus1	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply FalseAtRMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-TrueAtR	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply TrueAtR	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-TrueAtRMinus1	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply TrueAtRMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-ForeignNative	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply ForeignNative	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-ZeroNative	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply ZeroNative	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-ZeroRevision	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply ZeroRevision	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-InvalidResponse	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply InvalidResponse	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-PermissionDenied	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply PermissionDenied	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-DeadlineAfterInvoke	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply DeadlineAfterInvoke	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-LateFalseAtDeadline	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply LateFalseAtDeadline	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-SetMode-DelegateAtDMinus1	reuse=d03_f3_u08_extended_reply_matrix	SetMode reply DelegateAtDMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-FalseAtRPlus1	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply FalseAtRPlus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-FalseAtRMinus1	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply FalseAtRMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-TrueAtR	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply TrueAtR	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-TrueAtRMinus1	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply TrueAtRMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-ForeignNative	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply ForeignNative	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-ZeroNative	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply ZeroNative	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-ZeroRevision	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply ZeroRevision	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-InvalidResponse	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply InvalidResponse	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-PermissionDenied	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply PermissionDenied	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-DeadlineAfterInvoke	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply DeadlineAfterInvoke	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-LateFalseAtDeadline	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply LateFalseAtDeadline	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Elect-DelegateAtDMinus1	reuse=d03_f4_reply_matrix_elect_and_report	Elect reply DelegateAtDMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-FalseAtRPlus1	reuse=d03_f4_reply_matrix_elect_and_report	Report reply FalseAtRPlus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-FalseAtRMinus1	reuse=d03_f4_reply_matrix_elect_and_report	Report reply FalseAtRMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-TrueAtR	reuse=d03_f4_reply_matrix_elect_and_report	Report reply TrueAtR	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-TrueAtRMinus1	reuse=d03_f4_reply_matrix_elect_and_report	Report reply TrueAtRMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-ForeignNative	reuse=d03_f4_reply_matrix_elect_and_report	Report reply ForeignNative	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-ZeroNative	reuse=d03_f4_reply_matrix_elect_and_report	Report reply ZeroNative	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-ZeroRevision	reuse=d03_f4_reply_matrix_elect_and_report	Report reply ZeroRevision	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-InvalidResponse	reuse=d03_f4_reply_matrix_elect_and_report	Report reply InvalidResponse	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-PermissionDenied	reuse=d03_f4_reply_matrix_elect_and_report	Report reply PermissionDenied	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-DeadlineAfterInvoke	reuse=d03_f4_reply_matrix_elect_and_report	Report reply DeadlineAfterInvoke	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-LateFalseAtDeadline	reuse=d03_f4_reply_matrix_elect_and_report	Report reply LateFalseAtDeadline	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
REPLY-Report-DelegateAtDMinus1	reuse=d03_f4_reply_matrix_elect_and_report	Report reply DelegateAtDMinus1	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RESTORE-U02	reuse=d03_f2_u02_all_deadline_boundaries	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RESTORE-U03	reuse=d03_f2_u03_owned_cancellation_and_trace	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RESTORE-U04	reuse=d03_f2_u04_record_context_and_pruning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-positive-replay	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-M-mod	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-M-value	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-T-mod	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-T-value	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-S-mod	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-S-value	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-L-deleted	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-L-value	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-L-lease	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-E1-mod	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-V1-mod	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-V1-lease	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-E2-absent	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RACE-V2-absent	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
PIN-old	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
PIN-fresh	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
PIN-compaction	reuse=d03_f3_u09_guard_isolation_and_pinning	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RUN-eight-transients	reuse=d03_f3_u01_run_actual_transient_paths	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RUN-fatal-variants	reuse=d03_f4_run_fatal_variants	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RUN-endpoints	reuse=d03_f3_u02_endpoint_rotation_and_deadlines	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
RUN-cancellation	reuse=d03_f3_u03_cancellation_matrix	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
TRACE-committed-fields	reuse=d03_trace_redaction_and_outcomes	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
TRACE-loss-outcomes	reuse=d03_f3_t01_telemetry_loss_outcomes	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U02-all-kind	reuse=d03_f3_u02_all_kind_corruption	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U02-record-context	reuse=d03_f4_record_context_negatives	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U02-body	reuse=d03_u02_literal_codec_and_corruption	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U15-context	reuse=d03_u15_control_record_relationships	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U14-store-range	reuse=d03_f2_u05_store_range_admission	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U34-txn	reuse=d03_u34_control_txn_bounds_and_key_policy	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U35-bridge	reuse=d03_u35_bridge_uses_real_d02_validation	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U17-inventory	reuse=d03_f3_u17_managed_inventory_cap	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U10-caps	reuse=d03_f3_u10_remaining_caps	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U10-report	reuse=d03_u10_report_phase_matrix	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U11-report	reuse=d03_u11_report_phase_matrix	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U12-report	reuse=d03_u12_corrupt_live_record_fails_closed	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U19-candidates	reuse=d03_u19_candidate_role_format_and_domain	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U20-resources	reuse=d03_u20_resource_and_domain_constraints	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U22-ties	reuse=d03_u22_deterministic_candidate_ties	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U23-oracle	reuse=d03_u23_finite_small_scheduler_oracle	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U24-priority	reuse=d03_u24_priority_and_stickiness	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U25-drain	reuse=d03_u25_activate_before_drain	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U26-lease	reuse=d03_u26_drain_cancellation_and_writer_intent	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U27-stale	reuse=d03_u27_membership_and_stale_observations	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U01-bounds	reuse=d03_u01_identity_profile_policy_bounds	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
U33-endpoints	reuse=d03_u33_endpoint_and_error_provenance	prescribed unit case	asserted	/tmp/quervant-d03f5/f5-lib.log	87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1	EXECUTED-PASS
R01	reuse=d03_r01_atomic_bootstrap_and_leader_election	real parent transitions and reaps	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
R02	reuse=d03_r02_deterministic_placement_reports_and_drain	real parent transitions and reaps	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
R03	reuse=d03_r03_client_partition_and_automatic_coordinator_failover	real parent transitions and reaps	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
R04	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery	real parent transitions and reaps	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
R05	reuse=d03_r05_node_incarnation_schema_and_tombstone_reconcile	real parent transitions and reaps	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
R06	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster	real parent transitions and reaps	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
R06-mismatch	reuse=d03_r06_scoped_mtls_rbac_and_wrong_cluster	raw tls config + product CorruptMetadata	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
A01-probe	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery	typed probe/agreement	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
A02-restart	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery	one restart budget	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
A03-drain	reuse=d03_r04_real_raft_member_failure_quorum_loss_and_recovery	owned drains	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
A04-owned-run	reuse=d03_r03_client_partition_and_automatic_coordinator_failover	owned R03 task/proxy	asserted	/tmp/quervant-d03f5/f5-real.log	ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e	EXECUTED-PASS
```

## Counts

- Library: 287 registered/executed, 0 failed, 0 ignored.
- D03 real: 6/6, 20 READY+REAP; D02 real: 10/10, 25 READY+REAP; QA 108/108.
- Coverage: 13320/14161 = 94.0612%.
- No production/config/CI/lock change versus START.
