# D03-F6 real etcd receipts

Local qualification executed on immutable TESTED `08df1af0b088a07779ae0808505c746ea47cc070`, tree `8d5b60c723cc6403ecb170d19c6fc1f7e97be4d1`. Prior TESTED `aceae7831278cb9be0be5d7048855b276b68d68b` / prior FINAL `27fb65fe710b329a611be1c41931be8e33fc9fb5` are historical only. Current hosted acceptance is pending the evidence-only FINAL and its exact hosted run. Owned evidence: `/tmp/quervant-d03f6-reviewer2.SH2Adu/evidence`.

Official Linux x86_64 etcd 3.6.17 archive `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c` (25282039 bytes); etcd `b185e71ff67f3f35661fea57967bca11225b3e6268288fccae0cf5d23aecf8c8`; etcdctl `fc2721bb95ba175a550b6da208b58822c104d58b9e1659a8b0b4897f080b533c`. Authenticated genuine three-member loopback for D03. `D02_REAL_ETCD_GATE_PASS parents=10 children=25`; `D03_REAL_ETCD_GATE_PASS parents=6 members=20`. Exact focused transition oracles are linked in the ledger.

Focused TLS observations:
```text
D03_F6_TLS_DIAG R06-tls-no-client side=negative stage=range variant=etcd code=Cancelled source=status outer=na chain=transport>other>other; D03_F6_TLS_PROVENANCE R06-tls-no-client rpc-cancelled-first; D03_F6_TLS_POSITIVE R06-tls-no-client exact-meta native=15829827678269793050 member=17896839103651945647 revision=14; assertion-proven exact META/full raw equality and original session continuity; entire R06 parent and three reaps PASS
D03_F6_TLS_DIAG R06-tls-ca side=negative stage=connect variant=transport code=none source=transport-source outer=na chain=other>io:InvalidData>other; D03_F6_TLS_PROVENANCE R06-tls-ca connect-stage; D03_F6_TLS_POSITIVE R06-tls-ca exact-meta native=15829827678269793050 member=17896839103651945647 revision=14; D03_F6_TLS_PRODUCT R06-tls-ca Unavailable; assertion-proven exact META/full raw equality and original session continuity; entire R06 parent and three reaps PASS
D03_F6_TLS_DIAG R06-tls-dns side=negative stage=connect variant=transport code=none source=transport-source outer=na chain=other>io:InvalidData>other; D03_F6_TLS_PROVENANCE R06-tls-dns connect-stage; D03_F6_TLS_POSITIVE R06-tls-dns exact-meta native=15829827678269793050 member=17896839103651945647 revision=14; D03_F6_TLS_PRODUCT R06-tls-dns Unavailable; assertion-proven exact META/full raw equality and original session continuity; entire R06 parent and three reaps PASS
D03_F6_TLS_DIAG R06-tls-untrusted side=negative stage=range variant=etcd code=Cancelled source=status outer=na chain=transport>other>other; D03_F6_TLS_PROVENANCE R06-tls-untrusted rpc-cancelled-first; D03_F6_TLS_POSITIVE R06-tls-untrusted exact-meta native=15829827678269793050 member=17896839103651945647 revision=14; D03_F6_TLS_PRODUCT R06-tls-untrusted Unavailable; assertion-proven exact META/full raw equality and original session continuity; entire R06 parent and three reaps PASS
```

Terminal TLS observations:
```text
D03_F6_TLS_DIAG R06-tls-no-client side=negative stage=range variant=etcd code=Cancelled source=status outer=na chain=transport>other>other; D03_F6_TLS_PROVENANCE R06-tls-no-client rpc-cancelled-first; D03_F6_TLS_POSITIVE R06-tls-no-client exact-meta native=8856027353942097461 member=7753226836859784543 revision=14; assertion-proven exact META/full raw equality and original session continuity; entire R06 parent and three reaps PASS
D03_F6_TLS_DIAG R06-tls-ca side=negative stage=connect variant=transport code=none source=transport-source outer=na chain=other>io:InvalidData>other; D03_F6_TLS_PROVENANCE R06-tls-ca connect-stage; D03_F6_TLS_POSITIVE R06-tls-ca exact-meta native=8856027353942097461 member=7753226836859784543 revision=14; D03_F6_TLS_PRODUCT R06-tls-ca Unavailable; assertion-proven exact META/full raw equality and original session continuity; entire R06 parent and three reaps PASS
D03_F6_TLS_DIAG R06-tls-dns side=negative stage=connect variant=transport code=none source=transport-source outer=na chain=other>io:InvalidData>other; D03_F6_TLS_PROVENANCE R06-tls-dns connect-stage; D03_F6_TLS_POSITIVE R06-tls-dns exact-meta native=8856027353942097461 member=7753226836859784543 revision=14; D03_F6_TLS_PRODUCT R06-tls-dns Unavailable; assertion-proven exact META/full raw equality and original session continuity; entire R06 parent and three reaps PASS
D03_F6_TLS_DIAG R06-tls-untrusted side=negative stage=range variant=etcd code=Cancelled source=status outer=na chain=transport>other>other; D03_F6_TLS_PROVENANCE R06-tls-untrusted rpc-cancelled-first; D03_F6_TLS_POSITIVE R06-tls-untrusted exact-meta native=8856027353942097461 member=7753226836859784543 revision=14; D03_F6_TLS_PRODUCT R06-tls-untrusted Unavailable; assertion-proven exact META/full raw equality and original session continuity; entire R06 parent and three reaps PASS
```

Terminal D03 actual receipts:
```text
D03_MEMBER_READY case=R01 member=1 run=1 pid=1373369 native=3134869014903278551 member_id=14411260048839531555 port=36427 version=3.6.17
D03_MEMBER_READY case=R01 member=2 run=1 pid=1373370 native=3134869014903278551 member_id=14711493532888895128 port=39311 version=3.6.17
D03_MEMBER_READY case=R01 member=3 run=1 pid=1373371 native=3134869014903278551 member_id=17149706395596627775 port=41695 version=3.6.17
D03_F6_CASE R01-repeat PASS
D03_MEMBER_REAP case=R01 member=1 run=1 pid=1373369 native=3134869014903278551 member_id=14411260048839531555
D03_MEMBER_REAP case=R01 member=2 run=1 pid=1373370 native=3134869014903278551 member_id=14711493532888895128
D03_MEMBER_REAP case=R01 member=3 run=1 pid=1373371 native=3134869014903278551 member_id=17149706395596627775
D03_REAL_PASS case=R01
D03_MEMBER_READY case=R02 member=1 run=1 pid=1373934 native=11347170908324099430 member_id=11391095699404941335 port=34203 version=3.6.17
D03_MEMBER_READY case=R02 member=2 run=1 pid=1373935 native=11347170908324099430 member_id=6015607275168069797 port=36713 version=3.6.17
D03_MEMBER_READY case=R02 member=3 run=1 pid=1373936 native=11347170908324099430 member_id=7324401197381731844 port=34425 version=3.6.17
D03_F6_CASE R02-config-noop PASS
D03_F6_CASE R02-placement PASS
D03_F6_CASE R02-B-Boot PASS
D03_F6_CASE R02-B-Ready PASS
D03_F6_CASE R02-C-Boot PASS
D03_F6_CASE R02-C-Ready PASS
D03_F6_CASE R02-B-duplicate PASS
D03_F6_CASE R02-B-digest PASS
D03_F6_CASE R02-B-lower PASS
D03_F6_CASE R02-B-early-release PASS
D03_F6_CASE R02-spare PASS
D03_F6_CASE R02-D-Boot PASS
D03_F6_CASE R02-D-wrong PASS
D03_F6_CASE R02-B-match PASS
D03_F6_CASE R02-C-match PASS
D03_F6_CASE R02-mark PASS
D03_F6_CASE R02-release PASS
D03_F6_CASE R02-remove PASS
D03_F6_CASE R02-reenable PASS
D03_F6_CASE R02-leave PASS
D03_F6_CASE R02-no-spare PASS
D03_MEMBER_REAP case=R02 member=1 run=1 pid=1373934 native=11347170908324099430 member_id=11391095699404941335
D03_MEMBER_REAP case=R02 member=2 run=1 pid=1373935 native=11347170908324099430 member_id=6015607275168069797
D03_MEMBER_REAP case=R02 member=3 run=1 pid=1373936 native=11347170908324099430 member_id=7324401197381731844
D03_REAL_PASS case=R02
D03_MEMBER_READY case=R03 member=1 run=1 pid=1374528 native=1930655685454440759 member_id=6231283812491836872 port=34115 version=3.6.17
D03_MEMBER_READY case=R03 member=2 run=1 pid=1374529 native=1930655685454440759 member_id=5110916747886019212 port=34285 version=3.6.17
D03_MEMBER_READY case=R03 member=3 run=1 pid=1374530 native=1930655685454440759 member_id=17318757025996513863 port=34527 version=3.6.17
D03_F6_CASE R03-old PASS
D03_F6_CASE R03-successor PASS
D03_F6_CASE R03-restore PASS
D03_F6_CASE R03-stale PASS
D03_MEMBER_REAP case=R03 member=1 run=1 pid=1374528 native=1930655685454440759 member_id=6231283812491836872
D03_MEMBER_REAP case=R03 member=2 run=1 pid=1374529 native=1930655685454440759 member_id=5110916747886019212
D03_MEMBER_REAP case=R03 member=3 run=1 pid=1374530 native=1930655685454440759 member_id=17318757025996513863
D03_F6_CASE R03-join PASS
D03_REAL_PASS case=R03
D03_MEMBER_READY case=R04 member=1 run=1 pid=1375203 native=11632379817933595102 member_id=15670082028810230731 port=42329 version=3.6.17
D03_MEMBER_READY case=R04 member=2 run=1 pid=1375204 native=11632379817933595102 member_id=1702085405020557297 port=40325 version=3.6.17
D03_MEMBER_READY case=R04 member=3 run=1 pid=1375205 native=11632379817933595102 member_id=15508376896012975661 port=45005 version=3.6.17
D03_MEMBER_REAP case=R04 member=1 run=1 pid=1375203 native=11632379817933595102 member_id=15670082028810230731
D03_F6_CASE R04-first PASS
D03_F6_CASE R04-term2 PASS
D03_MEMBER_REAP case=R04 member=2 run=1 pid=1375204 native=11632379817933595102 member_id=1702085405020557297
D03_F6_CASE R04-survivor PASS
D03_MEMBER_READY case=R04 member=1 run=2 pid=1375937 native=11632379817933595102 member_id=15670082028810230731 port=42329 version=3.6.17
D03_MEMBER_READY case=R04 member=2 run=2 pid=1375959 native=11632379817933595102 member_id=1702085405020557297 port=40325 version=3.6.17
D03_F6_CASE R04-restart PASS
D03_F6_CASE R04-term3 PASS
D03_F6_CASE R04-write PASS
D03_MEMBER_REAP case=R04 member=1 run=2 pid=1375937 native=11632379817933595102 member_id=15670082028810230731
D03_MEMBER_REAP case=R04 member=2 run=2 pid=1375959 native=11632379817933595102 member_id=1702085405020557297
D03_MEMBER_REAP case=R04 member=3 run=1 pid=1375205 native=11632379817933595102 member_id=15508376896012975661
D03_REAL_PASS case=R04
D03_MEMBER_READY case=R05 member=1 run=1 pid=1376079 native=6662077367795850491 member_id=14899036098120569119 port=43965 version=3.6.17
D03_MEMBER_READY case=R05 member=2 run=1 pid=1376080 native=6662077367795850491 member_id=11317772085468500268 port=43539 version=3.6.17
D03_MEMBER_READY case=R05 member=3 run=1 pid=1376081 native=6662077367795850491 member_id=18304917905155784594 port=40097 version=3.6.17
D03_F6_CASE R05-initial PASS
D03_F6_CASE R05-expiry PASS
D03_F6_CASE R05-inc2 PASS
D03_F6_CASE R05-rename PASS
D03_F6_CASE R05-reset PASS
D03_F6_CASE R05-remove PASS
D03_F6_CASE R05-history PASS
D03_MEMBER_REAP case=R05 member=1 run=1 pid=1376079 native=6662077367795850491 member_id=14899036098120569119
D03_MEMBER_REAP case=R05 member=2 run=1 pid=1376080 native=6662077367795850491 member_id=11317772085468500268
D03_MEMBER_REAP case=R05 member=3 run=1 pid=1376081 native=6662077367795850491 member_id=18304917905155784594
D03_REAL_PASS case=R05
D03_MEMBER_READY case=R06 member=1 run=1 pid=1376750 native=8856027353942097461 member_id=7753226836859784543 port=42893 version=3.6.17
D03_MEMBER_READY case=R06 member=2 run=1 pid=1376751 native=8856027353942097461 member_id=14312076347296522964 port=39221 version=3.6.17
D03_MEMBER_READY case=R06 member=3 run=1 pid=1376752 native=8856027353942097461 member_id=13418775352256003215 port=35427 version=3.6.17
D03_F6_CASE R06-observer PASS
D03_F6_CASE R06-coord PASS
D03_F6_CASE R06-node PASS
D03_F6_CASE R06-cluster PASS
D03_F6_TLS_DIAG R06-tls-no-client side=negative stage=range variant=etcd code=Cancelled source=status outer=na chain=transport>other>other
D03_F6_TLS_PROVENANCE R06-tls-no-client rpc-cancelled-first
D03_F6_TLS_POSITIVE R06-tls-no-client exact-meta native=8856027353942097461 member=7753226836859784543 revision=14
D03_F6_CASE R06-tls-no-client PASS
D03_F6_TLS_DIAG R06-tls-ca side=negative stage=connect variant=transport code=none source=transport-source outer=na chain=other>io:InvalidData>other
D03_F6_TLS_PROVENANCE R06-tls-ca connect-stage
D03_F6_TLS_POSITIVE R06-tls-ca exact-meta native=8856027353942097461 member=7753226836859784543 revision=14
D03_F6_TLS_PRODUCT R06-tls-ca Unavailable
D03_F6_CASE R06-tls-ca PASS
D03_F6_TLS_DIAG R06-tls-dns side=negative stage=connect variant=transport code=none source=transport-source outer=na chain=other>io:InvalidData>other
D03_F6_TLS_PROVENANCE R06-tls-dns connect-stage
D03_F6_TLS_POSITIVE R06-tls-dns exact-meta native=8856027353942097461 member=7753226836859784543 revision=14
D03_F6_TLS_PRODUCT R06-tls-dns Unavailable
D03_F6_CASE R06-tls-dns PASS
D03_F6_TLS_DIAG R06-tls-untrusted side=negative stage=range variant=etcd code=Cancelled source=status outer=na chain=transport>other>other
D03_F6_TLS_PROVENANCE R06-tls-untrusted rpc-cancelled-first
D03_F6_TLS_POSITIVE R06-tls-untrusted exact-meta native=8856027353942097461 member=7753226836859784543 revision=14
D03_F6_TLS_PRODUCT R06-tls-untrusted Unavailable
D03_F6_CASE R06-tls-untrusted PASS
D03_F6_CASE R06-tls-key PASS
D03_F6_CASE R06-resign PASS
D03_F6_CASE R06-denied-election PASS
D03_F6_CASE R06-successor PASS
D03_F6_CASE R06-original-report PASS
D03_MEMBER_REAP case=R06 member=1 run=1 pid=1376750 native=8856027353942097461 member_id=7753226836859784543
D03_MEMBER_REAP case=R06 member=2 run=1 pid=1376751 native=8856027353942097461 member_id=14312076347296522964
D03_MEMBER_REAP case=R06 member=3 run=1 pid=1376752 native=8856027353942097461 member_id=13418775352256003215
D03_REAL_PASS case=R06
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 99.76s
```

Terminal D02 actual receipts:
```text
D02_CHILD_READY case=R01 fixture=1 run=1 pid=1370031 native=15748678419288224546 port=46327 version=3.6.17
D02_CHILD_REAP case=R01 fixture=1 run=1 pid=1370031 native=15748678419288224546
D02_REAL_PASS case=R01
D02_CHILD_READY case=R02 fixture=1 run=1 pid=1370171 native=3793535335632099295 port=35613 version=3.6.17
D02_CHILD_REAP case=R02 fixture=1 run=1 pid=1370171 native=3793535335632099295
D02_REAL_PASS case=R02
D02_CHILD_READY case=R03 fixture=1 run=1 pid=1370310 native=7242107197175272901 port=40071 version=3.6.17
D02_CHILD_REAP case=R03 fixture=1 run=1 pid=1370310 native=7242107197175272901
D02_REAL_PASS case=R03
D02_CHILD_READY case=R04 fixture=1 run=1 pid=1370455 native=13334764402822117959 port=37579 version=3.6.17
D02_CHILD_REAP case=R04 fixture=1 run=1 pid=1370455 native=13334764402822117959
D02_REAL_PASS case=R04
D02_CHILD_READY case=R05 fixture=1 run=1 pid=1370599 native=8784882966966682644 port=41911 version=3.6.17
D02_CHILD_READY case=R05 fixture=2 run=1 pid=1370746 native=412376765837147780 port=35811 version=3.6.17
D02_CHILD_REAP case=R05 fixture=1 run=1 pid=1370599 native=8784882966966682644
D02_CHILD_REAP case=R05 fixture=2 run=1 pid=1370746 native=412376765837147780
D02_REAL_PASS case=R05
D02_CHILD_READY case=R06 fixture=1 run=1 pid=1370880 native=8624177135302874738 port=46009 version=3.6.17
D02_CHILD_REAP case=R06 fixture=1 run=1 pid=1370880 native=8624177135302874738
D02_CHILD_READY case=R06 fixture=2 run=1 pid=1371031 native=12378452456336157060 port=33561 version=3.6.17
D02_CHILD_REAP case=R06 fixture=2 run=1 pid=1371031 native=12378452456336157060
D02_CHILD_READY case=R06 fixture=3 run=1 pid=1371167 native=4928532716730335912 port=41887 version=3.6.17
D02_CHILD_REAP case=R06 fixture=3 run=1 pid=1371167 native=4928532716730335912
D02_CHILD_READY case=R06 fixture=4 run=1 pid=1371311 native=7668410608091933372 port=36871 version=3.6.17
D02_CHILD_REAP case=R06 fixture=4 run=1 pid=1371311 native=7668410608091933372
D02_CHILD_READY case=R06 fixture=5 run=1 pid=1371446 native=18385445124734376725 port=33601 version=3.6.17
D02_CHILD_REAP case=R06 fixture=5 run=1 pid=1371446 native=18385445124734376725
D02_CHILD_READY case=R06 fixture=6 run=1 pid=1371587 native=18059148517394172034 port=36415 version=3.6.17
D02_CHILD_REAP case=R06 fixture=6 run=1 pid=1371587 native=18059148517394172034
D02_CHILD_READY case=R06 fixture=7 run=1 pid=1371730 native=13816953783311567338 port=39695 version=3.6.17
D02_CHILD_REAP case=R06 fixture=7 run=1 pid=1371730 native=13816953783311567338
D02_CHILD_READY case=R06 fixture=8 run=1 pid=1371862 native=3888020063373964024 port=34185 version=3.6.17
D02_CHILD_REAP case=R06 fixture=8 run=1 pid=1371862 native=3888020063373964024
D02_CHILD_READY case=R06 fixture=9 run=1 pid=1372002 native=9263253841122906927 port=35391 version=3.6.17
D02_CHILD_REAP case=R06 fixture=9 run=1 pid=1372002 native=9263253841122906927
D02_CHILD_READY case=R06 fixture=10 run=1 pid=1372146 native=12466402390681943856 port=38991 version=3.6.17
D02_CHILD_REAP case=R06 fixture=10 run=1 pid=1372146 native=12466402390681943856
D02_REAL_PASS case=R06
D02_CHILD_READY case=R07 fixture=1 run=1 pid=1372288 native=8283429950725817829 port=45139 version=3.6.17
D02_CHILD_REAP case=R07 fixture=1 run=1 pid=1372288 native=8283429950725817829
D02_REAL_PASS case=R07
D02_CHILD_READY case=R08 fixture=1 run=1 pid=1372422 native=15744460058041971952 port=46417 version=3.6.17
D02_CHILD_REAP case=R08 fixture=1 run=1 pid=1372422 native=15744460058041971952
D02_CHILD_READY case=R08 fixture=1 run=2 pid=1372566 native=15744460058041971952 port=46417 version=3.6.17
D02_CHILD_REAP case=R08 fixture=1 run=2 pid=1372566 native=15744460058041971952
D02_REAL_PASS case=R08
D02_CHILD_READY case=R09 fixture=1 run=1 pid=1372588 native=2989274450160919692 port=33043 version=3.6.17
D02_CHILD_REAP case=R09 fixture=1 run=1 pid=1372588 native=2989274450160919692
D02_CHILD_READY case=R09 fixture=2 run=1 pid=1372727 native=14007638976346739363 port=46813 version=3.6.17
D02_CHILD_REAP case=R09 fixture=2 run=1 pid=1372727 native=14007638976346739363
D02_CHILD_READY case=R09 fixture=3 run=1 pid=1372871 native=86801563710907394 port=37651 version=3.6.17
D02_CHILD_READY case=R09 fixture=4 run=1 pid=1373002 native=9709876001833158066 port=44419 version=3.6.17
D02_CHILD_REAP case=R09 fixture=3 run=1 pid=1372871 native=86801563710907394
D02_CHILD_REAP case=R09 fixture=4 run=1 pid=1373002 native=9709876001833158066
D02_REAL_PASS case=R09
D02_CHILD_READY case=R10 fixture=1 run=1 pid=1373145 native=9185896355871793881 port=42907 version=3.6.17
D02_CHILD_REAP case=R10 fixture=1 run=1 pid=1373145 native=9185896355871793881
D02_CHILD_READY case=R10 fixture=1 run=2 pid=1373287 native=9185896355871793881 port=42907 version=3.6.17
D02_CHILD_REAP case=R10 fixture=1 run=2 pid=1373287 native=9185896355871793881
D02_REAL_PASS case=R10
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 20.02s
```
