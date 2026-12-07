import sys, collections
S = sys.argv[1]
out_path = sys.argv[2]
VERS = [("ec", 1, "2017.4"), ("ai", 2, "2018.2"), ("kks", 4, "2019.4")]
want = set(l.strip() for l in open(f"{S}/ht/want.txt"))   # Type::name (survey keys)
rows = collections.OrderedDict()
skipped = collections.Counter()
for tag, bit, _ in VERS:
    rets = {}
    for line in open(f"{S}/rets-{tag}.tsv"):
        key, arity, st, kind = line.rstrip("\n").split("\t")
        rets.setdefault(key, []).append((int(arity), st == "static", kind))
    for line in open(f"{S}/ht/stubs-{tag}.tsv"):
        parts = line.rstrip("\n").split("\t")
        name, cls, val = parts[0], parts[1], parts[2]
        # Loads from memory (float/double) may read mutable globals: skipped.
        if cls == "absent" and "+" not in name:
            # Registered by no native code in this player: the managed call
            # fails with MissingMethodException.
            for arity, static, kind in rets.get(name, []):
                if name in want:
                    t, m = name.split("::", 1)
                    key = (t, m, arity, static, "Missing")
                    rows[key] = rows.get(key, 0) | bit
            continue
        if cls not in ("void", "zero", "imm", "fzero"):
            continue
        for arity, static, kind in rets.get(name, []):
            if name not in want:
                continue
            k = None
            if cls == "void":
                k = "Void" if kind == "void" else None
            elif cls == "zero":
                k = {"void": "Void", "bool": "Bool(false)", "i32": "I32(0)", "i64": "I64(0)", "nint": "NInt(0)", "ref": "Null"}.get(kind)
            elif cls == "imm":
                v = int(val)
                k = {"bool": f"Bool({'true' if v else 'false'})", "i32": f"I32({v if -2**31 <= v < 2**31 else (v & 0xffffffff) - (2**32 if v & 0x80000000 else 0)})", "i64": f"I64({v})", "nint": f"NInt({v})", "void": "Void"}.get(kind)
            elif cls == "fzero":
                k = {"f32": "F32(0.0)", "f64": "F64(0.0)", "void": "Void"}.get(kind)
            elif cls == "float" and kind == "f32" and val != "?":
                k = f"F32({float(val)!r})"
            elif cls == "double" and kind == "f64" and val != "?":
                k = f"F64({float(val)!r})"
            if k is None:
                skipped[(cls, kind)] += 1
                continue
            t, m = name.split("::", 1)
            # The player cannot load procedural (Substance) materials.
            if t == "UnityEngine.ProceduralMaterial" and m == "get_isSupported":
                continue
            key = (t, m, arity, static, k)
            rows[key] = rows.get(key, 0) | bit
with open(out_path, "w") as f:
    f.write("// SPDX-License-Identifier: MPL-2.0\n")
    f.write("// @generated from the Windows UnityPlayer.dll of Unity 2017.4.24f1 (bit 1),\n")
    f.write("// 2018.2.21f1 (bit 2) and 2019.4.9f1 (bit 4); see player_stubs.rs.\n")
    f.write("use super::Stub::{self, *};\n\n")
    f.write("#[rustfmt::skip]\npub(super) const ROWS: &[(u8, &str, &str, u8, bool, Stub)] = &[\n")
    for (t, m, arity, static, k), mask in sorted(rows.items()):
        f.write(f'    ({mask}, "{t}", "{m}", {arity}, {"true" if static else "false"}, {k}),\n')
    f.write("];\n")
print(len(rows), "rows;", "skipped", dict(skipped))
