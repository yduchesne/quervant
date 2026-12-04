import hashlib,json,shutil,unittest
from pathlib import Path
try:
 from . import freeze_gate as F
except ImportError:
 import freeze_gate as F
try:
 from . import acceptance_gate as A
except ImportError:
 import acceptance_gate as A
try:
 from . import constants as C
except ImportError:
 import constants as C
ROOT=Path(__file__).resolve().parents[2]; TMP=ROOT/"target/pr15i-d3-c/t7f2-tests/freeze"
def qa_receipts():
 return [
  {"argv":list(argv),"exit":0,"sha256":hashlib.sha256(f"out-{i}".encode()).hexdigest()}
  for i,argv in enumerate(A.QA_COMMANDS)
 ]
def final_acceptance():
 return {"schema":A.ACCEPTANCE_SCHEMA,"status":"PASS","tests":list(C.MANDATORY_TEST_IDS),"tests_run":60,
  "source":{f:F.sh(F.HERE/f) for f in F.FILES},"qa":qa_receipts()}
class TestFreeze(unittest.TestCase):
 @classmethod
 def setUpClass(cls):
  if TMP.exists(): shutil.rmtree(TMP)
  TMP.mkdir(parents=True)
 def test_f01_good_prepared_receipt(self):
  out=TMP/"f01"; F.prepare(out); r=json.load(open(out/"freeze-receipt.json")); self.assertEqual(set(r["files"]),set(F.FILES))
 def test_f02_changed_git_blob_rejected(self):
  out=TMP/"f02"; F.prepare(out); r=json.load(open(out/"freeze-receipt.json")); r["files"]["oracle.py"]="0"*64; p=TMP/"f02.json"; p.write_text(json.dumps(r))
  with self.assertRaises(SystemExit): F.verify(p)
 def test_f03_changed_worktree_byte_rejected(self):
  out=TMP/"f03"; F.prepare(out); r=json.load(open(out/"freeze-receipt.json")); r["files"]["analysis.py"]="0"*64; p=TMP/"f03.json"; p.write_text(json.dumps(r))
  with self.assertRaises(SystemExit): F.verify(p)
 def test_f04_altered_receipt_sha_rejected(self):
  p=TMP/"f04.json"; p.write_text('{"t7f2_commit":"deadbeef","files":{}}')
  with self.assertRaises(SystemExit): F.verify(p)
 def test_f05_missing_qa_manifest_rejected(self):
  with self.assertRaises(SystemExit): F.verify(TMP/"nope.json")
 def test_f06_missing_test_file_rejected(self):
  out=TMP/"f06"; F.prepare(out); r=json.load(open(out/"freeze-receipt.json")); r["files"].pop("test_oracle.py"); p=TMP/"f06.json"; p.write_text(json.dumps(r))
  with self.assertRaises(SystemExit): F.verify(p)
 def test_current_final_acceptance_schema(self):
  F.validate_final_acceptance(final_acceptance())
  for mutate in (
   lambda r: r.__setitem__("schema","pr15i-d3c-t7f2-acceptance-v1"),
   lambda r: r.__setitem__("schema","pr15i-d3c-t7f2-acceptance-v3"),
   lambda r: r.__setitem__("status","FAIL"),
   lambda r: r.__setitem__("tests_run",11),
   lambda r: r.__setitem__("tests_run",61),
   lambda r: r.__setitem__("tests",list(reversed(r["tests"]))),
   lambda r: r["tests"].pop(),
   lambda r: r["source"].pop("oracle.py"),
   lambda r: r["source"].__setitem__("analysis.py","0"*64),
   lambda r: r["qa"][2].__setitem__("exit",1),
   lambda r: r["qa"][2]["argv"].__setitem__(1,"+1.85.0"),
   lambda r: r["qa"].pop(),
   lambda r: r["qa"].append(dict(r["qa"][-1])),
   lambda r: r.__setitem__("qa","not-a-list"),
   lambda r: r.__setitem__("source",[]),
  ):
   candidate=final_acceptance(); mutate(candidate)
   with self.assertRaises(SystemExit) as ctx: F.validate_final_acceptance(candidate)
   self.assertEqual(ctx.exception.code,"T7F2_ACCEPTANCE_INVALID")
 def test_final_acceptance_source_stale(self):
  candidate=final_acceptance(); candidate["source"]["oracle.py"]="0"*64
  with self.assertRaises(SystemExit) as ctx: F.validate_final_acceptance(candidate)
  self.assertEqual(ctx.exception.code,"T7F2_ACCEPTANCE_STALE:oracle.py")
