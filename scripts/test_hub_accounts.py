"""Devices and accounts on a Hub, case by case. Run after cargo build -p starmeter-hub on macOS or Linux.

Starts the debug Hub on 127.0.0.1 with a temporary data folder and reports synthetic devices through its own
endpoints: one device and one account, an account switched away from, one account on several computers, several
accounts, two keys of one account, a computer reinstalled, a computer away for days, two computers of one name, an
older client. Each case checks what the board would show. No account, key or network service is used.
"""
import json
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

BIN = Path(__file__).resolve().parents[1] / "target" / "debug" / "starmeter-hub"
TOKEN = "hub-accounts-test"
http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
NOW = time.time()
TODAY_START = datetime.now(timezone.utc).replace(hour=0, minute=0, second=0, microsecond=0).timestamp()
TODAY = datetime.now(timezone.utc).strftime("%Y-%m-%d")
failures = []
KEEP = "--keep" in sys.argv


def check(case, ok, said):
    print(("  ok   " if ok else "  FAIL ") + case + ": " + said)
    if not ok:
        failures.append(case)


class Hub:
    def __init__(self, folder):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            self.address = f"127.0.0.1:{probe.getsockname()[1]}"
        self.folder = folder
        self.start()

    def start(self):
        self.process = subprocess.Popen(
            [BIN, "--listen", self.address, "--data", self.folder, "--agent-token", TOKEN],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.monotonic() + 10
        while True:
            try:
                self.get("/api/v1/status")
                break
            except OSError:
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.2)

    def call(self, path, body=None):
        request = urllib.request.Request("http://" + self.address + path,
                                         data=None if body is None else json.dumps(body).encode(),
                                         headers={"Authorization": "Bearer " + TOKEN,
                                                  "Content-Type": "application/json"})
        with http.open(request, timeout=10) as response:
            return json.load(response)

    def get(self, path):
        return self.call(path)

    def stop(self):
        self.process.terminate()
        self.process.wait(5)

    def age(self, ages):
        """Devices last heard from that many seconds ago, as if they had gone quiet then: the Hub restarted on its
        own database, which is how it learns who is offline."""
        self.stop()
        db = sqlite3.connect(str(Path(self.folder) / "hub.sqlite3"))
        for device, seconds in ages.items():
            db.execute("UPDATE devices SET last_usage_at = ?, last_heartbeat = MIN(last_heartbeat, ?) WHERE device_id = ?",
                       (NOW - seconds, NOW - seconds, device))
        db.commit()
        db.close()
        self.start()


def source(tokens, days=None):
    return {"summary": {"totalTokens": tokens, "requests": max(1, tokens // 100), "estimatedCostUsd": tokens / 1e6},
            "models": [], "hours": [], "days": days or []}


def ranges(today_tokens, all_days):
    days = [{"date": d, "totalTokens": t, "requests": 1} for d, t in sorted(all_days.items())]
    return {
        "today": {"start": TODAY_START, "end": NOW, "day": TODAY, "tz": "UTC",
                  "sources": {"claude": source(today_tokens)}},
        "all": {"start": 0, "end": NOW, "sources": {"claude": source(sum(all_days.values()), days)}},
    }


def report(hub, device, name, today=0, all_days=None, subs=None, balances=None, os="macos", arch="aarch64",
           heartbeat=True):
    all_days = all_days or ({TODAY: today} if today else {})
    hub.call("/api/v1/usage", {
        "os": os, "arch": arch,
        "payload": {"schema": 1, "device": device, "name": name, "updatedAt": NOW, "version": "6.0.51",
                    "ranges": ranges(today, all_days)},
        "balances": balances or [], "subscriptions": subs or []})
    if heartbeat:
        hub.call("/api/v1/heartbeat", {"device": device, "name": name, "os": os, "arch": arch, "version": "6.0.51",
                                       "state": "idle", "runningSessions": 0, "activeTools": [], "outputRate": 0,
                                       "live": False})


def account(fp, label, used, as_of, switched=False, stale=False):
    return {"fingerprint": fp, "label": label, "value": f"本周已用 {used}%", "percent": used, "level": "normal",
            "asOf": as_of, "switched": switched, "stale": stale}


def sub(module, label, *accounts):
    first = accounts[0]
    return {"id": module, "label": label, "value": first["value"], "percent": first["percent"],
            "level": "normal", "accounts": list(accounts)}


def key(fp, amount, currency, as_of, kind="balance"):
    symbol = {"CNY": "¥", "USD": "$"}[currency]
    return {"fingerprint": fp, "label": "默认", "kind": kind, "amount": amount, "currency": currency,
            "value": f"{symbol}{amount:.2f}", "asOf": as_of}


def balance(module, label, *keys):
    return {"id": module, "label": label, "value": keys[0]["value"], "keys": list(keys)}


def entry(snapshot, module):
    return next((e for e in snapshot["entries"] if e.get("module") == module), None)


def board(hub, range_key="today"):
    return hub.get(f"/api/v1/snapshot?range={range_key}&group=tool")


def overview(hub, range_key="today"):
    return hub.get(f"/api/v1/overview?range={range_key}")


def run(folder):
    hub = Hub(folder)
    try:
        # 1. One device, one account.
        report(hub, "solo", "Solo", today=100, subs=[sub("cursor-subscription", "Grok Build",
                                                          account("acct:cursorsolo1", "", 25, NOW))])
        e = entry(board(hub), "cursor-subscription")
        check("one device, one account", e and e["value"].startswith("本周已用 25%") and "accounts" not in e,
              e and e["value"])

        # 2. One device switched between two accounts: the current one heads, the other stays marked 已切换.
        report(hub, "mac-a", "MacBook Air", today=200, subs=[sub(
            "claude-subscription", "Claude",
            account("acct:claudeaaaa1", "a…", 40, NOW),
            account("acct:claudeaaaa2", "b…", 90, NOW - 3600, switched=True))])
        e = entry(board(hub), "claude-subscription")
        accounts = e.get("accounts", []) if e else []
        check("one device, a switch", e and e["value"].startswith("本周已用 40%") and len(accounts) == 2
              and any(a.get("switched") for a in accounts), f"{e and e['value']} · {len(accounts)} accounts")

        # 3. One account on two computers: one entry, the newest reading, both reporting.
        report(hub, "g-1", "Laptop", today=50, subs=[sub("gemini-subscription", "Gemini",
                                                           account("acct:geminiaaaa1", "go7…", 30, NOW - 600))])
        report(hub, "g-2", "Desktop", today=50, subs=[sub("gemini-subscription", "Gemini",
                                                            account("acct:geminiaaaa1", "go7…", 35, NOW))])
        e = entry(board(hub), "gemini-subscription")
        check("one account, two computers", e and e["value"].startswith("本周已用 35%") and "accounts" not in e
              and set(e.get("reportedBy", [])) == {"Laptop", "Desktop"},
              f"{e and e['value']} · {e and e.get('reportedBy')}")

        # 4. Each computer its own account: both listed, the highest current one heads.
        report(hub, "c-1", "Work", today=10, subs=[sub("chatgpt", "ChatGPT", account("acct:chatgptaaa1", "w…", 20, NOW))])
        report(hub, "c-2", "Home", today=10, subs=[sub("chatgpt", "ChatGPT", account("acct:chatgptaaa2", "h…", 70, NOW))])
        e = entry(board(hub), "chatgpt")
        check("two computers, two accounts", e and e["value"].startswith("本周已用 70%") and len(e.get("accounts", [])) == 2,
              f"{e and e['value']} · {len(e.get('accounts', [])) if e else 0} accounts")

        # 5. HUB-ACCT-4: an account a computer offline for days still has signed in, used an hour ago elsewhere and
        # switched away from there: the hour-old figure shows, not the three-day-old one.
        report(hub, "q-old", "Old Mac", today=0, heartbeat=False, subs=[sub(
            "qoder-subscription", "Qoder", account("acct:qoderxxxxx1", "x…", 80, NOW - 3 * 86400))])
        report(hub, "q-new", "New Mac", today=10, subs=[sub(
            "qoder-subscription", "Qoder", account("acct:qoderyyyyy2", "y…", 5, NOW),
            account("acct:qoderxxxxx1", "x…", 20, NOW - 3600, switched=True))])
        e = entry(board(hub), "qoder-subscription")
        x = next((a for a in e.get("accounts", []) if a["label"].startswith("x")), {}) if e else {}
        check("newer switched reading over an old live one", x.get("percent") == 20 and e["value"].startswith("本周已用 5%"),
              f"x shows {x.get('percent')} · headline {e and e['value']}")

        # 6. HUB-ACCT-3: two per-computer duplicates of one plan; yesterday's 100% from a computer now off doesn't
        # make the headline over today's 10%.
        report(hub, "m-1", "Laptop M", today=0, heartbeat=False, subs=[sub(
            "minimax", "MiniMax", account("dev:minimaxlap1", "", 100, NOW - 86400 - 3600))])
        report(hub, "m-2", "Desk M", today=10, subs=[sub("minimax", "MiniMax", account("dev:minimaxdsk1", "", 10, NOW))])
        e = entry(board(hub), "minimax")
        check("a stale duplicate doesn't head", e and e["value"].startswith("本周已用 10%") and e.get("asOf", 0) >= NOW - 60,
              f"{e and e['value']} · asOf {round(NOW - e['asOf']) if e else '-'}s ago")

        # 7. HUB-ACCT-1: two keys of one DeepSeek account on two computers read the same balance: counted once.
        # Kimi's two keys with different balances are two accounts: added. Claude's spend is its organization's.
        report(hub, "k-1", "Laptop K", today=0, balances=[
            balance("deepseek", "DeepSeek", key("key:deepseekk001", 223.30, "CNY", NOW - 300)),
            balance("kimi-api", "Kimi", key("key:kimikimik001", 10.00, "CNY", NOW)),
            balance("claude-api", "Claude", key("key:claudeapi001", 5.00, "USD", NOW, kind="spend"))])
        report(hub, "k-2", "Server K", today=0, os="linux", arch="x86_64", balances=[
            balance("deepseek", "DeepSeek", key("key:deepseekk002", 223.30, "CNY", NOW)),
            balance("kimi-api", "Kimi", key("key:kimikimik002", 20.00, "CNY", NOW)),
            balance("claude-api", "Claude", key("key:claudeapi002", 5.00, "USD", NOW, kind="spend"))])
        snap = board(hub)
        ds, kimi, claude_api = entry(snap, "deepseek"), entry(snap, "kimi-api"), entry(snap, "claude-api")
        check("two keys, one DeepSeek account", ds and "¥223.30" in ds["value"] and "446" not in ds["value"], ds and ds["value"])
        check("two Kimi accounts still add", kimi and "¥30.00" in kimi["value"], kimi and kimi["value"])
        check("one organization's spend once", claude_api and "$5.00" in claude_api["value"], claude_api and claude_api["value"])

        # 8. HUB-ACCT-2: a computer reinstalled (a new device id); the new one read the same logs again. The old row
        # counts no more, in today or in 全部; another computer of the same name with its own days still counts.
        days = {"2026-11-01": 100, "2026-11-02": 200, "2026-11-03": 300}
        report(hub, "stu-old", "Studio", today=40, all_days={**days, TODAY: 40}, heartbeat=False, os="macos", arch="aarch64")
        time.sleep(1.1)
        report(hub, "stu-new", "Studio", today=40, all_days={**days, "2026-11-04": 400, TODAY: 40}, os="macos", arch="aarch64")
        report(hub, "box-1", "Box", today=0, all_days={"2026-10-01": 1000}, heartbeat=False, os="linux", arch="x86_64")
        time.sleep(1.1)
        report(hub, "box-2", "Box", today=0, all_days={"2026-10-20": 3000}, os="linux", arch="x86_64")
        # The old Studio and the first Box went quiet an hour ago.
        hub.age({"stu-old": 3600, "box-1": 3600})
        snap = board(hub, "all")
        rows = {d["id"]: d for d in snap["dashboard"]["deviceList"]}
        stu_old, box_1 = rows.get("stu-old", {}), rows.get("box-1", {})
        check("a reinstalled computer counts once", stu_old.get("replacedBy", "").startswith("Studio") and not stu_old.get("fresh"),
              f"replacedBy {stu_old.get('replacedBy')} · fresh {stu_old.get('fresh')}")
        check("another computer of the same name counts", not box_1.get("replacedBy") and box_1.get("tokens") == 1000,
              f"replacedBy {box_1.get('replacedBy')} · tokens {box_1.get('tokens')}")
        all_total = overview(hub, "all")["summary"]["tokens"]
        # Solo 100, MacBook Air 200, Laptop and Desktop 50 each, Work, Home, New Mac and Desk M 10 each; the new
        # Studio's whole history, both Boxes.
        expected_all = 100 + 200 + 50 + 50 + 10 + 10 + 10 + 10 + (sum(days.values()) + 400 + 40) + 1000 + 3000
        check("全部 counts the reinstalled history once", all_total == expected_all, f"{all_total} (expected {expected_all})")
        today_total = overview(hub, "today")["summary"]["tokens"]
        expected_today = 100 + 200 + 50 + 50 + 10 + 10 + 10 + 10 + 40
        check("today counts the reinstalled computer once", today_total == expected_today,
              f"{today_total} (expected {expected_today})")
        # On its own page the replaced row still shows its own figures, as fresh, its whole history (R15-05).
        own = hub.get("/api/v1/snapshot?range=all&group=tool&device=stu-old")
        own_row = next((d for d in own["dashboard"]["deviceList"] if d["id"] == "stu-old"), {})
        own_tokens = sum(p.get("tokens", 0) for p in own["dashboard"]["providers"])
        check("the replaced computer on its own page", own["dashboard"].get("deviceName", "").startswith("Studio")
              and own_row.get("fresh") is True and own_row.get("replacedBy") and own_tokens == sum(days.values()) + 40,
              f"{own['dashboard'].get('deviceName', '')} · fresh {own_row.get('fresh')} · tokens {own_tokens}")

        # 9. HUB-ACCT-6: a computer away for five days still counts in 全部, not in today.
        report(hub, "nas", "NAS", today=500, all_days={"2026-09-01": 7000, TODAY: 500}, os="linux", arch="x86_64",
               heartbeat=False)
        hub.age({"nas": 5 * 86400})
        check("away for days, still in 全部", overview(hub, "all")["summary"]["tokens"] == expected_all + 7500,
              str(overview(hub, "all")["summary"]["tokens"]))
        check("away for days, not in today", overview(hub, "today")["summary"]["tokens"] == expected_today,
              str(overview(hub, "today")["summary"]["tokens"]))

        # 10. HUB-ACCT-7: the board shows no fingerprint its computers sent; one account is one id everywhere.
        raw = json.dumps(board(hub)) + json.dumps(overview(hub))
        sent = ["acct:claudeaaaa1", "acct:chatgptaaa1", "acct:qoderxxxxx1", "key:deepseekk001", "dev:minimaxlap1"]
        check("no fingerprint as sent", not any(fp in raw for fp in sent), "none of the sent fingerprints in the output")
        ids_a = [a["fingerprint"] for a in entry(board(hub), "claude-subscription")["accounts"]]
        ids_b = [a["fingerprint"] for a in entry(board(hub), "claude-subscription")["accounts"]]
        check("one account, one id", ids_a == ids_b and len(set(ids_a)) == 2, " · ".join(ids_a))

        # 11. HUB-ACCT-8: two computers of one name are two reporters in the overview.
        names = {d["name"] for d in overview(hub, "all")["devices"]}
        check("two computers of one name told apart", any("Studio (" in n for n in names) and any("Box (" in n for n in names),
              ", ".join(sorted(n for n in names if "(" in n)))

        # 12. An older client without accounts beside a new one: its own entry, marked 旧版.
        report(hub, "legacy", "Old Client", today=0, subs=[{"id": "cursor-subscription", "label": "Grok Build",
                                                             "value": "本周已用 60%", "percent": 60, "level": "normal"}])
        e = entry(board(hub), "cursor-subscription")
        labels = [a["label"] for a in e.get("accounts", [])] if e else []
        check("an older client beside a new one", any("旧版" in l for l in labels) and len(labels) == 2, ", ".join(labels))

        # 13. One account read live on one computer five minutes ago; another computer switched away from it just now,
        # its snapshot five minutes newer than the live reading, inside the ten minutes a live one is given: the live
        # one shows (HUB-ACCT-4).
        report(hub, "l-1", "Live One", today=0, subs=[sub("gemini-subscription", "Gemini",
                                                            account("acct:geminilive1", "l…", 50, NOW - 300))])
        report(hub, "l-2", "Switched One", today=0, subs=[sub("gemini-subscription", "Gemini",
                                                                account("acct:geminiaaaa1", "go7…", 35, NOW),
                                                                account("acct:geminilive1", "l…", 30, NOW, switched=True))])
        e = entry(board(hub), "gemini-subscription")
        live_one = next((a for a in e.get("accounts", []) if a["label"].startswith("l")), {}) if e else {}
        check("a live reading over a slightly newer switch", live_one.get("percent") == 50 and not live_one.get("switched"),
              f"{live_one.get('percent')} · switched {live_one.get('switched')}")

        # 14. Two computers of one name, each with days of its own, both gone quiet: neither is taken for replaced.
        report(hub, "twin-1", "Twin", today=0, all_days={"2026-08-01": 11, "2026-08-02": 22, "2026-08-03": 33},
               os="windows", arch="x86_64")
        time.sleep(1.1)
        report(hub, "twin-2", "Twin", today=0, all_days={"2026-08-01": 11, "2026-08-02": 22, "2026-08-10": 44},
               os="windows", arch="x86_64")
        # 15. Logs copied to a new Mac while the old one goes on being used (a day the new one doesn't have): the
        # old one is still counted.
        report(hub, "mig-old", "Mig", today=0, all_days={"2026-07-01": 100, "2026-07-02": 100, "2026-07-05": 70})
        time.sleep(1.1)
        report(hub, "mig-new", "Mig", today=0, all_days={"2026-07-01": 100, "2026-07-02": 100, "2026-07-09": 90})
        # 16. A reinstall after old logs were cleaned from disk: the old row's last 30 days are all in the new one's,
        # its June day is not; it is still taken for replaced.
        report(hub, "re-old", "Re", today=0, all_days={"2026-06-01": 500, "2026-11-01": 10, "2026-11-02": 20},
               os="linux", arch="aarch64")
        time.sleep(1.1)
        report(hub, "re-new", "Re", today=0, all_days={"2026-11-01": 10, "2026-11-02": 25, "2026-11-05": 5},
               os="linux", arch="aarch64")
        hub.age({"twin-1": 7200, "twin-2": 3600, "mig-old": 7200, "mig-new": 3600, "re-old": 7200})
        rows = {d["id"]: d for d in board(hub, "all")["dashboard"]["deviceList"]}
        check("two computers of one name, both quiet", not rows.get("twin-1", {}).get("replacedBy"),
              f"twin-1 replacedBy {rows.get('twin-1', {}).get('replacedBy')}")
        check("an old Mac still in use after its logs were copied", not rows.get("mig-old", {}).get("replacedBy"),
              f"mig-old replacedBy {rows.get('mig-old', {}).get('replacedBy')}")
        check("a reinstall after old logs were cleaned", (rows.get("re-old", {}).get("replacedBy") or "").startswith("Re"),
              f"re-old replacedBy {rows.get('re-old', {}).get('replacedBy')}")

        # 17. R15-12: two computers left with the default name; the lightly used one goes quiet. The busy one has
        # every one of its days with far more on each: another computer, not the light one's logs read again.
        report(hub, "pro-light", "MacBook Pro", today=0, heartbeat=False,
               all_days={"2026-11-10": 3000, "2026-11-11": 2000, "2026-11-12": 4000})
        time.sleep(1.1)
        report(hub, "pro-busy", "MacBook Pro", today=0,
               all_days={"2026-11-10": 300000, "2026-11-11": 250000, "2026-11-12": 400000, "2026-11-13": 380000})
        hub.age({"pro-light": 3600})
        rows = {d["id"]: d for d in board(hub, "all")["dashboard"]["deviceList"]}
        light = rows.get("pro-light", {})
        check("a light second computer of one name still counts", not light.get("replacedBy") and light.get("tokens") == 9000,
              f"pro-light replacedBy {light.get('replacedBy')} · tokens {light.get('tokens')}")

        if KEEP:
            print(f"\nThe Hub stays up for a look: http://{hub.address}/  (Ctrl-C to stop)")
            try:
                while True:
                    time.sleep(3600)
            except KeyboardInterrupt:
                pass
    finally:
        hub.stop()


if __name__ == "__main__":
    if not BIN.exists():
        sys.exit(f"Build the Hub first: cargo build -p starmeter-hub ({BIN} is missing)")
    with tempfile.TemporaryDirectory(prefix="starmeter-hub-accounts-") as root:
        run(root)
    if failures:
        sys.exit(f"{len(failures)} case(s) failed: " + ", ".join(failures))
    print("Every device and account case shows as it should.")
