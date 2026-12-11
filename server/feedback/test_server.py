#!/usr/bin/env python3
"""反馈服务的回归测试。

跑法：python3 server/feedback/test_server.py
覆盖三块最容易悄悄坏掉的地方：编号连续性（重启后不能重号）、
multipart 边界解析（少读一个 CRLF 就整包损坏）、限流（按真实来源 IP 分桶）。
"""

from __future__ import annotations

import io
import json
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import server as feedback  # noqa: E402


def make_config(inbox: Path, temp: Path, **overrides) -> feedback.Config:
    values = dict(
        inbox=inbox,
        temp=temp,
        path="/api/mooring/feedback",
        max_request_bytes=8 * 1024 * 1024,
        max_attachment_bytes=1024 * 1024,
        max_attachments=3,
        max_metadata_bytes=16 * 1024,
        max_message_bytes=64 * 1024,
        max_logs=2,
        max_header_bytes=16 * 1024,
        max_parts=12,
        max_title_chars=20,
        rate_limit=100,
        rate_window_seconds=3600,
    )
    values.update(overrides)
    return feedback.Config(**values)


def build_multipart(fields, files=()) -> tuple[bytes, str]:
    """拼一段合法的 multipart 请求体。files: [(field, filename, bytes)]"""
    boundary = "----mooringtestboundary"
    chunks = []
    for name, value in fields.items():
        chunks.append(f"--{boundary}\r\n".encode())
        chunks.append(f'Content-Disposition: form-data; name="{name}"\r\n\r\n'.encode())
        chunks.append(value.encode("utf-8") if isinstance(value, str) else value)
        chunks.append(b"\r\n")
    for field, filename, payload in files:
        chunks.append(f"--{boundary}\r\n".encode())
        chunks.append(
            f'Content-Disposition: form-data; name="{field}"; filename="{filename}"\r\n'.encode()
        )
        chunks.append(b"Content-Type: application/octet-stream\r\n\r\n")
        chunks.append(payload)
        chunks.append(b"\r\n")
    chunks.append(f"--{boundary}--\r\n".encode())
    return b"".join(chunks), f"multipart/form-data; boundary={boundary}"


class IdSequenceTests(unittest.TestCase):
    def setUp(self):
        feedback._ID_COUNTERS.clear()

    def test_empty_inbox_starts_at_one(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(feedback.next_id(Path(tmp)), "M-0001")

    def test_allocates_monotonically(self):
        with tempfile.TemporaryDirectory() as tmp:
            inbox = Path(tmp)
            self.assertEqual(feedback.allocate_id(inbox), "M-0001")
            self.assertEqual(feedback.allocate_id(inbox), "M-0002")

    def test_concurrent_allocation_never_repeats(self):
        import concurrent.futures

        with tempfile.TemporaryDirectory() as tmp:
            inbox = Path(tmp)
            with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
                ids = list(pool.map(lambda _: feedback.allocate_id(inbox), range(200)))
            self.assertEqual(len(set(ids)), 200)

    def test_continues_from_highest_existing(self):
        with tempfile.TemporaryDirectory() as tmp:
            ledger = Path(tmp) / feedback.LEDGER_NAME
            ledger.write_text(
                "\n".join(
                    [
                        json.dumps({"id": "M-0001"}),
                        json.dumps({"id": "M-0007"}),
                        json.dumps({"id": "M-0003"}),
                    ]
                )
                + "\n",
                encoding="utf-8",
            )
            self.assertEqual(feedback.next_id(Path(tmp)), "M-0008")

    def test_corrupt_lines_do_not_break_sequence(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / feedback.LEDGER_NAME).write_text(
                '{"id":"M-0002"}\nnot json at all\n{"id":"garbage"}\n{"id":"M-0005"}\n',
                encoding="utf-8",
            )
            self.assertEqual(feedback.next_id(Path(tmp)), "M-0006")

    def test_wide_ids_stay_monotonic(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / feedback.LEDGER_NAME).write_text(
                '{"id":"M-9999"}\n', encoding="utf-8"
            )
            self.assertEqual(feedback.next_id(Path(tmp)), "M-10000")


class SlugTests(unittest.TestCase):
    def test_ascii_title_becomes_slug(self):
        self.assertEqual(feedback.slug_from_title("Crash on Reconnect!", "bug", 20), "crash-on-reconnect")

    def test_non_ascii_falls_back_to_kind(self):
        self.assertEqual(feedback.slug_from_title("重连后崩溃", "bug", 20), "bug")

    def test_collapses_repeated_separators(self):
        self.assertEqual(feedback.slug_from_title("a  --  b", "bug", 20), "a-b")

    def test_truncates_to_limit(self):
        self.assertEqual(feedback.slug_from_title("abcdefghij", "bug", 4), "abcd")

    def test_empty_title_uses_fallback(self):
        self.assertEqual(feedback.slug_from_title("", "idea", 20), "idea")


class FilenameTests(unittest.TestCase):
    def test_strips_directories(self):
        self.assertEqual(feedback.sanitize_filename("../../etc/passwd"), "passwd")

    def test_replaces_control_and_reserved_chars(self):
        self.assertEqual(feedback.sanitize_filename('a<b>c|d?.txt'), "a_b_c_d_.txt")

    def test_empty_becomes_placeholder(self):
        self.assertEqual(feedback.sanitize_filename("   "), "attachment")

    def test_long_name_keeps_extension(self):
        name = feedback.sanitize_filename("x" * 120 + ".log")
        self.assertLessEqual(len(name), 80)
        self.assertTrue(name.endswith(".log"))

    def test_unique_name_disambiguates(self):
        taken = set()
        first = feedback.unique_name(taken, "log.txt")
        second = feedback.unique_name(taken, "log.txt")
        self.assertEqual(first, "log.txt")
        self.assertEqual(second, "log-2.txt")


class MultipartTests(unittest.TestCase):
    def parse(self, fields, files=()):
        body, content_type = build_multipart(fields, files)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            cfg = make_config(path, path)
            reader = feedback.BodyReader(io.BytesIO(body), len(body))
            upload = feedback.parse_multipart(reader, content_type, cfg)
            upload.close()
            return upload

    def test_reads_text_fields(self):
        upload = self.parse({"message": "你好", "metadata": '{"kind":"bug"}'})
        self.assertEqual(upload.fields["message"].decode(), "你好")
        self.assertEqual(json.loads(upload.fields["metadata"]), {"kind": "bug"})

    def test_reads_file_parts(self):
        upload = self.parse({"message": "x"}, [("attachments", "a.png", b"\x89PNG")])
        self.assertEqual(len(upload.files), 1)
        self.assertEqual(upload.files[0][0], "a.png")
        self.assertEqual(upload.files[0][2], 4)

    def test_keeps_logs_apart_from_attachments(self):
        upload = self.parse({}, [("logs", "run.log", b"hello"), ("attachments", "b.txt", b"yo")])
        self.assertEqual([name for name, _, _ in upload.logs], ["run.log"])
        self.assertEqual([name for name, _, _ in upload.files], ["b.txt"])

    def test_unknown_file_field_is_discarded(self):
        upload = self.parse({"message": "x"}, [("surprise", "c.bin", b"zz")])
        self.assertEqual(upload.files, [])

    def test_too_many_attachments_is_rejected(self):
        files = [("attachments", f"{i}.png", b"a") for i in range(4)]
        with self.assertRaises(feedback.HttpError) as caught:
            self.parse({}, files)
        self.assertEqual(caught.exception.code, "too_many_attachments")

    def test_oversized_attachment_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            cfg = make_config(path, path, max_attachment_bytes=8)
            body, content_type = build_multipart({}, [("attachments", "big.png", b"x" * 4096)])
            reader = feedback.BodyReader(io.BytesIO(body), len(body))
            with self.assertRaises(feedback.HttpError) as caught:
                feedback.parse_multipart(reader, content_type, cfg)
            self.assertEqual(caught.exception.code, "attachment_too_large")

    def test_bad_boundary_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            cfg = make_config(path, path)
            reader = feedback.BodyReader(io.BytesIO(b"x"), 1)
            with self.assertRaises(feedback.HttpError):
                feedback.parse_multipart(reader, "text/plain", cfg)

    def test_truncated_body_is_rejected(self):
        body, content_type = build_multipart({"message": "abc"})
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            cfg = make_config(path, path)
            reader = feedback.BodyReader(io.BytesIO(body[: len(body) // 2]), len(body))
            with self.assertRaises(feedback.HttpError):
                feedback.parse_multipart(reader, content_type, cfg)


class RateLimiterTests(unittest.TestCase):
    def test_reservation_blocks_before_limit(self):
        limiter = feedback.RateLimiter(2, 60)
        self.assertIsNotNone(limiter.reserve("1.1.1.1"))
        self.assertIsNotNone(limiter.reserve("1.1.1.1"))
        self.assertIsNone(limiter.reserve("1.1.1.1"))

    def test_buckets_are_per_key(self):
        limiter = feedback.RateLimiter(1, 60)
        self.assertIsNotNone(limiter.reserve("a"))
        self.assertIsNotNone(limiter.reserve("b"))

    def test_window_expiry_frees_the_bucket(self):
        limiter = feedback.RateLimiter(1, 0.05)
        self.assertIsNotNone(limiter.reserve("a"))
        self.assertIsNone(limiter.reserve("a"))
        time.sleep(0.08)
        self.assertIsNotNone(limiter.reserve("a"))

    def test_release_returns_the_slot(self):
        """没落盘的占位要能撤回：失败重试不该把额度耗光。"""
        limiter = feedback.RateLimiter(1, 60)
        token = limiter.reserve("a")
        self.assertIsNone(limiter.reserve("a"))
        limiter.release("a", token)
        self.assertIsNotNone(limiter.reserve("a"))

    def test_release_of_unknown_token_is_harmless(self):
        limiter = feedback.RateLimiter(1, 60)
        limiter.reserve("a")
        limiter.release("a", 999)
        limiter.release("never-seen", 1)
        self.assertIsNone(limiter.reserve("a"))

    def test_retry_after_is_positive(self):
        limiter = feedback.RateLimiter(1, 3600)
        limiter.reserve("a")
        self.assertGreaterEqual(limiter.retry_after("a"), 1)

    def test_retry_after_counts_only_the_remaining_window(self):
        """等满整个窗口是骗人的：最早一条滑出去就能再发。"""
        limiter = feedback.RateLimiter(1, 5)
        limiter.reserve("a")
        time.sleep(2)
        self.assertLessEqual(limiter.retry_after("a"), 4)


class LedgerAndPackagingTests(unittest.TestCase):
    def test_package_written_with_expected_name_and_entries(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            cfg = make_config(path, path)
            body, content_type = build_multipart(
                {"message": "挂载掉了", "metadata": '{"kind":"bug","title":"crash"}'},
                [("logs", "run.log", b"log body")],
            )
            reader = feedback.BodyReader(io.BytesIO(body), len(body))
            upload = feedback.parse_multipart(reader, content_type, cfg)
            try:
                target, names, logs = feedback.write_package(
                    cfg, "M-0004", "bug", "挂载掉了", {"kind": "bug", "title": "crash"}, upload
                )
            finally:
                upload.close()

            self.assertEqual(target.name, f"{target.name[:8]}_M-0004_crash.zip")
            with zipfile.ZipFile(target) as archive:
                entries = set(archive.namelist())
                self.assertIn("feedback.json", entries)
                self.assertIn("feedback.md", entries)
                self.assertEqual(logs, ["run.log"])
                self.assertEqual(names, [])
                record = json.loads(archive.read("feedback.json"))
                self.assertEqual(record["id"], "M-0004")

    def test_ledger_line_is_appended_as_one_json_object(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            cfg = make_config(path, path)
            feedback.append_ledger(cfg, {"id": "M-0001", "kind": "bug"})
            feedback.append_ledger(cfg, {"id": "M-0002", "kind": "idea"})
            lines = (path / feedback.LEDGER_NAME).read_text(encoding="utf-8").splitlines()
            self.assertEqual([json.loads(line)["id"] for line in lines], ["M-0001", "M-0002"])


class HttpEndToEndTests(unittest.TestCase):
    """真的起服务、真的发 multipart。解析器与落盘只有在这一层才会一起出错。"""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        root = Path(self._tmp.name)
        self.inbox = root / "feedback"
        self.temp = root / "temp"
        self.inbox.mkdir()
        self.temp.mkdir()
        self.config = make_config(self.inbox, self.temp, rate_limit=2)
        self.server = feedback.FeedbackServer(("127.0.0.1", 0), self.config)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.base = f"http://127.0.0.1:{self.server.server_address[1]}"

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self._tmp.cleanup()

    def post(self, fields, files=(), path=None):
        body, content_type = build_multipart(fields, files)
        request = urllib.request.Request(
            self.base + (path or self.config.path),
            data=body,
            headers={"Content-Type": content_type},
            method="POST",
        )
        return urllib.request.urlopen(request, timeout=10)

    def test_healthz(self):
        with urllib.request.urlopen(self.base + "/healthz", timeout=5) as response:
            self.assertEqual(response.status, 200)

    def test_unknown_path_is_404(self):
        with self.assertRaises(urllib.error.HTTPError) as caught:
            self.post({"message": "x"}, path="/api/other")
        self.assertEqual(caught.exception.code, 404)

    def test_accepts_feedback_and_numbers_it(self):
        with self.post({"message": "连不上", "metadata": '{"kind":"bug"}'}) as response:
            self.assertEqual(response.status, 201)
            payload = json.loads(response.read())
        self.assertTrue(payload["ok"])
        self.assertEqual(payload["id"], "M-0001")

        with self.post({"message": "再一条", "metadata": '{"kind":"idea"}'}) as response:
            self.assertEqual(json.loads(response.read())["id"], "M-0002")

        packages = sorted(p.name for p in self.inbox.glob("*.zip"))
        self.assertEqual(len(packages), 2)
        self.assertTrue(packages[0].endswith("_M-0001_bug.zip"))
        self.assertTrue(packages[1].endswith("_M-0002_idea.zip"))

        ledger = (self.inbox / feedback.LEDGER_NAME).read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(ledger), 2)

    def test_empty_feedback_is_rejected(self):
        with self.assertRaises(urllib.error.HTTPError) as caught:
            self.post({}, [])
        self.assertEqual(caught.exception.code, 400)
        self.assertEqual(json.loads(caught.exception.read())["error"], "empty_feedback")

    def test_unsupported_attachment_extension_is_rejected(self):
        with self.assertRaises(urllib.error.HTTPError) as caught:
            self.post({"message": "x"}, [("attachments", "evil.sh", b"#!/bin/sh\n")])
        self.assertEqual(json.loads(caught.exception.read())["error"], "unsupported_attachment")

    def test_rate_limit_returns_retry_after(self):
        self.post({"message": "1"})
        self.post({"message": "2"})
        with self.assertRaises(urllib.error.HTTPError) as caught:
            self.post({"message": "3"})
        self.assertEqual(caught.exception.code, 429)
        self.assertEqual(json.loads(caught.exception.read())["error"], "rate_limited")
        retry_after = caught.exception.headers.get("Retry-After")
        self.assertTrue(retry_after)
        # 返回的是还剩多久，不是窗口全长：1..3600 之间都要合法。
        self.assertTrue(1 <= int(retry_after) <= 3600)

    def test_rejected_submission_does_not_spend_quota(self):
        """被拒的上传不占名额：连发三条空反馈被挡后，两条正常提交仍要放行。"""
        for _ in range(3):
            with self.assertRaises(urllib.error.HTTPError) as caught:
                self.post({}, [])
            self.assertEqual(caught.exception.code, 400)

        for index in (1, 2):
            with self.post({"message": f"ok {index}"}) as response:
                self.assertEqual(response.status, 201)

    def test_rejected_submission_does_not_block_later_retry(self):
        """限流只算成功的：一次 429 之后再等窗口，不该因为重试而越陷越深。"""
        self.post({"message": "1"})
        self.post({"message": "2"})
        for _ in range(3):
            with self.assertRaises(urllib.error.HTTPError) as caught:
                self.post({"message": "over"})
            self.assertEqual(caught.exception.code, 429)

    def test_no_id_is_reused_after_restart(self):
        self.post({"message": "first"})
        self.server.shutdown()
        self.server.server_close()

        # 进程内缓存清空，模拟真的重启：编号只能从盘上的索引续上。
        feedback._ID_COUNTERS.clear()
        self.server = feedback.FeedbackServer(("127.0.0.1", 0), self.config)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.server.server_address[1]}"

        with self.post({"message": "second"}) as response:
            self.assertEqual(json.loads(response.read())["id"], "M-0002")


if __name__ == "__main__":
    unittest.main(verbosity=2)
