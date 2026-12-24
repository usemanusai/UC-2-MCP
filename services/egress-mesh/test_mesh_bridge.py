"""Regression tests for the egress mesh bridge."""

import json
import tempfile
import unittest
from pathlib import Path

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


if __name__ == "__main__":
    unittest.main()
