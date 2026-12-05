# D02-F4 real etcd receipts (sanitized, chronological)

- etcd **v3.6.17**, official archive SHA-256
  `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`, 25,282,039 bytes.
- Terminal merged run: `cargo llvm-cov … --test catalog_etcd -- --ignored
  --test-threads=1` → `test result: ok. 10 passed; 0 failed; 0 ignored`.
- Unchanged runner validator → **`D02_REAL_ETCD_GATE_PASS parents=10 children=25`**.

Chronological marker stream:

1. `D02_CHILD_READY case=R01 fixture=1 run=1 pid=612637 native=13339896453762295232 port=46531 version=3.6.17`
2. `D02_CHILD_REAP case=R01 fixture=1 run=1 pid=612637 native=13339896453762295232`
3. `D02_REAL_PASS case=R01`
4. `D02_CHILD_READY case=R02 fixture=1 run=1 pid=612777 native=14874853401292385022 port=38763 version=3.6.17`
5. `D02_CHILD_REAP case=R02 fixture=1 run=1 pid=612777 native=14874853401292385022`
6. `D02_REAL_PASS case=R02`
7. `D02_CHILD_READY case=R03 fixture=1 run=1 pid=612919 native=8205585906006072368 port=45457 version=3.6.17`
8. `D02_CHILD_REAP case=R03 fixture=1 run=1 pid=612919 native=8205585906006072368`
9. `D02_REAL_PASS case=R03`
10. `D02_CHILD_READY case=R04 fixture=1 run=1 pid=613065 native=920445901476910659 port=37315 version=3.6.17`
11. `D02_CHILD_REAP case=R04 fixture=1 run=1 pid=613065 native=920445901476910659`
12. `D02_REAL_PASS case=R04`
13. `D02_CHILD_READY case=R05 fixture=1 run=1 pid=613205 native=7367671378148739996 port=44279 version=3.6.17`
14. `D02_CHILD_READY case=R05 fixture=2 run=1 pid=613348 native=102739081728903369 port=41855 version=3.6.17`
15. `D02_CHILD_REAP case=R05 fixture=1 run=1 pid=613205 native=7367671378148739996`
16. `D02_CHILD_REAP case=R05 fixture=2 run=1 pid=613348 native=102739081728903369`
17. `D02_REAL_PASS case=R05`
18. `D02_CHILD_READY case=R06 fixture=1 run=1 pid=613481 native=9368126354370198879 port=38687 version=3.6.17`
19. `D02_CHILD_REAP case=R06 fixture=1 run=1 pid=613481 native=9368126354370198879`
20. `D02_CHILD_READY case=R06 fixture=2 run=1 pid=613625 native=8413427064774408406 port=36941 version=3.6.17`
21. `D02_CHILD_REAP case=R06 fixture=2 run=1 pid=613625 native=8413427064774408406`
22. `D02_CHILD_READY case=R06 fixture=3 run=1 pid=613766 native=2910796472412598242 port=35851 version=3.6.17`
23. `D02_CHILD_REAP case=R06 fixture=3 run=1 pid=613766 native=2910796472412598242`
24. `D02_CHILD_READY case=R06 fixture=4 run=1 pid=613907 native=8363230925713376383 port=44301 version=3.6.17`
25. `D02_CHILD_REAP case=R06 fixture=4 run=1 pid=613907 native=8363230925713376383`
26. `D02_CHILD_READY case=R06 fixture=5 run=1 pid=614047 native=18196043190960957164 port=33833 version=3.6.17`
27. `D02_CHILD_REAP case=R06 fixture=5 run=1 pid=614047 native=18196043190960957164`
28. `D02_CHILD_READY case=R06 fixture=6 run=1 pid=614191 native=702713718016940569 port=40111 version=3.6.17`
29. `D02_CHILD_REAP case=R06 fixture=6 run=1 pid=614191 native=702713718016940569`
30. `D02_CHILD_READY case=R06 fixture=7 run=1 pid=614321 native=4001438401565972031 port=33887 version=3.6.17`
31. `D02_CHILD_REAP case=R06 fixture=7 run=1 pid=614321 native=4001438401565972031`
32. `D02_CHILD_READY case=R06 fixture=8 run=1 pid=614461 native=16387792483055269636 port=45671 version=3.6.17`
33. `D02_CHILD_REAP case=R06 fixture=8 run=1 pid=614461 native=16387792483055269636`
34. `D02_CHILD_READY case=R06 fixture=9 run=1 pid=614604 native=5614780307992965889 port=40937 version=3.6.17`
35. `D02_CHILD_REAP case=R06 fixture=9 run=1 pid=614604 native=5614780307992965889`
36. `D02_CHILD_READY case=R06 fixture=10 run=1 pid=614750 native=6528621936452879595 port=41367 version=3.6.17`
37. `D02_CHILD_REAP case=R06 fixture=10 run=1 pid=614750 native=6528621936452879595`
38. `D02_REAL_PASS case=R06`
39. `D02_CHILD_READY case=R07 fixture=1 run=1 pid=614891 native=15237830037885019503 port=42221 version=3.6.17`
40. `D02_CHILD_REAP case=R07 fixture=1 run=1 pid=614891 native=15237830037885019503`
41. `D02_REAL_PASS case=R07`
42. `D02_CHILD_READY case=R08 fixture=1 run=1 pid=615037 native=11740448141455966790 port=45547 version=3.6.17`
43. `D02_CHILD_REAP case=R08 fixture=1 run=1 pid=615037 native=11740448141455966790`
44. `D02_CHILD_READY case=R08 fixture=1 run=2 pid=615174 native=11740448141455966790 port=45547 version=3.6.17`
45. `D02_CHILD_REAP case=R08 fixture=1 run=2 pid=615174 native=11740448141455966790`
46. `D02_REAL_PASS case=R08`
47. `D02_CHILD_READY case=R09 fixture=1 run=1 pid=615196 native=12595908514769508197 port=34847 version=3.6.17`
48. `D02_CHILD_REAP case=R09 fixture=1 run=1 pid=615196 native=12595908514769508197`
49. `D02_CHILD_READY case=R09 fixture=2 run=1 pid=615325 native=5092863247550970256 port=34397 version=3.6.17`
50. `D02_CHILD_REAP case=R09 fixture=2 run=1 pid=615325 native=5092863247550970256`
51. `D02_CHILD_READY case=R09 fixture=3 run=1 pid=615469 native=8905161727650735859 port=43649 version=3.6.17`
52. `D02_CHILD_READY case=R09 fixture=4 run=1 pid=615611 native=15001563637269455061 port=41851 version=3.6.17`
53. `D02_CHILD_REAP case=R09 fixture=3 run=1 pid=615469 native=8905161727650735859`
54. `D02_CHILD_REAP case=R09 fixture=4 run=1 pid=615611 native=15001563637269455061`
55. `D02_REAL_PASS case=R09`
56. `D02_CHILD_READY case=R10 fixture=1 run=1 pid=615754 native=2588891017380644202 port=39421 version=3.6.17`
57. `D02_CHILD_REAP case=R10 fixture=1 run=1 pid=615754 native=2588891017380644202`
58. `D02_CHILD_READY case=R10 fixture=1 run=2 pid=615892 native=2588891017380644202 port=39421 version=3.6.17`
59. `D02_CHILD_REAP case=R10 fixture=1 run=2 pid=615892 native=2588891017380644202`
60. `D02_REAL_PASS case=R10`

`R05` shows READY(1), READY(2), REAP(1), REAP(2), then PASS — the exact ordering
the fix guarantees. Every REAP comes from the checked `stop_owned` path.

Not established: multi-member quorum/HA/leadership, writer authority, ObjectStore,
DR-002, retention, or performance.
