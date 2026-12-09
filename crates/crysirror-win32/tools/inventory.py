# SPDX-License-Identifier: MPL-2.0
"""Generate the pinned, non-test import inventory; registration is not a behavior result."""
import argparse
from pathlib import Path
import re
import tarfile

from pe_shims import export_thunks
from com_slots import tables, verify_headers

PIN = "7c9243072755da54054bcaa9e1351371af638ded"
ROOT = Path(__file__).resolve().parents[1]


def rows(archive):
    upstream = {}
    prefix = f"retrowin32-{PIN}/win32/dll/"
    with tarfile.open(archive) as tar:
        for member in tar.getmembers():
            if not member.name.startswith(prefix):
                continue
            match = re.fullmatch(r"(\w+)/src/builtin.rs", member.name[len(prefix):])
            if not match or match[1] == "retrowin32_test":
                continue
            source, table = tar.extractfile(member).read().decode().split("const SHIMS:")
            wrappers = re.split(r"pub unsafe fn\s+(\w+)\s*\(", source)
            signatures = {}
            for wrapper, body in zip(wrappers[1::2], wrappers[2::2], strict=True):
                prelude = body.split("let __trace_record", 1)[0]
                args = re.findall(r"let\s+(\w+)\s*=\s*<([^;]+?)>::from_stack\(\s*mem,\s*stack_args\s*\+\s*(\d+)u32,?\s*\)", prelude)
                assert len(args) == prelude.count("::from_stack"), wrapper
                signatures[wrapper] = "; ".join(f"{offset}:{name} {' '.join(ty.split())}" for name, ty, offset in args) or "-"
            shims = re.findall(r'name: "([^"]+)",\s*func: Handler::(Sync|Async)\(wrappers::(\w+)\)', table)
            assert len(shims) == int(re.search(r'\[Shim; (\d+)usize\]', table)[1]), member.name
            dll = match[1] + ".dll"
            image = tar.extractfile(prefix + match[1] + "/" + dll).read()
            thunks = export_thunks(image)
            # derive/src/dll.rs emits shim thunks in exactly SHIMS order.
            symbol_overrides = {"operator_delete": "??3@YAXPAX@Z", "operator_new": "??2@YAPAXI@Z",
                                    "terminate": "?terminate@@YAXXZ"}
            for (name, dispatch, wrapper), (rva, symbol, ordinal, pop) in zip(shims, thunks, strict=True):
                assert symbol == symbol_overrides.get(wrapper, wrapper), (dll, name, symbol)
                upstream[dll, name] = (dispatch, wrapper, signatures[wrapper], symbol,
                                       str(ordinal), hex(rva), str(pop))
    assert len(upstream) == 663, "unexpected upstream version or generated table format"
    local = {}
    registry = (ROOT / "src/dll.rs").read_text()
    for dll, table in re.findall(r'file_name: "([\w.]+)",\s*shims: &\[(.*?)\]', registry, re.S):
        for name, args, result in re.findall(r'shim\("([^"]+)", "([^"]*)", "([^"]+)"\)', table):
            local[dll, name] = (args or "-", result)
    assert len(local) == registry.count('shim("'), "unparsed local registration"
    yield "dll\texport\tupstream_dispatch\tupstream_wrapper\tguest_stack_byte_offset_and_type\tupstream_pe_symbol\tupstream_pe_ordinal\tupstream_pe_rva\tx86_ret_pop_bytes\trgss_args\trgss_result\tregistration"
    for key in sorted(upstream.keys() | local.keys()):
        if key in upstream and key in local:
            status = "registered"
        elif key in local:
            status = "local-extra"
        elif "::" in key[1]:
            # Upstream shims for COM vtable slots; Windows has no such export.
            status = "com-method"
        elif key[1].startswith("retrowin32_"):
            status = "upstream-internal"
        else:
            status = "missing"
        yield "\t".join((*key, *upstream.get(key, ("-",) * 7), *local.get(key, ("-", "-")), status))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--verify-i686-cc", help="compare COM slots to the supplied i686 MinGW compiler headers")
    args = parser.parse_args()
    slots = tables(args.archive, PIN)
    if args.verify_i686_cc:
        # pinned upstream slots and the local interfaces (com-local.tsv)
        local = [l.split("\t") for l in (ROOT / "com-local.tsv").read_text().splitlines()[1:]]
        verify_headers(slots + [(d, i, int(n), m, "", "", "") for d, i, n, m in local], args.verify_i686_cc)
    slot_lines = ["dll\tinterface\tslot\tmethod\tpinned_dispatch\tpinned_pe_symbol\tpinned_target_rva"]
    slot_lines.extend("\t".join(map(str, row)) for row in slots)
    for name, lines in (("exports.tsv", rows(args.archive)), ("com-vtables.tsv", slot_lines)):
        path = ROOT / name
        text = "\n".join(lines) + "\n"
        if args.check:
            if path.read_text() != text:
                raise SystemExit(f"stale Win32 inventory: {name}")
        else:
            path.write_text(text)
