#!/usr/bin/env python3
"""Mooring 反馈接收服务。

收 multipart、落一个 zip、追加一行索引。只用标准库，Python 3.12+。
刻意不做：鉴权、自动清理、数据库、崩溃转储、运行日志回传。

契约：
  POST /api/mooring/feedback   multipart: message / metadata / logs / attachments
    -> 201 {"ok": true, "id": "M-0001"}
    -> 4xx {"error": "<short_code>"}
  GET  /healthz                -> 200 {"ok": true}

编号是单调递增的：用户在反馈页看到的 "M-0007" 要能直接对上盘上的文件名。
随机编号做不到这一点，也让"最近有多少条"这类问题必须解开 zip 才知道。
"""

from __future__ import annotations

import json
import math
import os
import re
import shutil
import socketserver
import sys
import tempfile
import threading
import time
import zipfile
from collections import defaultdict, deque
from dataclasses import dataclass
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote

try:  # 服务只跑在 Linux 容器里；Windows 上跑单测时没有 fcntl，退化成纯线程锁。
    import fcntl as _fcntl
except ImportError:  # pragma: no cover - 平台差异
    _fcntl = None

ALLOWED_EXTENSIONS = frozenset(
    {
        "png", "jpg", "jpeg", "webp", "gif", "bmp", "heic",
        "txt", "log", "md", "json", "csv", "yaml", "yml",
        "zip", "7z", "rar", "pdf",
    }
)
# 未知类型落到 other：客户端将来加了新分类，旧服务端也不该把这条反馈拒掉。
VALID_KINDS = frozenset({"bug", "idea", "other"})
BOUNDARY_PATTERN = re.compile(r"^[0-9A-Za-z'()+_,\-./:=? ]{1,70}$")
INVALID_FILENAME_CHARS = frozenset('<>:"/\\|?*')
ID_PATTERN = re.compile(r"^M-(\d{4,})$")
LEDGER_NAME = "feedback.jsonl"


@dataclass(frozen=True)
class Config:
    inbox: Path
    temp: Path
    path: str
    max_request_bytes: int
    max_attachment_bytes: int
    max_attachments: int
    max_metadata_bytes: int
    max_message_bytes: int
    max_logs: int
    max_header_bytes: int
    max_parts: int
    max_title_chars: int
    rate_limit: int
    rate_window_seconds: float


def config_from_env() -> Config:
    def integer(name: str, default: int) -> int:
        raw = os.environ.get(name)
        if raw is None or raw.strip() == "":
            return default
        try:
            value = int(raw)
        except ValueError:
            raise SystemExit(f"{name} 不是整数：{raw!r}")
        if value <= 0:
            raise SystemExit(f"{name} 必须大于 0")
        return value

    return Config(
        inbox=Path(os.environ.get("MOORING_INBOX", "/data")),
        temp=Path(os.environ.get("MOORING_TEMP", "/work")),
        path=os.environ.get("MOORING_PATH", "/api/mooring/feedback"),
        max_request_bytes=integer("MOORING_MAX_REQUEST_BYTES", 409 * 1024 * 1024),
        max_attachment_bytes=integer("MOORING_MAX_ATTACHMENT_BYTES", 50 * 1024 * 1024),
        max_attachments=integer("MOORING_MAX_ATTACHMENTS", 8),
        max_metadata_bytes=integer("MOORING_MAX_METADATA_BYTES", 16 * 1024),
        max_message_bytes=integer("MOORING_MAX_MESSAGE_BYTES", 64 * 1024),
        max_logs=integer("MOORING_MAX_LOGS", 8),
        max_header_bytes=integer("MOORING_MAX_HEADER_BYTES", 16 * 1024),
        max_parts=integer("MOORING_MAX_PARTS", 32),
        max_title_chars=integer("MOORING_MAX_TITLE_CHARS", 60),
        # 10 条/小时挡不住脚本，却能挡住真人：单人一天集中反馈十几条是常态，
        # 实测这台机器一天收到 16 条。30 条/小时对脚本仍紧（脚本一分钟就能刷满）。
        rate_limit=integer("MOORING_RATE_LIMIT", 30),
        rate_window_seconds=float(os.environ.get("MOORING_RATE_WINDOW_SECONDS", "3600")),
    )


class HttpError(Exception):
    """带 HTTP 状态与短错误码的拒绝。错误码原样回给客户端，客户端只认这几种。"""

    def __init__(self, status: int, code: str) -> None:
        super().__init__(code)
        self.status = status
        self.code = code


# ---------------------------------------------------------------- multipart

class BodyReader:
    """带背压的请求体读取：一个 pushback 缓冲 + 总量上限。

    pushback 是必需的：扫描 boundary 时会多读几 KB，这部分不属于当前 part，
    必须还给下一次读取。用缓冲而不是 seek，才能在不可 seek 的 socket 上工作。
    """

    def __init__(self, raw, limit: int) -> None:
        self._raw = raw
        self._pending = b""
        self._limit = limit      # Content-Length：缓冲区不知道长度，必须自己封顶
        self._seen = 0

    def read(self, size: int = 65536) -> bytes:
        if self._pending:
            chunk, self._pending = self._pending[:size], self._pending[size:]
            return chunk
        remaining = self._limit - self._seen
        if remaining <= 0:
            return b""
        # read(n) 会死等 n 字节，请求尾巴不足时永远卡住；必须按剩余长度截断。
        chunk = self._raw.read(min(size, remaining))
        if not chunk:
            return b""
        self._seen += len(chunk)
        return chunk

    def unread(self, data: bytes) -> None:
        if data:
            self._pending = data + self._pending


def read_exact(reader: BodyReader, size: int) -> bytes:
    buffer = b""
    while len(buffer) < size:
        chunk = reader.read(size - len(buffer))
        if not chunk:
            raise HttpError(400, "invalid_multipart")
        buffer += chunk
    return buffer


def read_until(reader: BodyReader, marker: bytes, cap: int) -> bytes:
    """读到 marker 之前，消费掉 marker。用于 preamble 与小字段（有内存上限）。"""
    buffer = bytearray()
    keep = len(marker) - 1
    while True:
        chunk = reader.read(65536)
        if not chunk:
            raise HttpError(400, "invalid_multipart")
        buffer += chunk
        index = buffer.find(marker)
        if index >= 0:
            data = bytes(buffer[:index])
            reader.unread(bytes(buffer[index + len(marker):]))
            if len(data) > cap:
                raise HttpError(400, "invalid_multipart")
            return data
        # 允许“半个 marker”跨块，其余超过上限即视为坏客户端。
        if len(buffer) > cap + keep:
            raise HttpError(400, "invalid_multipart")


def copy_until(reader: BodyReader, sink, marker: bytes, cap: int) -> int:
    """把 marker 之前的内容流式写进 sink，返回字节数；不在内存里堆整个附件。"""
    keep = len(marker) - 1
    tail = b""
    total = 0
    while True:
        chunk = reader.read(262144)
        if not chunk:
            raise HttpError(400, "invalid_multipart")
        buffer = tail + chunk
        index = buffer.find(marker)
        if index >= 0:
            data = buffer[:index]
            total += len(data)
            if total > cap:
                raise HttpError(400, "attachment_too_large")
            sink.write(data)
            reader.unread(buffer[index + len(marker):])
            return total
        emit = len(buffer) - keep
        if emit <= 0:
            tail = buffer
            continue
        total += emit
        if total > cap:
            raise HttpError(400, "attachment_too_large")
        sink.write(buffer[:emit])
        tail = buffer[emit:]


def parse_headers(blob: bytes) -> dict:
    headers = {}
    for line in blob.decode("latin-1").split("\r\n"):
        if not line or ":" not in line:
            continue
        name, _, value = line.partition(":")
        headers[name.strip().lower()] = value.strip()
    return headers


def parse_disposition(value: str):
    """返回 (field_name, filename)。filename 为 None 表示普通字段。"""
    if not value:
        return None, None
    name = None
    filename = None
    for part in value.split(";")[1:]:
        key, _, raw = part.partition("=")
        key = key.strip().lower()
        raw = raw.strip()
        if len(raw) >= 2 and raw[0] == raw[-1] == '"':
            raw = raw[1:-1]
        if key == "name":
            name = raw
        elif key == "filename":
            filename = raw
        elif key == "filename*":
            # RFC 5987：UTF-8''%E4%B8%AD.png
            _, _, encoded = raw.partition("''")
            filename = unquote(encoded or raw)
    return name, filename


def extract_boundary(content_type: str) -> bytes:
    if not content_type or not content_type.lower().startswith("multipart/form-data"):
        raise HttpError(400, "invalid_multipart")
    for part in content_type.split(";")[1:]:
        key, _, value = part.partition("=")
        if key.strip().lower() != "boundary":
            continue
        boundary = value.strip().strip('"')
        if not BOUNDARY_PATTERN.match(boundary):
            raise HttpError(400, "invalid_multipart")
        return boundary.encode("latin-1")
    raise HttpError(400, "invalid_multipart")


class Upload:
    """一次已解析的请求。附件与日志都落在临时文件里，交给调用方决定去留。"""

    def __init__(self) -> None:
        self.fields = {}
        self.files = []          # [(原始文件名, 临时文件, 字节数)]
        self.logs = []           # 同上，客户端勾了“附带诊断日志”才有
        self._closed = False

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        for _, handle, _ in self.files + self.logs:
            try:
                handle.close()
            except Exception:
                pass

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


def parse_multipart(reader: BodyReader, content_type: str, cfg: Config) -> Upload:
    boundary = extract_boundary(content_type)
    delimiter = b"--" + boundary
    body_marker = b"\r\n" + delimiter

    upload = Upload()
    read_until(reader, delimiter, 1024)  # preamble，正常为空
    parts = 0

    while True:
        marker = read_exact(reader, 2)
        if marker == b"--":
            try:
                read_until(reader, b"\r\n", 2)  # 收尾 CRLF，缺了也接受
            except HttpError:
                pass
            return upload
        if marker != b"\r\n":
            upload.close()
            raise HttpError(400, "invalid_multipart")

        parts += 1
        if parts > cfg.max_parts:
            upload.close()
            raise HttpError(400, "invalid_multipart")

        header_blob = read_until(reader, b"\r\n\r\n", cfg.max_header_bytes)
        name, filename = parse_disposition(parse_headers(header_blob).get("content-disposition", ""))
        if not name:
            upload.close()
            raise HttpError(400, "invalid_multipart")

        if filename is None:
            cap = cfg.max_metadata_bytes if name == "metadata" else cfg.max_message_bytes
            try:
                upload.fields[name] = read_until(reader, body_marker, cap)
            except HttpError as error:
                upload.close()
                # 字段超限对客户端来说是“元数据不合法”，不是“multipart 坏了”。
                if error.status == 400 and name == "metadata":
                    raise HttpError(400, "invalid_metadata")
                raise
            continue

        if name not in ("attachments", "logs"):
            # 未知的文件字段：读掉以避免破坏流，但不保存。
            with tempfile.TemporaryFile(dir=str(cfg.temp)) as discard:
                copy_until(reader, discard, body_marker, cfg.max_attachment_bytes)
            continue

        handle = tempfile.TemporaryFile(dir=str(cfg.temp))
        try:
            size = copy_until(reader, handle, body_marker, cfg.max_attachment_bytes)
        except Exception:
            handle.close()
            upload.close()
            raise
        handle.seek(0)

        if name == "logs":
            upload.logs.append((filename, handle, size))
            if len(upload.logs) > cfg.max_logs:
                upload.close()
                raise HttpError(400, "too_many_logs")
            continue

        upload.files.append((filename, handle, size))
        if len(upload.files) > cfg.max_attachments:
            upload.close()
            raise HttpError(400, "too_many_attachments")


# ---------------------------------------------------------------- packaging

def sanitize_filename(raw: str) -> str:
    """只留文件名本身：客户端给的名字可能带路径、控制字符或全角符号。"""
    name = (raw or "").replace("\\", "/").split("/")[-1]
    cleaned = "".join("_" if (ch in INVALID_FILENAME_CHARS or ord(ch) < 32) else ch for ch in name)
    cleaned = cleaned.strip().strip(".")
    if not cleaned:
        return "attachment"
    if len(cleaned) > 80:
        stem, dot, extension = cleaned.rpartition(".")
        cleaned = (stem[: 80 - len(extension) - 1] + "." + extension) if dot and len(extension) <= 8 else cleaned[:80]
    return cleaned


def unique_name(taken: set, name: str) -> str:
    candidate = name
    stem, dot, extension = name.rpartition(".")
    suffix = 2
    while candidate.lower() in taken:
        candidate = f"{stem}-{suffix}.{extension}" if dot else f"{name}-{suffix}"
        suffix += 1
    taken.add(candidate.lower())
    return candidate


def slug_from_title(title: str, fallback: str, max_chars: int) -> str:
    """把一句话标题压成文件名里的 slug。

    文件名必须能用 scp 带到别的机器上，所以只允许 ASCII；
    标题是中文时 slug 退化成 kind，宁可少信息也不要出现乱码文件名。
    """
    ascii_only = "".join(ch if (ch.isascii() and ch.isalnum()) else "-" for ch in (title or "").lower())
    collapsed = re.sub(r"-{2,}", "-", ascii_only).strip("-")
    if not collapsed:
        return fallback
    return collapsed[:max_chars].strip("-") or fallback


def build_markdown(feedback_id: str, kind: str, message: str, metadata: dict, names, log_names) -> str:
    lines = [
        f"# Mooring 反馈 {feedback_id}",
        "",
        f"- 类型: {kind}",
        f"- 时间: {metadata.get('receivedAtUtc', '')}",
        f"- 程序: {metadata.get('appVersion', 'unknown')}",
        f"- 平台: {metadata.get('platform', 'unknown')}/{metadata.get('arch', 'unknown')}",
        f"- 附件: {', '.join(names) if names else '无'}",
        f"- 日志: {', '.join(log_names) if log_names else '未附带'}",
        "",
        "## 反馈内容",
        "",
        message or "（未填写，仅附件）",
        "",
        "## 客户端元数据",
        "",
        "```json",
        json.dumps(metadata, ensure_ascii=False, indent=2),
        "```",
        "",
    ]
    return "\n".join(lines)


def package_name(feedback_id: str, slug: str, received: datetime) -> str:
    return f"{received.strftime('%Y%m%d')}_{feedback_id}_{slug}.zip"


def write_package(cfg: Config, feedback_id: str, kind: str, message: str, metadata: dict, upload: Upload):
    stamp = datetime.now()
    slug = slug_from_title(metadata.get("title", ""), kind, cfg.max_title_chars)
    target = cfg.inbox / package_name(feedback_id, slug, stamp)

    # 两步落盘：先写隐藏临时名，成功后再改名。半截 zip 不能以正式名出现在盘上，
    # 否则「有这个文件」就等于「这条反馈完整」这个判断会失效。
    temporary = cfg.inbox / f".tmp-{feedback_id}.zip"

    taken = set()
    names = [unique_name(taken, sanitize_filename(original)) for original, _, _ in upload.files]
    log_names = [unique_name(taken, sanitize_filename(original)) for original, _, _ in upload.logs]
    try:
        with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
            record = {"id": feedback_id, "kind": kind, "message": message, "metadata": metadata}
            archive.writestr("feedback.json", json.dumps(record, ensure_ascii=False, indent=2))
            archive.writestr(
                "feedback.md",
                build_markdown(feedback_id, kind, message, metadata, names, log_names),
            )

            for (original, handle, _), name in zip(upload.logs, log_names):
                handle.seek(0)
                with archive.open(f"logs/{name}", "w") as sink:
                    shutil.copyfileobj(handle, sink, length=262144)

            for (original, handle, _), name in zip(upload.files, names):
                handle.seek(0)
                with archive.open(f"attachments/{name}", "w") as sink:
                    shutil.copyfileobj(handle, sink, length=262144)
        os.replace(temporary, target)
    except Exception:
        try:
            temporary.unlink()
        except OSError:
            pass
        raise
    return target, names, log_names


# ---------------------------------------------------------------- state

class RateLimiter:
    """按来源 IP 的滑动窗口，只有落盘成功的提交才占名额。

    键优先取反代带来的真实 IP：容器看到的对端是反代，用对端地址会让所有用户共用一个桶。

    先预留、失败再撤回：上传失败的请求（包太大、附件格式不对、内部错误）不该吃配额。
    早先在解析请求体之前就扣，测试时失败几次额度就耗光，真正要提交时反而被挡在门外。
    """

    def __init__(self, limit: int, window_seconds: float) -> None:
        self._limit = limit
        self._window = window_seconds
        self._hits: dict[str, deque[tuple[float, int]]] = defaultdict(deque)
        self._lock = threading.Lock()
        self._last_sweep = time.monotonic()
        self._seq = 0

    def reserve(self, key: str) -> int | None:
        """占一个名额。放行返回票据，已满返回 None。"""
        now = time.monotonic()
        with self._lock:
            hits = self._hits[key]
            while hits and now - hits[0][0] > self._window:
                hits.popleft()
            if len(hits) >= self._limit:
                return None
            self._seq += 1
            token = self._seq
            hits.append((now, token))
            if now - self._last_sweep > self._window:
                self._last_sweep = now
                self._sweep(now)
            return token

    def release(self, key: str, token: int) -> None:
        """撤回没有落盘的占位。"""
        with self._lock:
            hits = self._hits.get(key)
            if not hits:
                return
            for index, (_, held) in enumerate(hits):
                if held == token:
                    del hits[index]
                    break
            if not hits:
                self._hits.pop(key, None)

    def retry_after(self, key: str) -> int:
        """最早一条滑出窗口就能再放一条，不必等满整个窗口。"""
        now = time.monotonic()
        with self._lock:
            hits = self._hits.get(key)
            if not hits:
                return 1
            while hits and now - hits[0][0] > self._window:
                hits.popleft()
            if not hits:
                return 1
            return max(1, int(math.ceil(self._window - (now - hits[0][0]))))

    def _sweep(self, now: float) -> None:
        for other, bucket in list(self._hits.items()):
            while bucket and now - bucket[0][0] > self._window:
                bucket.popleft()
            if not bucket:
                self._hits.pop(other, None)


LEDGER_LOCK = threading.Lock()
ID_LOCK = threading.Lock()
_ID_COUNTERS: dict[str, int] = {}


def next_id(inbox: Path) -> str:
    """从上一条索引行推出下一个编号。

    编号必须跨重启连续：反查一份用户报上来的 "M-0003" 时，如果重启后从 M-0001
    重新开始，盘上就会出现两个 M-0003。所以顺序是「读索引最大值 → 再分配」。
    """
    highest = 0
    ledger = inbox / LEDGER_NAME
    if ledger.exists():
        with open(ledger, "r", encoding="utf-8", errors="replace") as handle:
            for line in handle:
                try:
                    entry = json.loads(line)
                except json.JSONDecodeError:
                    continue
                match = ID_PATTERN.match(str(entry.get("id", "")))
                if match:
                    highest = max(highest, int(match.group(1)))
    return f"M-{highest + 1:04d}"


def allocate_id(inbox: Path) -> str:
    """分配一个不重复的编号。

    只在内存里推进，不占着锁等 zip 写完：大附件要写几十秒，把它关进锁里
    会让并发提交排队到超时。代价是写盘失败的编号留个空洞——空洞无害，
    重号有害。
    """
    key = str(inbox)
    with ID_LOCK:
        current = _ID_COUNTERS.get(key)
        if current is None:
            current = int(next_id(inbox).split("-", 1)[1])
        _ID_COUNTERS[key] = current + 1
        return f"M-{current:04d}"


def append_ledger(cfg: Config, entry: dict) -> None:
    path = cfg.inbox / LEDGER_NAME
    line = json.dumps(entry, ensure_ascii=False, separators=(",", ":")) + "\n"
    with LEDGER_LOCK:
        with open(path, "a", encoding="utf-8", newline="\n") as handle:
            if _fcntl is not None:
                _fcntl.flock(handle.fileno(), _fcntl.LOCK_EX)
            handle.write(line)
            handle.flush()
            os.fsync(handle.fileno())
            if _fcntl is not None:
                _fcntl.flock(handle.fileno(), _fcntl.LOCK_UN)


# ---------------------------------------------------------------- http

class Handler(BaseHTTPRequestHandler):
    server_version = "MooringFeedback/1"
    protocol_version = "HTTP/1.1"

    # 不打印客户端 IP，也不打印正文：反馈内容属个人信息，日志只留结果码。
    def log_request(self, code="-", size="-"):
        sys.stderr.write(f"{self.log_date_time_string()} {self.command} {self.path} {code}\n")

    def log_error(self, fmt, *args):
        sys.stderr.write(f"{self.log_date_time_string()} {fmt % args}\n")

    def _respond(self, status: int, payload: dict, extra_headers=None) -> None:
        body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "close")
        for name, value in (extra_headers or {}).items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def _fail(self, error: HttpError, key: str = "") -> None:
        headers = (
            {"Retry-After": str(self.server.limiter.retry_after(key))}
            if error.status == 429 and key
            else None
        )
        self._respond(error.status, {"error": error.code}, headers)

    def do_GET(self) -> None:
        if self.path.split("?", 1)[0] != "/healthz":
            self._respond(404, {"error": "not_found"})
            return
        cfg = self.server.config
        if not os.access(cfg.inbox, os.W_OK):
            self._respond(503, {"error": "inbox_unavailable"})
            return
        self._respond(200, {"ok": True})

    def do_POST(self) -> None:
        cfg = self.server.config
        self.close_connection = True  # 不猜 keep-alive；一次请求一条连接最省心
        if self.path.split("?", 1)[0] != cfg.path:
            self._respond(404, {"error": "not_found"})
            return

        client_ip = (
            self.headers.get("X-Real-IP")
            or (self.headers.get("X-Forwarded-For") or "").split(",")[0].strip()
            or self.client_address[0]
        )
        ticket = self.server.limiter.reserve(client_ip)
        if ticket is None:
            self._fail(HttpError(429, "rate_limited"), client_ip)
            return

        saved = False
        try:
            length_header = self.headers.get("Content-Length")
            if length_header is None:
                raise HttpError(411, "length_required")
            try:
                length = int(length_header)
            except ValueError:
                raise HttpError(400, "invalid_content_length")
            if length <= 0:
                raise HttpError(400, "empty_feedback")
            if length > cfg.max_request_bytes:
                raise HttpError(413, "request_too_large")

            reader = BodyReader(self.rfile, length)
            with parse_multipart(reader, self.headers.get("Content-Type", ""), cfg) as upload:
                message = upload.fields.get("message", b"").decode("utf-8", "replace").strip()
                metadata = {}
                metadata_raw = upload.fields.get("metadata", b"")
                if metadata_raw:
                    try:
                        parsed = json.loads(metadata_raw.decode("utf-8"))
                    except (UnicodeDecodeError, json.JSONDecodeError):
                        raise HttpError(400, "invalid_metadata")
                    if not isinstance(parsed, dict):
                        raise HttpError(400, "invalid_metadata")
                    if len(json.dumps(parsed)) > cfg.max_metadata_bytes:
                        raise HttpError(400, "invalid_metadata")
                    metadata = parsed

                if not message and not upload.files and not upload.logs:
                    raise HttpError(400, "empty_feedback")

                for original, _, size in upload.files:
                    extension = sanitize_filename(original).rpartition(".")[2].lower()
                    if extension not in ALLOWED_EXTENSIONS or size <= 0:
                        raise HttpError(400, "unsupported_attachment")

                kind = metadata.get("kind")
                if kind not in VALID_KINDS:
                    kind = "other"

                received_at = datetime.now(timezone.utc)
                received = received_at.isoformat(timespec="seconds")
                metadata = dict(metadata, kind=kind, receivedAtUtc=received)

                feedback_id = allocate_id(cfg.inbox)
                target, names, log_names = write_package(
                    cfg, feedback_id, kind, message, metadata, upload
                )
                append_ledger(
                    cfg,
                    {
                        "id": feedback_id,
                        "kind": kind,
                        "receivedAtUtc": received,
                        "bytes": target.stat().st_size,
                        "attachments": len(names),
                        "logs": len(log_names),
                        "messageChars": len(message),
                    },
                )

                saved = True  # 包已落盘：这一条才占名额，后面的响应失败不退还
                sys.stderr.write(
                    f"{self.log_date_time_string()} saved {feedback_id} kind={kind} "
                    f"bytes={target.stat().st_size} attachments={len(names)} logs={len(log_names)}\n"
                )
                self._respond(201, {"ok": True, "id": feedback_id})
        except HttpError as error:
            self._fail(error)
        except Exception as exception:  # noqa: BLE001 - 任何异常都不能拖垮进程
            sys.stderr.write(f"{self.log_date_time_string()} internal error: {type(exception).__name__}\n")
            self._respond(500, {"error": "internal_error"})
        finally:
            if not saved:
                self.server.limiter.release(client_ip, ticket)


class FeedbackServer(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, address, config: Config) -> None:
        super().__init__(address, Handler)
        self.config = config
        self.limiter = RateLimiter(config.rate_limit, config.rate_window_seconds)

    def server_bind(self) -> None:
        # 标准实现会对监听地址做反向解析，在没有 DNS 的容器或断网机器上会卡住启动。
        # 本服务按 Host 头分发，不需要 FQDN，直接给定值。
        socketserver.TCPServer.server_bind(self)
        self.server_name = "mooring-feedback"
        self.server_port = self.server_address[1]


def main() -> int:
    config = config_from_env()
    config.inbox.mkdir(parents=True, exist_ok=True)
    config.temp.mkdir(parents=True, exist_ok=True)
    if not os.access(config.inbox, os.W_OK) or not os.access(config.temp, os.W_OK):
        sys.stderr.write(f"落地目录不可写：{config.inbox}\n")
        return 1

    bind = os.environ.get("MOORING_BIND", "0.0.0.0")
    port = int(os.environ.get("MOORING_PORT", "8080"))
    server = FeedbackServer((bind, port), config)
    sys.stderr.write(
        f"mooring-feedback listening on {bind}:{port} path={config.path} inbox={config.inbox} "
        f"max_request={config.max_request_bytes} max_attachment={config.max_attachment_bytes} "
        f"max_attachments={config.max_attachments} rate={config.rate_limit}/{config.rate_window_seconds}s\n"
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
