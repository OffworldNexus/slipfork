#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the host's world forward (#448): the forward's options, the URL rewrite and the state.

uv run --no-project tools/trial/test_world_forward.py
"""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import world_forward  # noqa: E402


class Options(unittest.TestCase):
    def test_the_forward_is_local_ports_to_the_ingress_and_nothing_else(self) -> None:
        options = world_forward.forward_options(18080)
        self.assertIn("-N", options)
        self.assertIn("127.0.0.1:18080:127.0.0.1:80", options)
        self.assertIn("[::1]:18080:127.0.0.1:80", options)
        self.assertIn("ForwardAgent=no", options)
        self.assertIn("ExitOnForwardFailure=yes", options)
        for forbidden in ("-R", "-A", "-D", "ForwardAgent=yes"):
            with self.subTest(option=forbidden):
                self.assertNotIn(forbidden, options)


class UrlRewrite(unittest.TestCase):
    def test_a_world_url_in_json_gains_the_forward_port(self) -> None:
        blob = b'{"url": "http://notes-x.localhost/api"}'
        self.assertEqual(
            world_forward.forward_urls(blob, 18080),
            b'{"url": "http://notes-x.localhost:18080/api"}',
        )

    def test_a_world_url_in_text_gains_the_port_at_the_line_end_too(self) -> None:
        blob = b"  \xe2\x94\x9c\xe2\x94\x80 http://notes-x.localhost\nnext line\n"
        self.assertEqual(
            world_forward.forward_urls(blob, 18080),
            b"  \xe2\x94\x9c\xe2\x94\x80 http://notes-x.localhost:18080\nnext line\n",
        )

    def test_a_url_that_already_has_a_port_is_left_alone(self) -> None:
        blob = b"http://notes-x.localhost:18080/ and http://notes-x.localhost:80/"
        self.assertEqual(world_forward.forward_urls(blob, 18080), blob)

    def test_other_hosts_are_left_alone(self) -> None:
        blob = b"http://localhost:8080/ https://example.org/ http://notes-x.example/"
        self.assertEqual(world_forward.forward_urls(blob, 18080), blob)


class State(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.saved = world_forward.STATE
        world_forward.STATE = self.tmp / "forward.json"

    def tearDown(self) -> None:
        world_forward.STATE = self.saved

    def test_without_a_state_there_is_no_port_and_nothing_runs(self) -> None:
        self.assertIsNone(world_forward.published_port())
        self.assertFalse(world_forward.running(None))
        self.assertFalse(world_forward.stop())

    def test_a_recorded_port_is_published_even_when_its_process_is_gone(self) -> None:
        world_forward.STATE.write_text(
            json.dumps({"pid": 999999, "port": 18080}), encoding="utf-8"
        )
        self.assertEqual(world_forward.published_port(), 18080)
        self.assertFalse(world_forward.running(world_forward.read_state()))

    def test_stop_forgets_the_forward(self) -> None:
        world_forward.STATE.write_text(
            json.dumps({"pid": 999999, "port": 18080}), encoding="utf-8"
        )
        self.assertTrue(world_forward.stop())
        self.assertFalse(world_forward.STATE.exists())
        self.assertFalse(world_forward.stop())


if __name__ == "__main__":
    unittest.main(verbosity=2)
