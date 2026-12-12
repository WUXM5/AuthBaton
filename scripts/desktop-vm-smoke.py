"""Guest half of test-desktop-vm.sh. No host credentials, real login or model calls."""

from __future__ import annotations

import base64
import hashlib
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


def state() -> dict[str, Any]:
    return directory("list")["desktop"]


def bridge(operation: str, **params: Any) -> dict[str, Any]:
    data = json.dumps(
        {
            "operation": operation,
            "port": 9522,
            "desktopPid": endpoint()["desktop"],
            "params": params,
        }
    ).encode()
    value = json.loads(
        subprocess.check_output([BIN / "desktop-bridge"], input=data, timeout=50)
    )
    assert value.get("ok") is True, (operation, value.get("code"))
    return value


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
    with socket.socket() as unrelated:
        unrelated.bind(("127.0.0.1", 9522))
        unrelated.listen()
        directory("desktop", enabled=True, port=9522)
        wait_for(lambda: idle() and state().get("issue") == "other")
        assert not state()["connected"]
        print("PASS unrelated listener refused")
    wait_for(lambda: idle() and state().get("issue") == "port")
    start = time.monotonic()
    directory("desktop_launch")
    wait_for(lambda: state()["connected"], 60)
    print(f"PASS cold start in {time.monotonic() - start:.2f}s")
    session = endpoint()
    addr = Path("/private/tmp") / ("authbaton-" + session["nonce"]) / "app.sock"
    assert (ROOT / "desktop-server.json").stat().st_mode & 0o777 == 0o600
    assert set(session) == {"desktop", "server", "device", "inode", "port", "nonce"}
    assert addr.is_socket() and addr.stat().st_mode & 0o777 == 0o600
    assert addr.parent.stat().st_mode & 0o777 == 0o700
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
    assert not state()["managed"]
    assert bridge("preflight")["signedOut"]
    print("PASS dedicated backend and identity check")
    wait_for(idle)
    a = CODEX / "auth.json"
    b = ROOT / "guest-b.json"
    write_login("b", 1, b)
    directory("import_file", path=str(b), label="b")
    wait_for(idle)
    write_login("a", 1, a)
    directory("import", provider="codex", label="a")
    ids = {row["label"]: row["id"] for row in directory("list")["accounts"]}
    print("PASS synthetic imports", len(ids))
    wait_for(idle)
    if not active("a"):
        directory("activate", id=ids["a"], confirm=True)
    wait_for(lambda: active("a"), 40)
    print("PASS native account A adopted")
    before = bridge("poll")
    assert before["owner"] == "codex:a:workspace-a"
    # The normal maintenance writer already put generation 2 in the native file.
    # Force a workspace lookup on the same account, refuse generation 1 once.
    write_login("a", 2, a)
    WorkspaceAPI.refuse = "a1"
    cfg = CODEX / "config.toml"
    cfg.write_text(cfg.read_text().replace("/backend-api/", "/second/backend-api/"))
    result = bridge("bind", owner=before["owner"])
    print("renewal outcome", result.get("account"), WorkspaceAPI.history[-4:])
    after = bridge("poll")
    assert result.get("account") == "ok" and ("a1", 401) in WorkspaceAPI.history
    assert ("a2", 200) in WorkspaceAPI.history
    assert (
        before["instance"] == after["instance"] and before["target"] == after["target"]
    )
    assert before["owner"] == after["owner"] and after["hash"] != before["hash"]
    assert (
        after["hash"]
        == hashlib.sha256(
            json.loads(a.read_text())["tokens"]["access_token"].encode()
        ).hexdigest()
    )
    print("PASS actual service 401 recovery; same page, new generation")
    write_login("b", 2, ROOT / "b-next.json")
    WorkspaceAPI.refuse = "b1"
    for name in ("b", "a"):
        wait_for(idle)
        directory("activate", id=ids[name], confirm=True)
        wait_for(lambda name=name: active(name), 40)
        current = bridge("poll")
        assert (
            current["owner"]
            == current["boundOwner"]
            == "codex:" + name + ":workspace-" + name
        )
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
            new_access = json.loads(a.read_text())["tokens"]["access_token"]
            assert current["hash"] == hashlib.sha256(new_access.encode()).hexdigest()
            assert (ROOT / "renewals").read_text().splitlines() == ["b"]
            print(
                "PASS 401 during switch; generation 2 committed once",
                WorkspaceAPI.history[-3:],
            )
        print("PASS selected", name)
    batch = {
        "instance": current["instance"],
        "owner": current["owner"],
        "targetOwner": "codex:b:workspace-b",
        "batchId": "guest-batch",
    }
    assert bridge("auto_prepare", **batch)["tasks"] == []
    assert bridge("auto_verify", **batch)["tasks"] == []
    assert bridge("auto_cancel", **batch)["cancelled"]
    print("PASS empty automatic batch")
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
            assert (
                state()["managed"] and bridge("poll")["owner"] == "codex:a:workspace-a"
            )
        finally:
            other.terminate()
            other.wait(timeout=10)
    print("PASS independent CLI still blocks switching")


def reopen_after_backend_exit(session: dict[str, Any]) -> dict[str, Any]:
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
    assert not state()["managed"] and state()["selected"] == selected
    directory("desktop_launch")
    wait_for(lambda: active("a"), 60)
    fresh = endpoint()
    assert all(fresh[k] != session[k] for k in ("desktop", "server", "nonce"))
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
            wait_for(lambda: active("a"))
            assert endpoint() == session
            print("PASS service restart preserves desktop and server")
            session = reopen_after_backend_exit(session)
        log = (ROOT / "desktop-log.jsonl").read_text()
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
        wait_for(
            lambda: (
                not (Path("/private/tmp") / ("authbaton-" + session["nonce"])).exists()
            )
        )
        assert (
            subprocess.run(
                ["/bin/ps", "-p", str(session["server"])],
                capture_output=True,
                check=False,
            ).returncode
            != 0
        )
        print("PASS desktop shutdown releases backend and socket")


if __name__ == "__main__":
    if sys.argv[1:] == ["maintenance"]:
        maintenance_cli()
    else:
        main()
