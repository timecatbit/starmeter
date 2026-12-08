"""Run after cargo build -p starmeter-hub -p starmeter-engine on macOS or Linux.

Uses the two debug binaries, a temporary home and synthetic data. No account or network service is needed.
"""
import json
import os
import socket
import subprocess
import tempfile
import time
import urllib.request
from contextlib import ExitStack
from pathlib import Path

BIN = Path(__file__).resolve().parents[1] / "target" / "debug"
TOKEN = "local-hub-test"
http = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def wait_for(read, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            value = read()
            if value:
                return value
        except OSError:
            pass
        time.sleep(0.2)
    raise AssertionError(f"Timed out waiting for {read.__name__} after {seconds}s")


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(4)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def exercise(home, processes):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        address = f"127.0.0.1:{listener.getsockname()[1]}"
    url = "http://" + address
    state = home / "config"
    log_folder = home / "magpie"
    state.mkdir()
    log_folder.mkdir()
    env = {"HOME": str(home), "PATH": os.defpath, "OCX_STATE_DIR": str(state),
           "OCX_CACHE_DIR": str(home / "cache"), "XDG_CONFIG_HOME": str(home / "xdg")}
    (state / "preferences.json").write_text(json.dumps({
        "schema": 1, "visible": ["summary", "magpie"], "paths": {"magpie": str(log_folder)}
    }))

    def append_output(tokens):
        event = {"t": time.time(), "agent": "claude", "model": "sample", "provider": "synthetic",
                 "in": 100, "out": tokens, "status": 200}
        with (log_folder / "usage.jsonl").open("a") as log:
            log.write(json.dumps(event) + "\n")

    def start(command):
        process = subprocess.Popen(command, env=env, stdout=subprocess.DEVNULL)
        processes.callback(stop, process)
        return process

    def api(path, data=None):
        body = None if data is None else json.dumps(data).encode()
        req = urllib.request.Request(url + "/api/v1/" + path, data=body, headers={
            "Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"
        })
        with http.open(req, timeout=4) as response:
            return json.load(response)

    def cli_device(watch=False):
        status = api("status?watch=" + ("1" if watch else "0"))
        return next((d for d in status["devices"] if d["name"] == "CLI"), {})

    def desktop():
        return api("heartbeat", {"device": "desktop", "name": "Desktop", "live": True})

    start([BIN / "starmeter-hub", "--listen", address, "--data", home / "hub", "--agent-token", TOKEN])
    wait_for(lambda: api("status"), 6)
    append_output(90)
    agent = [BIN / "starmeter-engine", "cli", "agent"]
    subprocess.run([*agent, "init", "--hub", url, "--token", TOKEN, "--name", "CLI"], env=env, check=True)
    reporter = start([*agent, "run"])
    api("heartbeat", {"device": "old", "name": "Legacy"})
    assert desktop()["mode"] == "normal"
    wait_for(lambda: cli_device().get("lastUsage", 0) > 0, 20)
    assert cli_device()["today"]["outputTokens"] == 90 and cli_device()["next"] == 10

    # The first watch renews a lease. A confirming heartbeat, not the watch itself, marks the device live. The agent's
    # heartbeat waits at the Hub until someone watches, so this takes a few seconds, not up to its 10 s interval.
    watched_at = time.monotonic()
    wait_for(lambda: cli_device(watch=True).get("live") == "on", 6)
    print(f"Live {time.monotonic()-watched_at:.1f}s after the first watch")
    assert desktop()["next"] == 2
    append_output(180)
    def measured():
        d = cli_device(watch=True)
        return d if d["outputRate"] > 0 and d["today"]["outputTokens"] == 270 else None

    measured_at = time.monotonic()
    fast = wait_for(measured, 5)
    print(f"Fresh output reported after {time.monotonic()-measured_at:.1f}s ({fast['outputRate']} Token/s)")
    assert next(d for d in api("status")["devices"] if d["id"] == "old")["live"] == "unsupported"
    wait_for(lambda: cli_device().get("next") == 10, 28)
    stop(reporter)
    subprocess.run([*agent, "run", "--once", "--no-live"], env=env, check=True)
    assert cli_device(watch=True)["live"] == "off"
    assert "normal (10s)" in subprocess.check_output([*agent, "status"], env=env, text=True)
    events = api("status?watch=1")["events"]
    assert all(set(e) <= {"seq", "t", "device", "name", "kind", "tools"} for e in events)
    print("Normal, live, return to normal, opt-out and legacy states verified.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="starmeter-hub-test-") as root, ExitStack() as processes:
        exercise(Path(root), processes)
