"""Check the pinned DogeOS fixtures, including the exact overflow differences."""

import argparse
from collections import Counter
from copy import deepcopy
import hashlib
from pathlib import Path
import sys
from tempfile import TemporaryDirectory


SPEC_COMMIT = "f368c0abf9953f53ac44a29da8406de40271a8fa"
MANIFEST_SHA256 = "27903f2804d963e800c301b48808e58b077e5e263514877cc1864e5681a932bc"

# Case ID -> (path, golden value, evm2 value). The comparison still checks the
# full response after demanding every one of these changes.
KNOWN_DIFFERENCES = {}
OVERFLOW_REASON = (("reason",), "overflow_payment", "invalid_fe_opcode")
for fork in ("galileo", "tsuki", "tsuki-v2"):
    KNOWN_DIFFERENCES[f"eth-transfer.receiver-overflow-by-one-{fork}"] = (
        OVERFLOW_REASON,
        (("state", "0xe700000000000000000000000000000000000001", "balance"), "69993", "70000"),
    )
    KNOWN_DIFFERENCES[f"value-call.overflow-{fork}"] = (
        (("state", "0xe700000000000000000000000000000000000002", "balance"), "13", "20"),
    )
    KNOWN_DIFFERENCES[f"value-create.tx-overflow-{fork}"] = (OVERFLOW_REASON,)


class Difference(Exception):
    """A result differs from the full expected response for this migration."""


def compare_case(case_id, expected, actual, mismatch):
    fields = KNOWN_DIFFERENCES.get(case_id)
    if fields:
        expected = deepcopy(expected)
        for path, before, after in fields:
            at = "$." + ".".join(path)
            parent = expected
            try:
                for key in path[:-1]:
                    parent = parent[key]
                baseline = parent[path[-1]]
            except (KeyError, TypeError) as error:
                raise Difference(f"{at}: missing known difference in golden response") from error
            if baseline != before:
                raise Difference(f"{at}: known difference requires golden {before!r}, got {baseline!r}")
            parent[path[-1]] = after

    difference = mismatch(expected, actual)
    if difference is not None:
        raise Difference(difference)
    return "known" if fields else "exact"


def load_runner(specs):
    suite = specs / "fixtures"
    digest = hashlib.sha256((suite / "manifest.json").read_bytes()).hexdigest()
    if digest != MANIFEST_SHA256:
        raise Difference(
            f"fixture manifest SHA-256 {digest} differs from {MANIFEST_SHA256}"
            f" at dogeos-execution-specs {SPEC_COMMIT}"
        )
    # Read from the supplied checkout without creating Python caches there.
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(specs))
    from spec import runner

    return runner, suite


def check(runner, suite, adapter):
    _, _, cases = runner.load_suite(suite)
    missing = KNOWN_DIFFERENCES.keys() - cases.keys()
    if missing:
        raise Difference(f"known cases absent from suite: {', '.join(sorted(missing))}")
    command = runner.adapter_command([str(adapter)])
    counts = Counter()
    for case_id, (_, case) in cases.items():
        try:
            with TemporaryDirectory(prefix="dogeos-evm2-spec-") as workdir:
                actual = runner.execute(command, case["request"], 5.0, workdir)
            outcome = compare_case(case_id, case["expected"], actual, runner.mismatch)
            counts[outcome] += 1
        except (Difference, runner.SpecError, OSError) as error:
            print(f"FAIL {case_id}: {error}", file=sys.stderr)
            counts["unexpected"] += 1

    print(
        f"{len(cases)} cases: exact={counts['exact']} "
        f"known={counts['known']} unexpected={counts['unexpected']}"
    )
    return int(counts["unexpected"] != 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--specs", type=Path, required=True, help="pinned specs checkout")
    parser.add_argument("--adapter", type=Path, required=True, help="built adapter executable")
    args = parser.parse_args()
    try:
        runner, suite = load_runner(args.specs.resolve())
        try:
            return check(runner, suite, args.adapter.resolve())
        except runner.SpecError as error:
            raise Difference(str(error)) from error
    except (Difference, OSError, ImportError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
