"""Guest half of test-desktop-vm.sh. No host credentials, real login or model calls."""

from __future__ import annotations

import base64
import ctypes as ct
import json
import os
import plistlib
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from typing import Any, ClassVar

HOME = Path.home()
BIN = HOME / "candidate.app/Contents/MacOS"
ROOT = HOME / "am-state"
CODEX = HOME / ".codex"


class WorkspaceAPI(BaseHTTPRequestHandler):
    labels: ClassVar[dict[str, str]] = {}
    history: ClassVar[list[tuple[str, int]]] = []
    refuse = ""

    def log_message(self, format: str, *args: Any) -> None:
        pass

    def do_GET(self) -> None:
        if "accounts/check" not in self.path:
            self.send_error(404)
            return
        accounts = [
            {
                "id": f"workspace-{name}",
                "workspace_backend_origin": "https://127.0.0.1:9",
                "account_routing_override": "NO_CONSTRAINT",
            }
            for name in ("a", "b")
        ]
        key = self.headers.get("Authorization", "").removeprefix("Bearer ")
        label = WorkspaceAPI.labels.get(key, "other")
        status = 401 if label == WorkspaceAPI.refuse else 200
        WorkspaceAPI.history.append((label, status))
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps({"accounts": accounts}).encode())


def request_service(method: str, **params: Any) -> dict[str, Any]:
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(10)
        client.connect(str(ROOT / "service.sock"))
        req = {
            "version": 1,
            "id": "guest",
            "method": "accounts." + method,
            "params": params,
        }
        client.sendall(json.dumps(req).encode() + b"\n")
        response = json.loads(client.makefile("rb").readline())
    return response


def directory(method: str, **params: Any) -> dict[str, Any]:
    response = request_service(method, **params)
    assert "error" not in response, (method, response.get("error", {}).get("message"))
    return response["result"]["directory"]


def wait_for(predicate: Callable[[], bool], timeout: float = 20) -> None:
    end = time.monotonic() + timeout
    while not predicate():
        assert time.monotonic() < end, "timeout"
        time.sleep(0.16)


@contextmanager
def running() -> Iterator[None]:
    with subprocess.Popen(
        [BIN / "auth-service", "serve", "--socket", ROOT / "service.sock", "--managed"],
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        env={**os.environ, "PATH": str(ROOT) + ":" + os.environ["PATH"]},
    ) as service:
        try:
            wait_for(
                lambda: (ROOT / "service.sock").exists() or service.poll() is not None
            )
            assert service.poll() is None
            yield
        finally:
            assert service.stdin is not None
            service.stdin.close()
            service.wait(timeout=20)


def endpoint() -> dict[str, Any]:
    return json.loads((ROOT / "desktop-server.json").read_text())


def session_dir(session: dict[str, Any]) -> Path:
    return Path("/private/tmp") / ("authbaton-" + session["nonce"])


def job_loaded(session: dict[str, Any]) -> bool:
    target = f"gui/{os.geteuid()}/io.github.wuxm5.authbaton.codex.{session['nonce']}"
    result = subprocess.run(
        ["/bin/launchctl", "print", target],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    return result.returncode == 0


def check_background_server(session: dict[str, Any]) -> None:
    # A windowless process can still be a regular Dock application. Check
    # LaunchServices while this instance is new, alongside the real desktop.
    apps = subprocess.check_output(["/usr/bin/lsappinfo", "list"], text=True)
    foreground = {
        int(line.split()[2])
        for line in apps.splitlines()
        if line.strip().startswith("pid = ") and 'type="Foreground"' in line
    }
    assert session["desktop"] in foreground
    assert session["server"] not in foreground, "CodexCLI appears in the Dock"
    assert job_loaded(session)
    assert not (session_dir(session) / "server.plist").exists()
    print("PASS only the desktop registers as a foreground app")


def state() -> dict[str, Any]:
    return directory("list")["desktop"]


def check_automation_owner(session: dict[str, Any]) -> None:
    """Exercise a real Apple Event through the private server in this clean VM."""
    # The guest has only the standard library. Use a short-lived WebSocket
    # client so no test command or permission check enters the production app.
    with socket.socket(socket.AF_UNIX) as client, client.makefile("rb") as stream:
        client.settimeout(12)
        client.connect(str(session_dir(session) / "app.sock"))
        key = base64.b64encode(os.urandom(16))
        client.sendall(
            b"GET /rpc HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
            b"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
            b"Sec-WebSocket-Key: " + key + b"\r\n\r\n"
        )
        assert b" 101 " in stream.readline()
        while stream.readline() not in (b"", b"\r\n"):
            pass

        def send(message: dict[str, Any]) -> None:
            payload = json.dumps(message).encode()
            size = len(payload)
            length = (
                bytes([128 + size]) if size < 126 else b"\xfe" + size.to_bytes(2, "big")
            )
            mask = os.urandom(4)
            masked = bytes(x ^ mask[i % 4] for i, x in enumerate(payload))
            client.sendall(b"\x81" + length + mask + masked)

        def call(seq: int, method: str, **params: Any) -> None:
            send({"id": seq, "method": method, "params": params})
            while True:
                opcode, size = stream.read(2)
                assert opcode == 0x81 and size < 128
                if size >= 126:
                    size = int.from_bytes(stream.read(2 if size == 126 else 8), "big")
                reply = json.loads(stream.read(size))
                if reply.get("id") == seq and "method" not in reply:
                    assert "result" in reply, method
                    return

        call(1, "initialize", clientInfo={"name": "vm_check", "version": "1"})
        send({"method": "initialized"})
        # Leave the permission dialog unanswered. We test who prompted,
        # regardless of whether the command times out or returns a result.
        call(
            2,
            "command/exec",
            command=[
                "/usr/bin/osascript",
                "-e",
                'tell application "Finder" to count windows',
            ],
            cwd=str(HOME),
            timeoutMs=3500,
            sandboxPolicy={"type": "dangerFullAccess"},
        )
    lines = subprocess.check_output(
        [
            "sudo",
            "-n",
            "/usr/bin/log",
            "show",
            "--style",
            "compact",
            "--info",
            "--last",
            "20s",
            "--predicate",
            'process == "tccd" AND eventMessage CONTAINS "AttributionChain"',
        ],
        text=True,
    ).splitlines()
    owner = "responsible={TCCDProcess: identifier=codex, pid=%d," % session["server"]
    assert any(
        owner in line
        and "identifier=com.apple.osascript," in line
        and "identifier=com.apple.finder," in line
        for line in lines
    ), "macOS did not attribute the Finder Apple Event to this Codex server"
    print("PASS macOS attributes Apple Events to the bundled Codex server")


# CoreGraphics window numbers in the disposable guest. No image or title is read.
ptr = ct.c_void_p
quartz = ct.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
cf = ct.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
quartz.CGWindowListCopyWindowInfo.restype = ptr
cf.CFPropertyListCreateData.argtypes = [ptr, ptr, ct.c_long, ct.c_ulong, ptr]
cf.CFPropertyListCreateData.restype = ptr
cf.CFDataGetLength.argtypes = [ptr]
cf.CFDataGetLength.restype = ct.c_long
cf.CFDataGetBytePtr.argtypes = [ptr]
cf.CFDataGetBytePtr.restype = ptr
cf.CFRelease.argtypes = [ptr]


def windows() -> list[int]:
    ws = quartz.CGWindowListCopyWindowInfo(17, 0)
    if not ws:
        return []
    data = cf.CFPropertyListCreateData(None, ws, 200, 0, None)
    assert data
    result = plistlib.loads(
        ct.string_at(cf.CFDataGetBytePtr(data), cf.CFDataGetLength(data))
    )
    cf.CFRelease(data)
    cf.CFRelease(ws)
    pid = endpoint()["desktop"]
    return [
        w["kCGWindowNumber"]
        for w in result
        if w["kCGWindowOwnerPID"] == pid and w["kCGWindowLayer"] == 0
    ]


def synthetic(name: str, generation: int = 1) -> str:
    claims = {
        "exp": int(time.time()) + 7200,
        "generation": generation,
        "email": name + "@example.invalid",
        "https://api.openai.com/auth": {
            "chatgpt_user_id": name,
            "chatgpt_account_id": "workspace-" + name,
            "chatgpt_plan_type": "pro",
        },
    }
    body = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
    return "synthetic." + body + ".synthetic"


def write_login(name: str, generation: int, path: Path) -> None:
    access = synthetic(name, generation)
    value = {
        "auth_mode": "chatgpt",
        # Without this timestamp the bundled app-server reports signed out,
        # even though "codex login status" accepts the same synthetic file.
        "last_refresh": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "tokens": {
            "access_token": access,
            "id_token": access,
            "refresh_token": "SYNTHETIC-LOCAL-ONLY",
            "account_id": "workspace-" + name,
        },
    }
    path.write_text(json.dumps(value))
    path.chmod(0o600)
    WorkspaceAPI.labels[access] = name + str(generation)


def idle() -> bool:
    d = directory("list")
    return not d["busy"] and not d["desktop"]["busy"]


def active(name: str) -> bool:
    d = directory("list")
    desktop = d["desktop"]
    action = desktop.get("action") or {}
    if action.get("state") == "failed":
        raise AssertionError(action.get("message"))
    return desktop["managed"] and any(
        a["label"] == name and a["native"] and a["id"] == desktop.get("selected")
        for a in d["accounts"]
    )


def managed_test() -> None:
    # Start with a real native login that AuthBaton has not been asked to manage yet.
    a = CODEX / "auth.json"
    write_login("a", 1, a)
    directory("desktop", enabled=True)
    wait_for(lambda: idle() and state().get("issue") == "closed")
    start = time.monotonic()
    directory("desktop_launch")
    wait_for(lambda: state()["connected"], 60)
    print(f"PASS cold start in {time.monotonic() - start:.2f}s")
    session = endpoint()
    check_background_server(session)
    addr = session_dir(session) / "app.sock"
    assert (ROOT / "desktop-server.json").stat().st_mode & 0o777 == 0o600
    assert set(session) == {
        "desktop",
        "server",
        "device",
        "inode",
        "supervisor",
        "nonce",
    }
    desktop_args = subprocess.check_output(
        ["/bin/ps", "-ww", "-p", str(session["desktop"]), "-o", "args="], text=True
    )
    assert "--remote-debugging" not in desktop_args and "port" not in state()
    port = subprocess.run(
        ["/usr/sbin/lsof", "-nP", "-iTCP:9522", "-sTCP:LISTEN"],
        capture_output=True,
        check=False,
    )
    assert port.returncode == 1 and not port.stdout and not port.stderr
    print("PASS no debugging flag or CDP listener")
    assert addr.is_socket() and addr.stat().st_mode & 0o777 == 0o600
    assert addr.parent.stat().st_mode & 0o777 == 0o700
    server = str(session["server"])
    parent = subprocess.check_output(
        ["/bin/ps", "-p", server, "-o", "ppid="], text=True
    )
    assert int(parent) == 1 and session["supervisor"] != 1
    marker = addr.with_name("launchd.stdin")
    assert marker.is_file() and marker.stat().st_size == 0
    assert marker.stat().st_mode & 0o777 == 0o600
    stdin = subprocess.check_output(
        ["/usr/sbin/lsof", "-nP", "-a", "-p", server, "-d", "0", "-Fn"], text=True
    )
    assert f"n{marker}" in stdin.splitlines(), stdin
    print("PASS private stdin identity of the launchd job")
    p = subprocess.run(
        [
            "/usr/sbin/lsof",
            "-nP",
            "-a",
            "-p",
            str(session["server"]),
            "-iTCP",
            "-sTCP:LISTEN",
        ],
        capture_output=True,
        check=False,
    )
    assert p.returncode == 1 and not p.stdout and not p.stderr
    args = subprocess.check_output(
        ["/bin/ps", "-ww", "-p", str(session["server"]), "-o", "args="], text=True
    )
    for arg in [
        "features.code_mode_host=true",
        "plugins.codex-app-tools@openai-bundled.mcp_servers.codex_app.enabled=true",
        "unified-computer-use@openai-bundled cua_repl",
        "node_repl",
        "artifact_session",
    ]:
        assert arg in args
    print("PASS private listener, no backend TCP port, desktop tool arguments")
    wait_for(lambda: "还没添加到 AuthBaton" in state()["message"])
    assert not state()["managed"]
    wait_for(lambda: bool(windows()))
    assert not state().get("selected")
    print("PASS dedicated backend and identity check")
    wait_for(idle)
    b = ROOT / "guest-b.json"
    write_login("b", 1, b)
    directory("import_file", path=str(b), label="b")
    wait_for(idle)
    assert not state()["managed"] and not state().get("selected")
    directory("import", provider="codex", label="a")
    ids = {row["label"]: row["id"] for row in directory("list")["accounts"]}
    print("PASS synthetic imports", len(ids))
    wait_for(lambda: active("a"), 40)
    assert endpoint() == session
    print("PASS first native login taken over automatically only after registration")
    wait_for(idle)
    wait_for(lambda: bool(windows()))
    before = windows()
    # The normal maintenance writer already put generation 2 in the native file.
    # Force a workspace lookup on the same account, refuse generation 1 once.
    write_login("a", 2, a)
    WorkspaceAPI.refuse = "a1"
    cfg = CODEX / "config.toml"
    cfg.write_text(cfg.read_text().replace("/backend-api/", "/second/backend-api/"))
    directory("activate", id=ids["a"], confirm=True)
    wait_for(lambda: idle() and active("a") and ("a2", 200) in WorkspaceAPI.history, 40)
    assert ("a1", 401) in WorkspaceAPI.history and endpoint() == session
    assert windows() == before
    print(
        "PASS same-account 401, new generation, same window",
        before,
        WorkspaceAPI.history[-3:],
    )
    write_login("b", 2, ROOT / "b-next.json")
    WorkspaceAPI.refuse = "b1"
    for name in ("b", "a"):
        wait_for(idle)
        directory("activate", id=ids[name], confirm=True)
        wait_for(lambda name=name: active(name), 40)
        assert endpoint() == session
        wait_for(lambda: bool(windows()))
        print("window after switch", name, windows())
        if name == "b":
            assert ("b1", 401) in WorkspaceAPI.history and (
                "b2",
                200,
            ) in WorkspaceAPI.history
            assert (
                json.loads(a.read_text())["tokens"]["access_token"]
                == json.loads((ROOT / "b-next.json").read_text())["tokens"][
                    "access_token"
                ]
            )
            assert (ROOT / "renewals").read_text().splitlines() == ["b"]
            print(
                "PASS 401 during switch; generation 2 committed once",
                WorkspaceAPI.history[-3:],
            )
        print("PASS selected", name)
    check_standalone(ids["b"])


def check_standalone(account_id: str) -> None:
    cli = Path(
        "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"
    )
    home = ROOT / "standalone"
    home.mkdir(mode=0o700)
    with subprocess.Popen(
        [cli, "app-server", "--listen", "stdio://"],
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        env={**os.environ, "CODEX_HOME": str(home)},
    ) as other:
        try:
            wait_for(idle)
            assert other.poll() is None and other.pid != endpoint()["server"]
            selected = state()["selected"]
            response = request_service("activate", id=account_id, confirm=True)
            if "error" in response:
                reason = response["error"]["message"]
            else:
                # A poll may start between list and activate. Keep the other
                # CLI alive until the queued switch reports its final result.
                wait_for(lambda: (state().get("action") or {}).get("id") == account_id)
                wait_for(lambda: state()["action"]["state"] in ("failed", "complete"))
                action = state()["action"]
                assert action["state"] == "failed"
                reason = action["message"]
            assert "独立 Codex CLI" in reason, reason
            assert other.poll() is None and state()["selected"] == selected
            assert state()["managed"] and state()["selected"] == selected
        finally:
            other.terminate()
            other.wait(timeout=10)
    print("PASS independent CLI still blocks switching")


def reopen_after_backend_exit(
    session: dict[str, Any], *, change_login: bool = False
) -> dict[str, Any]:
    selected = state()["selected"]
    binary = "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"
    assert (
        subprocess.check_output(
            ["/bin/ps", "-p", str(session["server"]), "-o", "comm="], text=True
        ).strip()
        == binary
    )
    os.kill(session["server"], signal.SIGTERM)
    wait_for(lambda: idle() and state().get("issue") == "reopen")
    wait_for(lambda: not session_dir(session).exists())
    assert not job_loaded(session)
    assert not state()["managed"] and state()["selected"] == selected
    if change_login:
        # Switch outside AuthBaton. The recorded selection and saved B are now both stale.
        auth = CODEX / "auth.json"
        write_login("b", 3, auth)
        latest = json.loads(auth.read_text())["tokens"]
    directory("desktop_launch")
    wait_for(lambda: active("b" if change_login else "a"), 60)
    fresh = endpoint()
    check_background_server(fresh)
    assert all(fresh[k] != session[k] for k in ("desktop", "server", "nonce"))
    if change_login:
        assert state()["selected"] != selected
        assert json.loads(auth.read_text())["tokens"] == latest
        assert ("b3", 200) in WorkspaceAPI.history
        print("PASS new native B overrides historical A without a manual switch")
    else:
        assert state()["selected"] == selected
        print("PASS backend loss revokes takeover; deliberate reopen restores selection")
    return fresh


def maintenance_cli() -> None:
    """Simulate the isolated B profile's official maintenance command."""
    assert HOME == Path("/Users/admin") and os.path.ismount(HOME / "am-input")
    for line in sys.stdin:
        request = json.loads(line)
        if "id" not in request:
            continue
        result = {}
        if request["method"] == "account/read":
            if request["params"].get("refreshToken"):
                dest = Path(os.environ["CODEX_HOME"]) / "auth.json"
                assert dest.is_relative_to(ROOT / "profiles")
                assert (
                    json.loads(dest.read_text())["tokens"]["account_id"]
                    == "workspace-b"
                )
                with (ROOT / "renewals").open("a") as out:
                    out.write("b\n")
                # Allow the desktop to replace its window during the request.
                time.sleep(0.65)
                shutil.copyfile(ROOT / "b-next.json", dest)
            result = {"account": {"type": "chatgpt"}}
        print(json.dumps({"id": request["id"], "result": result}), flush=True)


def main() -> None:
    if (
        not __debug__
        or HOME != Path("/Users/admin")
        or not os.path.ismount(HOME / "am-input")
        or Path(__file__).resolve() != HOME / "am-input/input/desktop-vm-smoke.py"
        or CODEX.exists()
        or ROOT.exists()
        or (HOME / "Library/Application Support/Codex").exists()
    ):
        raise SystemExit("requires a disposable clean guest from test-desktop-vm.sh")
    with Path("/Applications/ChatGPT.app/Contents/Info.plist").open("rb") as f:
        print("Desktop", plistlib.load(f)["CFBundleShortVersionString"])
    ROOT.mkdir(mode=0o700)
    CODEX.mkdir(mode=0o700)
    # Only the account maintenance command is simulated. The desktop backend
    # always runs the signed CLI inside the desktop bundle.
    (ROOT / "codex").write_text(
        f'#!/bin/sh\nexec /usr/bin/python3 -IB "{Path(__file__).resolve()}" maintenance\n'
    )
    (ROOT / "codex").chmod(0o700)
    with HTTPServer(("127.0.0.1", 0), WorkspaceAPI, bind_and_activate=False) as mock:
        socket.socket.bind(mock.socket, mock.server_address)
        mock.server_activate()
        threading.Thread(target=mock.serve_forever, daemon=True).start()
        port = mock.socket.getsockname()[1]
        (CODEX / "config.toml").write_text(
            f'chatgpt_base_url = "http://127.0.0.1:{port}/backend-api/"\n'
        )
        (CODEX / ".codex-global-state.json").write_text(
            '{"ambient-suggestions-enabled":false}'
        )
        with running():
            try:
                managed_test()
            except Exception:
                print("Workspace checks", WorkspaceAPI.history)
                print("desktop", state().get("message"), state().get("issue"))
                print(
                    "Accounts",
                    [
                        (a["label"], a.get("state"), a.get("message"))
                        for a in directory("list")["accounts"]
                    ],
                )
                for line in (ROOT / "desktop-log.jsonl").read_text().splitlines()[-14:]:
                    item = json.loads(line)
                    print(item["op"], item["reason"])
                raise
            session = endpoint()
        # A stale descriptor must never authorize a login. The genuine session
        # remains alive and can be reattached without reopening the desktop.
        descriptor = ROOT / "desktop-server.json"
        descriptor.write_text(json.dumps({**session, "inode": session["inode"] + 1}))
        with running():
            wait_for(lambda: state().get("issue") == "reopen")
            assert not state()["managed"] and not state()["connected"]
            print("PASS stale socket identity refused")
        descriptor.write_text(json.dumps(session))
        marker = session_dir(session) / "launchd.stdin"
        original = marker.rename(marker.with_suffix(".saved"))
        marker.touch(mode=0o600)
        with running():
            wait_for(lambda: state().get("issue") == "reopen")
            assert not state()["managed"] and not state()["connected"]
            print("PASS replacement stdin refused even with the real socket and PIDs")
            original.replace(marker)
            wait_for(lambda: active("a"))
            assert endpoint() == session
            print("PASS service restart preserves desktop and server")
            session = reopen_after_backend_exit(session)
            session = reopen_after_backend_exit(session, change_login=True)
            check_automation_owner(session)
        log = (ROOT / "desktop-log.jsonl").read_text()
        assert all(json.loads(line)["op"] != "login_signed_out" for line in log.splitlines())
        for secret in [
            "SYNTHETIC-",
            "synthetic.",
            "@example.invalid",
            "workspace-",
            "accessToken",
        ]:
            assert secret not in log
        print("PASS no synthetic credentials in desktop log")
        assert (
            subprocess.check_output(
                ["/bin/ps", "-p", str(session["desktop"]), "-o", "comm="], text=True
            ).strip()
            == "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT"
        )
        os.kill(session["desktop"], signal.SIGTERM)
        wait_for(lambda: not session_dir(session).exists())
        assert not job_loaded(session)
        assert (
            subprocess.run(
                ["/bin/ps", "-p", str(session["server"])],
                capture_output=True,
                check=False,
            ).returncode
            != 0
        )
        print("PASS desktop shutdown releases backend, job and socket")


if __name__ == "__main__":
    if sys.argv[1:] == ["maintenance"]:
        maintenance_cli()
    else:
        main()
