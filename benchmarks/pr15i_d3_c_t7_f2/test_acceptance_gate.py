import hashlib,unittest
from unittest import mock
try:
 from . import acceptance_gate as A
except ImportError:
 import acceptance_gate as A
try:
 from . import constants as C
except ImportError:
 import constants as C
def res(n=60,ok=True,skip=None,xfail=None,unexpected=None):
 class R: pass
 r=R(); r.testsRun=n; r.wasSuccessful=lambda:ok; r.skipped=skip or []; r.expectedFailures=xfail or []; r.unexpectedSuccesses=unexpected or []; r.failures=[] if ok else [("x","y")]; r.errors=[]; return r
SEVEN_QA=[
 ["python3","-m","unittest","discover","-s","benchmarks/pr15i_d3_c_t7_f2","-p","test_*.py","-v"],
 ["python3","-m","unittest","discover","-s","benchmarks/pr15i_d3_c","-p","test_*.py","-v"],
 ["cargo","+1.98.1","fmt","--all","--","--check"],
 ["cargo","+1.98.1","clippy","--workspace","--all-targets","--","-D","warnings"],
 ["cargo","+1.98.1","test","--workspace","--all-targets"],
 ["cargo","+1.98.1","llvm-cov","--workspace","--all-targets","--fail-under-lines","85"],
 ["cargo","+1.98.1","doc","--workspace","--no-deps"],
]
def receipts():
 return [
  {"argv":list(argv),"exit":0,"sha256":hashlib.sha256(f"out-{i}".encode()).hexdigest()}
  for i,argv in enumerate(SEVEN_QA)
 ]
class TestAcceptance(unittest.TestCase):
 def test_g01_missing_named_test_fails(self):
  with self.assertRaises(SystemExit): A.check_result(res(0,False))
 def test_g02_skipped_test_fails(self):
  with self.assertRaises(SystemExit): A.check_result(res(60,True,skip=[("x","y")]))
 def test_g03_zero_tests_fails(self):
  with self.assertRaises(SystemExit): A.check_result(res(0,True))
 def test_g04_xfail_fails(self):
  with self.assertRaises(SystemExit): A.check_result(res(60,True,xfail=[("x","y")]))
 def test_g05_source_digest_change_fails(self):
  with self.assertRaises(SystemExit): A.check_source(["missing.py"])
 def test_g06_missing_qa_command_fails(self):
  with self.assertRaises(SystemExit): A.check_qa([["false"]])
 def test_single_toolchain_qa_roster(self):
  self.assertEqual(len(SEVEN_QA),7)
  self.assertEqual([list(c) for c in A.QA_COMMANDS],SEVEN_QA)
  calls=[]
  def fake_run(argv,**kwargs):
   calls.append((argv,kwargs))
   r=mock.Mock(); r.returncode=0; r.stdout=f"out-{len(calls)-1}".encode()
   return r
  with mock.patch.object(A.subprocess,"run",side_effect=fake_run):
   qa=A.check_qa([list(c) for c in A.QA_COMMANDS])
   A.validate_qa_receipts(qa)
  self.assertEqual(len(calls),7)
  for i,((argv,kwargs),entry,expected) in enumerate(zip(calls,qa,SEVEN_QA)):
   self.assertEqual(argv,expected)
   self.assertFalse(kwargs["shell"])
   self.assertEqual(kwargs["stdout"],A.subprocess.PIPE)
   self.assertEqual(kwargs["stderr"],A.subprocess.STDOUT)
   self.assertEqual(entry["exit"],0)
   self.assertEqual(entry["sha256"],hashlib.sha256(f"out-{i}".encode()).hexdigest())
  self.assertNotIn("+1.85.0",[token for argv in SEVEN_QA for token in argv])
  self.assertNotIn("+stable",[token for argv in SEVEN_QA for token in argv])
 def test_qa_receipt_rejects_wrong_entries(self):
  A.validate_qa_receipts(receipts())
  mutations=[]
  missing=receipts(); missing.pop()
  mutations.append(missing)
  mutations.append(receipts()+[dict(receipts()[-1])])
  duplicated=receipts(); duplicated[3]=dict(duplicated[2]); mutations.append(duplicated)
  reordered=receipts(); reordered[2],reordered[3]=reordered[3],reordered[2]; mutations.append(reordered)
  for mutate in (
   lambda r: r[2]["argv"].__setitem__(1,"+1.85.0"),
   lambda r: r[3]["argv"].pop(),
   lambda r: r[5]["argv"].__setitem__(5,"80"),
   lambda r: r[4].__setitem__("exit",1),
   lambda r: r[4].__setitem__("exit",True),
   lambda r: r[4].__setitem__("exit",False),
   lambda r: r[1].__setitem__("sha256","zz"*32),
   lambda r: r[1].__setitem__("sha256","A"*64),
   lambda r: r[1].pop("sha256"),
   lambda r: r[6].__setitem__("argv",tuple(r[6]["argv"])),
   lambda r: r[6].__setitem__("argv","cargo doc"),
   lambda r: r.__setitem__(0,"not-a-dict"),
   lambda r: r.__setitem__(0,None),
  ):
   candidate=receipts(); mutate(candidate); mutations.append(candidate)
  for candidate in mutations:
   with self.assertRaises(SystemExit) as ctx: A.validate_qa_receipts(candidate)
   self.assertEqual(ctx.exception.code,"T7F2_QA_INCOMPLETE")
 def test_qa_subprocess_failure_is_terminal(self):
  calls=[]
  def fake_run(argv,**kwargs):
   calls.append(argv)
   r=mock.Mock(); r.returncode=1 if len(calls)==3 else 0; r.stdout=b""
   return r
  with mock.patch.object(A.subprocess,"run",side_effect=fake_run):
   with self.assertRaises(SystemExit) as ctx:
    A.check_qa([list(c) for c in A.QA_COMMANDS])
  self.assertEqual(ctx.exception.code,"T7F2_QA_FAIL:cargo")
  self.assertEqual(len(calls),3)
