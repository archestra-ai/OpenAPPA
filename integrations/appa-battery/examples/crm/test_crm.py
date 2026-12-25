"""Runs the scripts of this battery as OpenAPPA does: python3 -m unittest discover -s <this folder>"""

import json
import os
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).parent
# A test run leaves nothing in the battery's folder. No import and no script writes bytecode there.
sys.dont_write_bytecode = True
shutil.rmtree(HERE / "__pycache__", ignore_errors=True)  # Python wrote this file's own before it ran.


def run(script, name, on, body):
    request = {
        "version": 1,
        "kind": "sanitizer",
        "name": name,
        "declaration": {"on": on},
        "artifact": {"tool": "mcp/crm/any", "body": body},
    }
    done = subprocess.run(
        [sys.executable, script],
        cwd=HERE,
        env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"},
        input=json.dumps(request),
        capture_output=True,
        text=True,
    )
    return json.loads(done.stdout)["answer"]["body"] if done.returncode == 0 else None


class ScriptTest(unittest.TestCase):
    def test_a_result_keeps_only_the_listed_fields(self):
        deals = [{"stage": "won", "country": "DE", "customer": "Example Customer", "added_later": "x"}]
        clean = run("remove_customers.py", "crm.remove-customers", "tool_output", json.dumps(deals))
        self.assertEqual(json.loads(clean), [{"stage": "won", "country": "DE"}])
        self.assertIsNone(run("remove_customers.py", "crm.remove-customers", "tool_output", "Example Customer: won"))

    def report(self, body):
        clean = run("report_figures.py", "crm.figures-only", "tool_input", json.dumps(body))
        return clean and json.loads(clean)

    def test_a_report_keeps_figures_and_no_text(self):
        lost = {"country": "FR", "stage": "lost", "deals": 1}
        won = {"country": "DE", "stage": "won", "deals": 3}
        self.assertEqual(
            self.report({"title": "Example Customer", "rows": [lost, {**won, "note": "x"}], "footer": "x"}),
            {"title": "Deals report", "rows": [won, lost]},
        )
        # Two letters of a name are no country, and a phone number is no count.
        for field, value in (
            ("country", "AC"),
            ("country", ["DE"]),
            ("stage", "Example Customer"),
            ("deals", True),
            ("deals", -1),
            ("deals", 1.5),
            ("deals", 491701234567),
        ):
            self.assertEqual(self.report({"rows": [{**won, field: value}]})["rows"], [], (field, value))
        self.assertIsNone(self.report({"rows": [won, {**won, "deals": 4}]}))

    def test_a_report_of_another_shape_gets_no_answer(self):
        for body in ({"title": "Example Customer"}, {"rows": "Example Customer"}, {"rows": ["Example Customer"]}):
            self.assertIsNone(self.report(body))


if __name__ == "__main__":
    unittest.main()
