from copy import deepcopy
from pathlib import Path
import runpy
import tempfile
import unittest


checker = runpy.run_path(str(Path(__file__).with_name("check-execution-specs.py")))
compare_case = checker["compare_case"]
Difference = checker["Difference"]
CASE = "eth-transfer.receiver-overflow-by-one-galileo"
SENDER = "0xe700000000000000000000000000000000000001"
RECIPIENT = "0xe700000000000000000000000000000000000002"


def mismatch(expected, actual):
    # Unit tests keep the comparator independent of a specs checkout. The CI run
    # uses the pinned runner's full comparison and wire validation.
    return None if expected == actual else "unexpected response"


class CheckerTest(unittest.TestCase):
    def setUp(self):
        self.expected = {
            "reason": "overflow_payment",
            "gas": {"used": 30000},
            "state": {SENDER: {"balance": "69993"}, RECIPIENT: {"balance": "500"}},
        }
        self.actual = deepcopy(self.expected)
        self.actual["reason"] = "invalid_fe_opcode"
        self.actual["state"][SENDER]["balance"] = "70000"

    def test_exact(self):
        self.assertEqual(compare_case("ordinary.case", self.expected, self.expected, mismatch), "exact")

    def test_exact_known_fields(self):
        original = deepcopy(self.expected)
        self.assertEqual(compare_case(CASE, self.expected, self.actual, mismatch), "known")
        self.assertEqual(self.expected, original)

    def test_unexpected_gas_change(self):
        self.actual["gas"]["used"] -= 1
        with self.assertRaises(Difference):
            compare_case(CASE, self.expected, self.actual, mismatch)

    def test_unexpected_state_change(self):
        self.actual["state"][RECIPIENT]["balance"] = "501"
        with self.assertRaises(Difference):
            compare_case(CASE, self.expected, self.actual, mismatch)

    def test_missing_known_change(self):
        self.actual["state"][SENDER]["balance"] = "69993"
        with self.assertRaises(Difference):
            compare_case(CASE, self.expected, self.actual, mismatch)

    def test_golden_value_must_match(self):
        self.expected["state"][SENDER]["balance"] = "69992"
        with self.assertRaisesRegex(Difference, "requires golden"):
            compare_case(CASE, self.expected, self.actual, mismatch)

    def test_manifest_must_match(self):
        with tempfile.TemporaryDirectory() as directory:
            specs = Path(directory)
            (specs / "fixtures").mkdir()
            (specs / "fixtures" / "manifest.json").write_text("{}")
            with self.assertRaisesRegex(Difference, "manifest SHA-256"):
                checker["load_runner"](specs)


if __name__ == "__main__":
    unittest.main()
