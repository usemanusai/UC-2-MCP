"""Regression tests for the egress mesh bridge."""

import argparse
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import mesh_bridge


class ProbeCloudflareTests(unittest.TestCase):
    def test_probe_cloudflare_records_a_cleared_verdict(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            script = Path(directory) / "probe.mjs"
            script.write_text(
                'const candidates = JSON.parse(process.env.CANDIDATES || "[]");\n'
                'console.log("CLEARED=" + JSON.stringify(candidates));\n',
                encoding="utf-8",
            )
            candidate = mesh_bridge.Candidate(addr="1.2.3.4:8080", proto="http")
            self.assertTrue(
                mesh_bridge.probe_cloudflare(candidate, str(script), "https://example.com")
            )
            self.assertTrue(candidate.clears_cloudflare)

    def test_probe_cloudflare_clears_a_stale_flag_on_failure(self) -> None:
        candidate = mesh_bridge.Candidate(
            addr="1.2.3.4:8080", proto="http", clears_cloudflare=True
        )
        self.assertFalse(
            mesh_bridge.probe_cloudflare(candidate, "", "https://example.com")
        )
        self.assertFalse(candidate.clears_cloudflare)
        self.assertIn("missing", candidate.last_error)

    def test_probe_cloudflare_parses_a_blocked_verdict(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            script = Path(directory) / "probe.mjs"
            script.write_text('console.log("CLEARED=[]");\n', encoding="utf-8")
            candidate = mesh_bridge.Candidate(addr="1.2.3.4:8080", proto="http")
            self.assertFalse(
                mesh_bridge.probe_cloudflare(candidate, str(script), "https://example.com")
            )
            self.assertFalse(candidate.clears_cloudflare)


class SweepTests(unittest.TestCase):
    def test_sweep_replaces_stale_candidates(self) -> None:
        state = mesh_bridge.State()
        state.candidates["stale:8080"] = mesh_bridge.Candidate(
            addr="stale:8080", proto="http", clears_cloudflare=True
        )
        args = argparse.Namespace(
            mesh_url="http://127.0.0.1:8880",
            limit=1,
            min_success_ratio=0.5,
            workers=1,
            probe_workers=1,
            timeout=1.0,
            page_target="https://example.com",
            challenge_target="https://example.com",
            probe_script="",
        )
        fresh = mesh_bridge.Candidate(
            addr="1.2.3.4:8080", proto="http", mesh_success=1, mesh_fail=0
        )

        def fake_page_load(candidate, target, timeout):
            candidate.page_loads = 1
            return True

        with mock.patch.object(mesh_bridge, "pull_from_mesh", return_value=[fresh]):
            with mock.patch.object(mesh_bridge, "probe_page_load", side_effect=fake_page_load):
                mesh_bridge.sweep(state, args)

        self.assertNotIn("stale:8080", state.candidates)
        self.assertIn("1.2.3.4:8080", state.candidates)


if __name__ == "__main__":
    unittest.main()
