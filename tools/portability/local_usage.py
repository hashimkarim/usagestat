#!/usr/bin/env python3
"""Read only synthetic Claude/Codex histories through a disposable native daemon."""
from __future__ import annotations
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from native_smoke import isolated_env

ROOT = Path(__file__).resolve().parents[2]


def check(daemon: Path) -> dict:
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    checks = []
    with tempfile.TemporaryDirectory(prefix="usagestat local usage 使用 ") as directory:
        root = Path(directory)
        env = isolated_env(root)
        native_home = Path(env["HOME"])
        profiles = {provider: root / (provider + " account & (使用)") for provider in ["claude", "codex"]}
        env["CLAUDE_CONFIG_DIR"] = str(profiles["claude"])
        env["CODEX_HOME"] = str(profiles["codex"])
        # On Windows HOME is absent; the explicit provider profiles alone must
        # work without consulting the developer/runner's real Known Folder home.
        if os.name == "nt":
            env.pop("HOME", None)
        config = Path(env["USAGESTAT_CONFIG_DIR"]) / "config.toml"
        config.write_text("providers = []\n", encoding="utf-8")
        control = root / "control-key"
        control.write_text("synthetic-local-usage-control", encoding="utf-8")

        def write_history(profile, provider, tokens, session_id="fixture-session"):
            if provider == "claude":
                path = profile / "projects/fixture/session.jsonl"
                rows = [{"timestamp": "2026-08-01T12:00:00Z", "sessionId": session_id,
                         "cwd": str(root / "project 使用"),
                         "message": {"model": "claude-sonnet-4", "usage": {
                             "input_tokens": tokens, "output_tokens": 20,
                             "cache_read_input_tokens": 3, "cache_creation_input_tokens": 4}}}]
            else:
                path = profile / "sessions/2026/08/01/rollout-fixture.jsonl"
                rows = [{"type": "session_meta", "payload": {
                    "id": session_id, "cwd": str(root / "project 使用")}},
                    {"type": "turn_context", "payload": {"model": "gpt-5"}},
                    {"type": "event_msg", "timestamp": "2026-08-01T12:00:00Z", "payload": {
                    "type": "token_count",
                    "info": {"last_token_usage": {"input_tokens": tokens, "output_tokens": 20,
                             "cached_input_tokens": 3, "reasoning_output_tokens": 4}}}}]
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("\nnot-json\n" + "\n".join(map(json.dumps, rows)) + "\n{}\n", encoding="utf-8")
            (path.parent / "empty.jsonl").write_text("", encoding="utf-8")
            return path

        for provider, profile in profiles.items():
            write_history(profile, provider, 100)
            # Detect accidental fallback/merging on Unix and synthetic-home
            # implementations. Actual Windows Known Folders are never modified.
            write_history(native_home / ("." + provider), provider, 9000)
        write_history(native_home / "Library/Developer/Xcode/CodingAssistant/ClaudeAgentConfig", "claude", 9000)
        archived = profiles["codex"] / "archived_sessions/archived.jsonl"
        archived.parent.mkdir()
        original = write_history(root / "archived fixture", "codex", 50, "archived-session")
        archived.write_bytes(original.read_bytes())

        # Child logs can contain copied parent history before any owned event.
        # This prefix must contribute zero even with apparent delivery markers.
        child_history = profiles["codex"] / "sessions/child.jsonl"
        def child_tokens(ordinal, total, last):
            return {"type": "event_msg", "ordinal": ordinal, "timestamp": "2026-08-01T12:00:00Z",
                    "payload": {"type": "token_count", "info": {
                        "total_token_usage": {"input_tokens": total, "output_tokens": 0},
                        "last_token_usage": {"input_tokens": last, "output_tokens": 0}}}}
        child_prefix = [
            {"type": "session_meta", "ordinal": 0, "payload": {"id": "child-session", "model": "gpt-5",
                "forked_from_id": "fixture-session", "subagent_history_start_ordinal": 210}},
            child_tokens(2, 1000, 1000),
            {"type": "inter_agent_communication_metadata", "ordinal": 11, "payload": {"trigger_turn": True}},
            child_tokens(208, 1070, 70),
        ]
        child_history.write_text("\n".join(map(json.dumps, child_prefix)) + "\n", encoding="utf-8")

        with socket.socket() as held:
            held.bind(("127.0.0.1", 0))
            bind = f"127.0.0.1:{held.getsockname()[1]}"
        base = "http://" + bind

        def request(path, method="GET"):
            headers = {"Authorization": "Bearer synthetic-local-usage-control"} if method == "POST" else {}
            with opener.open(urllib.request.Request(base + path, method=method, headers=headers), timeout=3) as response:
                return json.load(response)

        child = subprocess.Popen([str(daemon), "--bind", bind, "--config", str(config),
                                  "--control-key-file", str(control)],
                                 cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                assert child.poll() is None, child.communicate()
                try:
                    if request("/health").get("pid") == child.pid:
                        break
                except (OSError, urllib.error.URLError):
                    time.sleep(0.03)
            else:
                raise AssertionError("Disposable daemon readiness timed out")
            for provider, expected, expected_total in [("claude", 100, 127), ("codex", 144, 190)]:
                for report, field in [("daily", "daily"), ("weekly", "weekly"), ("monthly", "monthly"), ("session", "sessions")]:
                    rows = request(f"/v1/local-usage/{provider}/{report}")[field]
                    expected_rows = 2 if provider == "codex" and report == "session" else 1
                    assert len(rows) == expected_rows and sum(row["inputTokens"] for row in rows) == expected, rows
                    assert sum(row["totalTokens"] for row in rows) == expected_total, rows
                    for row in rows:
                        assert row["costUsd"] > 0, rows
                        assert row["totalTokens"] == sum(row[key] for key in
                            ["inputTokens", "cacheReadTokens", "cacheCreationTokens", "outputTokens"]), row
                checks.append(provider + "-explicit-profile-and-normalized-reports")
            checks.append("codex-archived-history-and-malformed-empty-lines")
            checks.append("codex-inherited-subagent-prefix-excluded")
            with child_history.open("a", encoding="utf-8") as stream:
                for row in [child_tokens(211, 1100, 30), child_tokens(212, 1100, 30)]:
                    stream.write(json.dumps(row) + "\n")
            # Session reports refresh the bounded scan cache and persist daily
            # rows. Daily/weekly/monthly reads then serve those saved summaries.
            deadline = time.monotonic() + 40
            while True:
                rows = request("/v1/local-usage/codex/session")["sessions"]
                if sum(row["inputTokens"] for row in rows) == 174:
                    break
                assert time.monotonic() < deadline, rows
                time.sleep(0.2)
            for _ in range(2):
                for report, field in [("daily", "daily"), ("weekly", "weekly"), ("monthly", "monthly"), ("session", "sessions")]:
                    rows = request(f"/v1/local-usage/codex/{report}")[field]
                    assert sum(row["inputTokens"] for row in rows) == 174, rows
                    assert sum(row["totalTokens"] for row in rows) == 220, rows
            checks.append("codex-child-appends-and-repeated-totals-counted-once")
            # Removing an explicit Codex directory must report its failure,
            # never select the default account or an earlier saved result.
            profiles["codex"].rename(root / "removed codex profile")
            invalid = request("/v1/local-usage/codex/daily")
            assert invalid["error"]["code"] == "LOCAL_USAGE_PATH_UNAVAILABLE", invalid
            checks.append("invalid-explicit-profile-reports-error-without-fallback")
            request("/v1/daemon/shutdown", method="POST")
            child.communicate(timeout=8)
            assert child.returncode == 0
        finally:
            if child.poll() is None:
                child.kill()
                child.communicate(timeout=5)
    return {"checks": checks}


# Stands in for the Codex and Claude plugins' own fallback, without credentials.
PLUGIN = """
globalThis.__usagestat_plugin = { probe: function (ctx) {
  var local = ctx.host.localUsage, home = ctx.host.env.get("CODEX_HOME");
  var result = local ? local.daily({ since: "20200101", homePath: home }) : { status: "not_covered" };
  if (result.status === "not_covered") result = ctx.host.ccusage.query({ provider: "codex" });
  var rows = (result.data && result.data.daily) || [];
  return { displayName: "Codex", metrics: [
    ctx.line.text({ label: "Status", value: result.status }),
    ctx.line.text({ label: "Tokens", value: String(rows.reduce(function (sum, row) { return sum + row.totalTokens; }, 0)) })
  ] };
} };
"""


def check_cli(cli: Path, daemon: Path) -> dict:
    """The CLI takes local totals from the daemon and never rescans through ccusage."""
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with tempfile.TemporaryDirectory(prefix="usagestat cli usage ") as directory:
        root = Path(directory)
        env = isolated_env(root)
        profile = root / "codex"
        now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        log = profile / "sessions/rollout-fixture.jsonl"
        log.parent.mkdir(parents=True)
        log.write_text("\n".join(json.dumps(row) for row in [
            {"type": "session_meta", "payload": {"id": "fixture", "cwd": str(root)}},
            {"type": "turn_context", "payload": {"model": "gpt-5"}},
            {"type": "event_msg", "timestamp": now, "payload": {"type": "token_count", "info": {
                "last_token_usage": {"input_tokens": 100, "output_tokens": 20}}}}]) + "\n", encoding="utf-8")
        env["CODEX_HOME"] = str(profile)
        plugin = root / "plugins/codex"
        plugin.mkdir(parents=True)
        (plugin / "plugin.js").write_text(PLUGIN, encoding="utf-8")
        (plugin / "plugin.json").write_text(json.dumps({"id": "codex", "name": "Codex", "entry": "plugin.js",
            "envVars": ["CODEX_HOME"], "enabledByDefault": True}), encoding="utf-8")
        # A counting ccusage runner, the only helper either program can find.
        helpers = root / "helpers"
        helpers.mkdir()
        runs = root / "ccusage-runs"
        runs.write_text("")
        report = json.dumps({"daily": [{"date": now[:10], "inputTokens": 7, "totalTokens": 7, "totalCost": 0.5}]})
        runner = helpers / "bunx"
        runner.write_text(f"""#!/bin/sh
[ "$1" = --version ] && exit 0
echo run >> '{runs}'
echo '{report}'
""")
        runner.chmod(0o755)
        env["USAGESTAT_HELPER_PATH"] = str(helpers)
        with socket.socket() as held:
            held.bind(("127.0.0.1", 0))
            bind = f"127.0.0.1:{held.getsockname()[1]}"
        config = Path(env["USAGESTAT_CONFIG_DIR"]) / "config.toml"
        config.write_text('[[providers]]\nid = "codex"\nenabled = true\n', encoding="utf-8")
        control = root / "control-key"
        control.write_text("synthetic-local-usage-control", encoding="utf-8")
        # Points the CLI at this daemon, never at the developer's own.
        (config.parent / "daemon.json").write_text(json.dumps({"t3Mode": "off", "installation": {
            "owner": str(root), "binary": str(daemon), "bind": bind, "config": str(config),
            "pluginDirs": [str(plugin.parent)], "environment": {},
            "managementKeyFile": str(root / "management-key"), "controlKeyFile": str(control)}}), encoding="utf-8")

        def command(*args):
            result = subprocess.run([str(cli), "--json", "--plugin-dir", str(plugin.parent), *args],
                                    cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
            assert result.returncode == 0, result.stderr
            return json.loads(result.stdout)[0]

        def usage():
            return [metric["value"] for metric in command("usage", "--provider", "codex")["metrics"]]

        def scans():
            return len(runs.read_text().splitlines())

        assert usage() == ["unavailable", "0"], "a stopped daemon leaves local totals out"
        assert scans() == 0, "a stopped daemon must not cause a ccusage scan"
        for _ in range(3):
            assert command("cost", "--provider", "codex")["totals"]["totalTokens"] == 7
        assert scans() == 1, "cost without daemon history scans once, then reuses it"

        child = subprocess.Popen([str(daemon), "--bind", bind, "--config", str(config), "--plugin-dir",
                                  str(plugin.parent), "--control-key-file", str(control)],
                                 cwd=root, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 20
            while usage() != ["ok", "120"]:
                assert child.poll() is None and time.monotonic() < deadline, usage()
                time.sleep(0.1)
            assert command("cost", "--provider", "codex")["totals"]["totalTokens"] == 120
            env["CODEX_HOME"] = str(root / "another account")
            assert usage() == ["ok", "7"] and scans() == 2, "only a log root the daemon does not cover uses ccusage"
        finally:
            child.terminate()
            child.wait(timeout=8)
    return {"checks": ["cli-local-totals-come-from-the-daemon", "cli-never-rescans-when-the-daemon-is-stopped",
                       "cost-scans-at-most-once-without-daemon-history"]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--daemon", type=Path, default=ROOT / "target/debug/usagestatd")
    args = parser.parse_args()
    binary = args.daemon.resolve()
    print(json.dumps(check(binary), indent=2))
    if os.name != "nt":  # The counting runner is a shell script.
        print(json.dumps(check_cli(binary.with_name("usagestat"), binary), indent=2))
