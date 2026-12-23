"""Runs the scripts of this battery as OpenAPPA does: python3 -m unittest discover -s <this folder>"""

import json
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).parent


def run(script, name, on, body):
    request = {
        "version": 1,
        "kind": "sanitizer",
        "name": name,
        "declaration": {"on": on},
        "artifact": {"tool": "mcp/crm/any", "body": body},
    }
    done = subprocess.run(
        [sys.executable, script], cwd=HERE, input=json.dumps(request), capture_output=True, text=True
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
        row = {"stage": "won", "country": "DE", "deals": 3}
        named = {"stage": "Example Customer", "country": "Example Customer", "deals": "Example Customer", "note": "x"}
        self.assertEqual(
            self.report({"title": "Example Customer", "rows": [row, named], "footer": "x"}),
            {"title": "Deals report", "rows": [row, {}]},
        )
        for deals in (True, -1, 491701234567, 1.5):
            self.assertEqual(self.report({"rows": [{"deals": deals}]})["rows"], [{}])

    def test_a_report_of_another_shape_gets_no_answer(self):
        for body in ({"title": "Example Customer"}, {"rows": "Example Customer"}, {"rows": ["Example Customer"]}):
            self.assertIsNone(self.report(body))


if __name__ == "__main__":
    unittest.main()
