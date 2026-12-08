# SPDX-License-Identifier: MPL-2.0
"""Match pinned interface declarations to actual guest vtable pointer values."""
import re
import subprocess
import tarfile
from pe_shims import PE32, export_thunks


def tables(archive, pin):
    rows = []
    with tarfile.open(archive) as tar:
        prefix = f"retrowin32-{pin}/win32/dll/"
        for dll in ("ddraw", "dinput", "dsound"):
            dll_path = prefix + dll + "/"
            image = tar.extractfile(dll_path + dll + ".dll").read()
            pe = PE32(image)
            exports = {name: rva for rva, name, _ in pe.exports()}
            shims = {name for _, name, _, _ in export_thunks(image) if name.startswith("IDirect")}
            seen = set()
            for member in tar.getmembers():
                if not member.name.startswith(dll_path + "src/") or not member.name.endswith(".rs"):
                    continue
                source = tar.extractfile(member).read().decode()
                modules = re.split(r"pub mod (IDirect\w+)\s*\{", source)
                for interface, body in zip(modules[1::2], modules[2::2], strict=True):
                    block = re.search(r"vtable!\[(.*?)\];", body, re.S)
                    entries = re.sub(r"//[^\n]*", "", block[1]).strip().rstrip(",").split(",")
                    table = pe.offset(exports[interface])
                    for slot, entry in enumerate(entries):
                        method, handler = (s.strip() for s in entry.split(":", 1))
                        symbol = interface + "_" + method
                        status = {"ok": "direct", "todo": "upstream-UD2"}.get(handler)
                        if status is None:
                            target = re.fullmatch(r"\((\w+)::(\w+)\)", handler)
                            assert target, (interface, method, handler)
                            symbol = "_".join(target.groups())
                            status = "forward"
                        rva = pe.dword(table + slot * 4) - pe.base
                        assert exports[symbol] == rva, (interface, slot, symbol)
                        if status == "upstream-UD2":
                            pos = pe.offset(rva)
                            assert image[pos:pos+2] == b"\x0f\x0b"
                        else:
                            assert symbol in shims
                            seen.add(symbol)
                        rows.append((dll + ".dll", interface, slot, method, status, symbol, hex(rva)))
            assert seen == shims, (dll, seen ^ shims)
    return sorted(rows, key=lambda row: row[:3])


def verify_headers(rows, compiler):
    """Check x86 slot offsets against separate DirectX C interface declarations."""
    source = ['#define DIRECTINPUT_VERSION 0x0800', '#include <windows.h>',
              '#include <stddef.h>', '#include <ddraw.h>', '#include <dinput.h>',
              '#include <dsound.h>', '_Static_assert(sizeof(void *) == 4, "x86 required");']
    for _, interface, slot, method, _, _, _ in rows:
        typename = interface + ("A" if interface in ("IDirectInput", "IDirectInputDevice") else "") + "Vtbl"
        source.append(f'_Static_assert(offsetof({typename}, {method}) == {slot * 4}, "{interface}::{method}");')
    subprocess.run([compiler, "-std=c11", "-Werror", "-x", "c", "-fsyntax-only", "-"],
                   input="\n".join(source), text=True, check=True)
