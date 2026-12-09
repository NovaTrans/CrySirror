#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Join a Cecil signature inventory to a matching player's binding report and reviewed evidence."""
import argparse
import csv
from collections import Counter
from pathlib import Path
import sys


def rows(path):
    with path.open(encoding="utf-8", newline="") as stream:
        yield from csv.DictReader(stream, delimiter="\t")


def unique_index(items, key):
    result = {}
    for row in items:
        identity = tuple(row[field] for field in key)
        if identity in result:
            raise ValueError(f"duplicate identity {identity}")
        result[identity] = row
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inventory", type=Path)
    parser.add_argument("--bindings", type=Path, help="CRYSIRROR_UNITY_ICALL_MATRIX from this installation")
    parser.add_argument("--references", type=Path, help="exact --referenced-icalls TSV for these game assemblies")
    parser.add_argument("--evidence", type=Path, help="TSV keyed by MVID and MethodDef token")
    parser.add_argument("--profile", help="restrict a multi-profile reviewed evidence table")
    args = parser.parse_args()
    bindings = unique_index(rows(args.bindings), ("mvid", "token")) if args.bindings else {}
    references = unique_index(rows(args.references), ("mvid", "token")) if args.references else {}
    evidence = rows(args.evidence) if args.evidence else ()
    reviewed = unique_index((r for r in evidence if args.profile is None or r["profile"] == args.profile), ("mvid", "token"))
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    counts = Counter()
    referenced_bindings = Counter()
    columns = ("assembly", "mvid", "token", "instance", "generic_arity", "signature",
                     "assembly_shape", "binding", "route", "assessment", "evidence")
    writer.writerow(columns + (("statically_referenced",) if args.references else ()))
    seen = set()
    for row in rows(args.inventory):
        identity = row["mvid"], row["token"]
        if identity in seen:
            raise ValueError(f"duplicate MethodDef {identity}")
        seen.add(identity)
        module = row["assembly"].split(",", 1)[0] + ".dll"
        entry = bindings.pop(identity, None)
        if entry and entry["module"] != module:
            raise ValueError(f"module name mismatch for {identity}")
        binding = entry["binding"] if entry else ""
        shape = row["implementation"]
        if binding and shape != "internal-call":
            raise ValueError(f"binding refers to a different method shape: {identity}")
        reference = references.pop(identity, None)
        if reference:
            if reference["signature"] != row["signature"] or shape != "internal-call":
                raise ValueError(f"reference does not match internal-call declaration: {identity}")
            referenced_bindings[binding or "unknown"] += 1
        result = reviewed.pop(identity, None)
        if result:
            if result["signature"] != row["signature"]:
                raise ValueError(f"evidence signature mismatch: {identity}")
            route, status, reason = (result[k] for k in ("route", "assessment", "evidence"))
            if binding == "unbound" and status in ("behavior-tested", "differential-tested"):
                raise ValueError(f"tested method has no registered binding: {identity}")
        else:
            status = "unbound" if binding == "unbound" else "unreviewed"
            route, reason = "", ""
        counts[status] += 1
        fields = (row["assembly"], *identity, row["instance"], row["generic_arity"],
                         row["signature"], shape, binding, route, status, reason)
        writer.writerow(fields + (("yes" if reference else "no",) if args.references else ()))
    if references:
        raise ValueError(f"unmatched referenced MethodDefs: {len(references)}")
    if bindings or reviewed:
        raise ValueError(f"unmatched binding/evidence identities: {len(bindings)}/{len(reviewed)}")
    for status, count in sorted(counts.items()):
        print(f"{status}\t{count}", file=sys.stderr)
    for binding, count in sorted(referenced_bindings.items()):
        print(f"statically-referenced-{binding}\t{count}", file=sys.stderr)


if __name__ == "__main__":
    main()
