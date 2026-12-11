"""Build a temporary, bounded native-job replay from the user's installed ELF."""
import contextlib
import hashlib
import re
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

from audit_nd_render_graph import EXPECTED

# PPU registry entry, original job address and size. Deliberately do not
# identify these programs by the names of pre-existing scratch files.
JOBS = {
    "ParticleCull": (0xdd1ab4, 0xbb8900, 0x16260),
    "ParticleSort": (0xdd1acc, 0xbceb80, 0x3ac0),
    "Bloom": (0xdd1bb8, 0xc25380, 0x3c10),
    "Upsample": (0xdd1bc4, 0xc29000, 0x1f90),
    "PostProcessing": (0xdd1bd0, 0xc19500, 0x8190),
    "MotionBlur": (0xdd1bdc, 0xc21700, 0x2490),
}
LINE = re.compile(r"^\s*([0-9a-f]+):\s+(?:[0-9a-f]{2} ){4}\s*([a-z0-9]+)\s*([^#]*)")
ARG = re.compile(r"(?<!\w)-?(?:0x[\da-f]+|\d+)")


@contextlib.contextmanager
def fixture(elf, name, ranges, entry, objdump, cxx):
    data = elf.read_bytes()
    if hashlib.sha256(data).hexdigest() != EXPECTED:
        raise ValueError("this oracle supports only the verified BCAS20097 ELF")
    phoff = struct.unpack_from(">Q", data, 32)[0]
    step, n = struct.unpack_from(">HH", data, 54)
    segs = [struct.unpack_from(">IIQQQQQQ", data, phoff + k*step) for k in range(n)]
    def region(va, size):
        s = next(s for s in segs if s[0] == 1 and s[3] <= va <= s[3] + s[5] - size)
        off = s[2] + va - s[3]
        return data[off:off+size]
    record, address, length = JOBS[name]
    addr, size, label = struct.unpack(">3I", region(record, 12))
    if (addr, size) != (address, length) or region(label,len(name)+1) != name.encode()+b"\0":
        raise ValueError(f"invalid {name} registry entry")
    base = Path(__file__).parent
    with tempfile.TemporaryDirectory(prefix="crys-disc-post-") as tmp:
        work = Path(tmp)
        job = work / "job"
        job.write_bytes(region(addr, size))
        asm = subprocess.check_output([objdump,"-D","-b","binary","-m","spu","-EB",str(job)],text=True)
        common = (base / "nd_spu_brightpass_fixture.cpp").read_text()
        ops = set(re.findall(r"OP_(\w+)",common))
        code = []
        for line in asm.splitlines():
            m = LINE.match(line)
            if not m:
                continue
            pc, op = int(m[1],16), m[2]
            if not any(start <= pc <= end for start,end in ranges):
                continue
            if op not in ops:
                raise ValueError(f"unsupported {name} instruction at {pc:x}: {op}")
            args = [str(int(a,0)) for a in ARG.findall(m[3])]
            code.append(f"I[0x{pc:x}/4]={{OP_{op}," + ",".join(args)+"};")
        (work/"brightpass-local.inl").write_text("enum {none,"+",".join("OP_"+o for o in sorted(ops))+"};\nvoid init(){\n"+"\n".join(code)+"\n}\n")
        (work/"nd_spu_brightpass_fixture.cpp").write_text(common)
        shutil.copyfile(base/entry, work/"test.cpp")
        exe = work/"run"
        subprocess.run([cxx,"-std=c++17","-O2",str(work/"test.cpp"),"-o",str(exe)],check=True)
        yield work, exe, job
