"""Synthetic legacy-import regressions; no network, keys, GPU or private recordings."""
import contextlib
import copy
from datetime import datetime
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import urllib.parse
import uuid
import wave

import import_recordings as importer


class FakeServer:
    def __init__(self, owner):
        self.owner = owner
        self.identity = str(uuid.uuid4())
        self.database = str(uuid.uuid4())
        self.records, self.requests, self.receipts = {}, [], {}
        self.lose_upload = self.lose_retry = False
        self.mutate = None
        self.initial_state = "accepted"
        self.diary_support = True

    def request(self, method, path, audio=None, headers=None):
        self.requests.append((method, path))
        # Every network operation sees a complete durable preparation plan.
        journal = importer.load(self.owner.journal)
        for entry in journal["entries"]:
            assert entry["audio_sha256"] and entry["audio_bytes"]
            assert (self.owner.stage / (entry["id"] + ".mp3")).is_file()
        if path == "/v1/info":
            return {"api_version": 1, "server_id": self.identity, "database_id": self.database,
                    "capabilities": {"diary_types": self.diary_support}}
        assert journal["server_id"] == self.identity
        assert journal["database_id"] == self.database or (method == "GET" and journal["database_id"] is None)
        parsed = urllib.parse.urlsplit(path)
        ident = parsed.path.removesuffix("/retry").split("/")[-1]
        if method == "PUT":
            query = urllib.parse.parse_qs(parsed.query)
            row = {"id": ident, "state": self.initial_state, "kind": "diary", "project_id": None, "category": None,
                   "created_at": headers["X-Created-At"], "diary_type": query["diary_type"][0], "diary_date": query["diary_date"][0],
                   "audio_sha256": hashlib.sha256(audio).hexdigest(), "audio_bytes": len(audio)}
            assert headers["X-Audio-SHA256"] == row["audio_sha256"]
            if ident in self.records:
                assert self.records[ident] == row
            self.records[ident] = row
            if self.lose_upload:
                self.lose_upload = False
                raise importer.ClientError("Синтетическая потеря ответа")
        elif method == "POST":
            request_id = json.loads(audio)["request_id"]
            if request_id not in self.receipts:
                self.records[ident]["state"] = "accepted"
                self.receipts[request_id] = copy.deepcopy(self.records[ident])
            if self.lose_retry:
                self.lose_retry = False
                raise importer.ClientError("Синтетическая потеря ответа")
        if ident not in self.records:
            raise importer.ClientError("HTTP 404", 404, "NOT_FOUND")
        row = copy.deepcopy(self.receipts.get(json.loads(audio)["request_id"], self.records[ident])) if method == "POST" else copy.deepcopy(self.records[ident])
        if self.mutate:
            row.update(self.mutate)
        return {"recording": row}


class ImportTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(); self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.input = self.root / "input"; self.input.mkdir()
        self.mp3 = self.input / "old recording.MP3"; self.mp3.write_bytes(b"synthetic mp3 fixture")
        os.utime(self.mp3, (1609497000, 1609497000))
        self.journal = self.root / "import.json"
        self.stage = Path(str(self.journal) + ".audio")
        self.server = FakeServer(self)

    def args(self, *extra):
        return [str(self.input), "--server", "https://sync.example", "--journal", str(self.journal), "--diary-type", "thought", *extra]

    def run_main(self, *extra):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err), patch.object(importer, "device_key", return_value="synthetic-secret"), patch.object(importer, "Client", return_value=self.server):
            result = importer.main(self.args(*extra))
        self.assertNotIn("synthetic-secret", out.getvalue() + err.getvalue())
        self.assertNotIn("synthetic mp3 fixture", out.getvalue() + err.getvalue())
        return result, out.getvalue(), err.getvalue()

    def test_preview_has_no_files_conversion_auth_or_network_and_explicit_dates(self):
        with patch.object(importer, "encode", side_effect=AssertionError("conversion")), patch.object(importer, "device_key", side_effect=AssertionError("key")):
            result = self.run_main("--dry-run", "--created-at", "2020-05-04T23:10:00+05:00", "--date", "2020-05-01")
        self.assertEqual(0, result[0]); preview = json.loads(result[1])
        self.assertTrue(preview["provisional_ids"])
        row = preview["entries"][0]
        uuid.UUID(row["recording_id"])
        self.assertEqual("2020-05-01", row["diary_date"])
        self.assertEqual("2020-05-04T18:10:00.000000Z", row["created_at"])
        self.assertFalse(self.journal.exists()); self.assertFalse(self.stage.exists())
        self.assertFalse(Path(str(self.journal)+".lock").exists()); self.assertFalse(self.server.requests)

    def test_batch_resume_after_lost_ack_recovers_by_get_without_duplicate_upload(self):
        second = self.input / "two.mp3"; second.write_bytes(b"second synthetic fixture")
        before = {p: (p.read_bytes(), p.stat().st_mtime_ns) for p in (self.mp3, second)}
        self.server.lose_upload = True
        self.assertEqual(1, self.run_main()[0])
        first = importer.load(self.journal)
        self.assertFalse(first["entries"][0]["ack"])
        fixed_id = first["entries"][0]["id"]
        self.assertEqual(0, self.run_main()[0])
        final = importer.load(self.journal)
        self.assertEqual(fixed_id, final["entries"][0]["id"])
        self.assertTrue(all(entry["ack"] for entry in final["entries"]))
        self.assertEqual(2, sum(method=="PUT" for method,_ in self.server.requests))
        self.assertIn(("GET", "/v1/recordings/" + fixed_id), self.server.requests)
        self.assertEqual(2, len(self.server.records))
        for entry in final["entries"]:
            original = Path(entry["source"])
            self.assertEqual(before[original], (original.read_bytes(), original.stat().st_mtime_ns))
            self.assertEqual(original.read_bytes(), (self.stage/(entry["id"]+".mp3")).read_bytes())
            expected_date = datetime.fromtimestamp(original.stat().st_mtime).astimezone().date().isoformat()
            self.assertEqual(expected_date, entry["diary_date"])
        self.assertNotIn("synthetic-secret", self.journal.read_text())
        self.assertNotIn("synthetic mp3 fixture", self.journal.read_text())

    def test_source_server_and_prepared_changes_never_reuse_identity_for_other_bytes(self):
        self.assertEqual(0, self.run_main("--prepare-only")[0]); original = importer.load(self.journal)
        self.mp3.write_bytes(b"changed")
        self.assertEqual(1, self.run_main()[0]); self.assertFalse(self.server.requests)
        self.mp3.write_bytes(b"synthetic mp3 fixture"); os.utime(self.mp3, ns=(original["entries"][0]["mtime_ns"],)*2)
        target = self.stage/(original["entries"][0]["id"]+".mp3")
        target.write_bytes(b"corrupt")
        self.assertEqual(1, self.run_main()[0]); self.assertFalse(self.server.requests)
        target.write_bytes(self.mp3.read_bytes())
        self.server.lose_upload=True; self.assertEqual(1,self.run_main()[0])
        count=sum(method=="PUT" for method,_ in self.server.requests)
        self.server.identity=str(uuid.uuid4())
        self.assertEqual(1,self.run_main()[0])
        self.assertEqual(count,sum(method=="PUT" for method,_ in self.server.requests))

    def test_first_database_binding_preflights_lost_ack_and_preserves_pending_uuid(self):
        (self.input / "two.mp3").write_bytes(b"second synthetic fixture")
        self.server.database = None
        self.server.lose_upload = True
        self.assertEqual(1, self.run_main()[0])
        before = importer.load(self.journal)
        self.server.database = str(uuid.uuid4())
        self.assertEqual(0, self.run_main()[0])
        after = importer.load(self.journal)
        self.assertEqual([entry["id"] for entry in before["entries"]], [entry["id"] for entry in after["entries"]])
        self.assertEqual(self.server.database, after["database_id"])
        self.assertTrue(all(entry["ack"] for entry in after["entries"]))
        self.assertEqual(2, sum(method == "PUT" for method, _ in self.server.requests))
        # Once bound, a different UUID must still be rejected before any row request.
        self.server.database = str(uuid.uuid4())
        self.server.requests.clear()
        self.assertEqual(1, self.run_main()[0])
        self.assertEqual([("GET", "/v1/info")], self.server.requests)

    def test_first_database_binding_missing_ack_or_mismatch_sends_nothing(self):
        for missing in (False, True):
            with self.subTest(missing=missing):
                self.journal = self.root / (str(missing) + ".json")
                self.stage = Path(str(self.journal) + ".audio")
                self.server.database = None
                self.server.mutate = None
                self.assertEqual(0, self.run_main()[0])
                state = importer.load(self.journal)
                accepted_id = state["entries"][0]["id"]
                # Another unattempted entry must not be sent before full preflight.
                extra = self.input / "aaa-unattempted.mp3"
                extra.write_bytes(b"another source")
                try:
                    args = importer.parser().parse_args(self.args())
                    # Preserve the journal's source list by preparing a separate entry directly.
                    entry = copy.deepcopy(state["entries"][0])
                    entry.update(id=str(uuid.uuid4()), source=str(extra), **importer.source_info(extra),
                                 attempted=False, ack=False, audio_sha256=None, audio_bytes=None, state="preparing")
                    state["entries"].insert(0, entry)
                    importer.prepare(args, state, self.stage)
                    if missing:
                        del self.server.records[accepted_id]
                    else:
                        self.server.mutate = {"diary_date": "2000-01-01"}
                    self.server.database = str(uuid.uuid4())
                    self.server.requests.clear()
                    self.assertEqual(1, self.run_main()[0])
                    self.assertIn(("GET", "/v1/recordings/" + accepted_id), self.server.requests)
                    self.assertTrue(all(method == "GET" for method, _ in self.server.requests))
                    self.assertIsNone(importer.load(self.journal)["database_id"])
                finally:
                    extra.unlink()

    def test_wrong_ack_metadata_does_not_mark_accepted(self):
        for field, value in [("id",str(uuid.uuid4())),("diary_type","idea"),("diary_date","2000-01-01"),
                             ("audio_sha256","0"*64),("audio_bytes",1),("created_at","2020-01-01T00:00:00Z"),
                             ("state",[]),("kind","task"),("category","idea"),("project_id",str(uuid.uuid4()))]:
            with self.subTest(field=field):
                self.journal = self.root / (field+".json"); self.stage=Path(str(self.journal)+".audio")
                self.server.mutate={field:value}
                self.assertEqual(1,self.run_main()[0])
                state=importer.load(self.journal)
                self.assertFalse(state["entries"][0]["ack"])
                self.assertTrue((self.stage/(state["entries"][0]["id"]+".mp3")).is_file())

    def test_single_writer_lock_blocks_concurrent_import_before_preparation(self):
        with importer.exclusive(self.journal):
            result=self.run_main()
        self.assertEqual(1,result[0]); self.assertIn("уже используется",result[2])
        self.assertFalse(self.journal.exists()); self.assertFalse(self.server.requests)

    def test_unsupported_server_keeps_prepared_journal_and_never_puts(self):
        self.server.diary_support=False
        self.assertEqual(1,self.run_main()[0])
        self.assertTrue(self.journal.exists())
        self.assertEqual([("GET","/v1/info")],self.server.requests)

    def test_failed_recordings_require_explicit_retry_and_lost_retry_reuses_request_id(self):
        self.server.initial_state="failed"
        self.assertEqual(1,self.run_main()[0])
        self.assertTrue(importer.load(self.journal)["entries"][0]["ack"])
        self.assertEqual(1,self.run_main()[0])
        self.assertEqual(1,sum(method=="PUT" for method,_ in self.server.requests))
        self.server.lose_retry=True
        self.assertEqual(1,self.run_main("--retry-failed")[0])
        retry_id=importer.load(self.journal)["entries"][0]["retry_request_id"]
        self.assertEqual(0,self.run_main()[0])
        self.assertEqual([retry_id],list(self.server.receipts))
        self.assertEqual(2,sum(method=="POST" for method,_ in self.server.requests))
        self.assertIsNone(importer.load(self.journal)["entries"][0]["retry_request_id"])

    @unittest.skipUnless(shutil.which("ffmpeg"),"FFmpeg not installed")
    def test_real_synthetic_wav_conversion_preserves_original_and_resume_uuid(self):
        wav=self.input/"voice.wav"
        with wave.open(str(wav),"wb") as stream:
            stream.setnchannels(1); stream.setsampwidth(2); stream.setframerate(16000); stream.writeframes(b"\0\0"*1600)
        before=wav.read_bytes()
        # Invalid binary/conversion failure leaves a reusable UUID and no HTTP.
        self.assertEqual(1,self.run_main("--prepare-only","--ffmpeg","/nonexistent/ffmpeg")[0])
        ids=[entry["id"] for entry in importer.load(self.journal)["entries"]]
        self.assertFalse(self.server.requests)
        self.assertEqual(0,self.run_main("--prepare-only")[0])
        state=importer.load(self.journal)
        self.assertEqual(ids,[entry["id"] for entry in state["entries"]])
        self.assertEqual(before,wav.read_bytes())
        wav_entry=next(entry for entry in state["entries"] if entry["source"]==str(wav))
        staged=self.stage/(wav_entry["id"]+".mp3")
        self.assertTrue(staged.stat().st_size>0); self.assertNotEqual(before,staged.read_bytes())
        self.assertFalse(list(self.stage.glob("*.part.mp3")))

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg not installed")
    def test_real_synthetic_m4a_conversion_preserves_original_and_resume_uuid(self):
        m4a = self.input / "voice.M4A"
        subprocess.run(["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-t", "0.1", "-codec:a", "aac", str(m4a)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        os.utime(m4a, (1609497000, 1609497000))
        before = (m4a.read_bytes(), m4a.stat().st_mtime_ns)
        self.assertEqual(0, self.run_main("--prepare-only")[0])
        state = importer.load(self.journal)
        entry = next(row for row in state["entries"] if row["source"] == str(m4a))
        target = self.stage / (entry["id"] + ".mp3")
        expected = (entry["id"], target.read_bytes())
        self.assertEqual(0, self.run_main("--prepare-only")[0])
        again = next(row for row in importer.load(self.journal)["entries"] if row["source"] == str(m4a))
        self.assertEqual(expected, (again["id"], target.read_bytes()))
        self.assertEqual(before, (m4a.read_bytes(), m4a.stat().st_mtime_ns))
        self.assertFalse(self.server.requests)

    def test_conversion_resource_failure_does_not_publish_partial_mp3(self):
        wav=self.input/"bad.wav"; wav.write_bytes(b"synthetic invalid WAV")
        with patch.object(importer.subprocess,"run",return_value=subprocess.CompletedProcess([],1)):
            self.assertEqual(1,self.run_main("--prepare-only")[0])
        state=importer.load(self.journal); entry=next(row for row in state["entries"] if row["source"]==str(wav))
        self.assertIsNone(entry["audio_sha256"])
        self.assertFalse((self.stage/(entry["id"]+".mp3")).exists())
        self.assertFalse(self.server.requests); self.assertTrue(wav.exists())


if __name__ == "__main__":
    unittest.main()
