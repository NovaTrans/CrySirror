#!/usr/bin/env python3
"""Run the unmodified BCAS20097 PPU material-state writer for real disc records.

Only the isolated setup routine executes, not the game scheduler. The FIFO is
in private PowerPC guest RAM; this is not an RSX frame capture. No disc data is
bundled or written. Requires qemu-system-ppc64 and the two decompressed PAKs.
"""
from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
from shutil import which
from socket import AF_UNIX, socket
import struct
import subprocess
import tempfile
import time

from audit_nd_particle_post import PAK
from audit_nd_render_graph import EXPECTED


class Monitor:
    """The disposable guest exposes the GDB remote protocol over a private socket."""
    def __init__(self, path):
        self.sock = socket(AF_UNIX)
        self.sock.settimeout(8)
        self.sock.connect(str(path))
        self.cmd("qSupported:multiprocess+;qXfer:features:read+;xmlRegisters=i386")
        self.cmd("qXfer:features:read:target.xml:0,fff")

    def byte(self):
        b = self.sock.recv(1)
        if not b:
            raise EOFError("guest disconnected")
        return b

    def cmd(self, msg):
        data = msg.encode("ascii")
        self.sock.sendall(b"$" + data + b"#" + f"{sum(data)&255:02x}".encode("ascii"))
        while self.byte() != b"$":
            pass
        buf = bytearray()
        crc = 0
        while (b := self.byte()) != b"#":
            crc += b[0]
            if b == b"}":
                next_byte = self.byte()[0]
                crc += next_byte
                buf.append(next_byte ^ 32)
            else:
                buf.append(b[0])
        if crc & 255 != int(self.byte() + self.byte(), 16):
            raise ValueError("GDB packet checksum")
        self.sock.sendall(b"+")
        return buf.decode("ascii")

    def ok(self, msg):
        reply = self.cmd(msg)
        if reply != "OK":
            raise ValueError(f"guest rejected {msg[:20]}: {reply}")

    def write(self, addr, data):
        for i in range(0, len(data), 512):
            chunk = data[i:i+512]
            self.ok(f"M{addr+i:x},{len(chunk):x}:" + chunk.hex())

    def word(self, addr, value):
        self.write(addr, struct.pack(">I", value))

    def read(self, addr, length):
        return bytes.fromhex(self.cmd(f"m{addr:x},{length:x}"))


def records(post, particles):
    for path, is_post in ((post, True), (particles, False)):
        pak = PAK(path)
        table, = pak.items["MATERIAL_TABLE_1"]
        names = [pak.text(pak.u32(pak.u32(pak.u32(table+36)+4*i)+4))
                 for i in range(pak.u32(table+16))]
        for mat, name_ptr in pak.pointers.items():
            prefix = b"levels/post/" if is_post else b"general/particles/"
            if pak.b[name_ptr:name_ptr+len(prefix)] != prefix or mat+16 not in pak.pointers:
                continue
            if not 0 < pak.u32(mat+12) < 512:
                continue
            name = pak.text(name_ptr)
            for n in range(pak.u32(mat+12)):
                ps = pak.u32(pak.u32(mat+16)+n*4)
                data, idx = pak.u32(ps+16), pak.u16(ps+10)
                if is_post:
                    if idx not in {36, 53, 54, 65, *range(152, 160), 161, 163, 169, 170, 171}:
                        continue
                elif n or name.split("/")[-2] not in {"smoke-soft-add", "explosion-02-fog", "smoke-wispy-02-ambient", "smoke-billow", "smoke-lit2-fog"}:
                    continue
                yield names[idx] if is_post else name, pak.u16(data), bytes(pak.b[data+32:data+64])


def replay(guest, elf, material_states):
    if sha256(elf).hexdigest() != EXPECTED:
        raise ValueError("unsupported game revision; fixed PPU addresses must not be reused")
    ph, = struct.unpack_from(">Q", elf, 32)
    stride, count = struct.unpack_from(">HH", elf, 54)
    seg = [struct.unpack_from(">IIQQQQQQ", elf, ph+i*stride) for i in range(count)]

    def copyva(addr, length):
        off = next(x[2]+addr-x[3] for x in seg if x[0] == 1 and x[3] <= addr <= x[3]+x[5]-length)
        guest.write(addr, elf[off:off+length])

    pc = 0x757bb0
    copyva(pc, 0x2b0)
    copyva(0xe107f8, 4)          # ELF's parent TOC -> material-module TOC
    copyva(0xdcd724-0x7fd8, 4)  # material-module TOC -> command-context cell
    ctx = 0x2000000
    ring, state, stop = ctx+0x4000, ctx+0x2000, ctx+0x5000
    guest.word(0x109a9f4, ctx)
    guest.word(ctx+4, ring+0x400)  # big enough that the refill callback is never called
    guest.word(stop, 0x60000000)
    guest.ok(f"Z0,{stop:x},4")
    for name, fp, data in material_states:
        guest.write(state, data)
        guest.word(ctx+8, ring)
        # PPC ELFv1 big endian, real address mode, initialized stack/TOC and LR.
        for reg, val in [(1, ctx+0xc000), (2, 0xe17d38), (3, state), (4, 1),
                         (64, pc), (65, 1<<63), (67, stop)]:
            guest.ok(f"P{reg:x}={val:016x}")
        guest.cmd("c")
        if int(guest.cmd("p40"), 16) != stop:
            raise RuntimeError("did not return from original PPU function")
        end, = struct.unpack(">I", guest.read(ctx+8, 4))
        if not ring < end <= ring+0x400:
            raise ValueError("bad FIFO length")
        vals = [v[0] for v in struct.iter_unpack(">I", guest.read(ring, end-ring))]
        i, methods = 0, {}
        while i < len(vals):
            addr, n = vals[i]&0x3ffff, vals[i]>>18&2047
            if not n or i+n >= len(vals):
                raise ValueError("unexpected FIFO control packet")
            methods.update((addr+4*j, vals[i+1+j]) for j in range(n))
            i += n+1
        print(f"{name:45} FP{fp:3} state={data[:2].hex()} mask={methods[0x324]:08x} "
              f"depth(test/write/func)={methods[0xa74]}/{methods[0xa70]}/{methods[0xa6c]:04x} "
              f"blend={methods[0x310]} eq={methods[0x320]:08x} src={methods[0x314]:08x} dst={methods[0x318]:08x}")


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("post_pak", type=Path)
    parser.add_argument("particle_pak", type=Path)
    parser.add_argument("--qemu", default=which("qemu-system-ppc64"))
    args = parser.parse_args()
    if not args.qemu:
        parser.error("qemu-system-ppc64 not found")
    with tempfile.TemporaryDirectory(prefix="uc2-ppu-") as d:
        path = Path(d)/"g"
        vm = subprocess.Popen([args.qemu, "-M", "pseries", "-cpu", "power8", "-smp", "1",
                               "-m", "256", "-S", "-display", "none", "-nodefaults", "-nic", "none",
                               "-serial", "none", "-monitor", "none", "-gdb", f"unix:{path},server=on,wait=off"],
                              stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        try:
            for _ in range(150):
                if vm.poll() is not None:
                    raise RuntimeError(vm.stderr.read().decode(errors="replace"))
                if path.exists():
                    break
                time.sleep(.02)
            g = Monitor(path)
            try:
                replay(g, args.elf.read_bytes(), records(args.post_pak, args.particle_pak))
            finally:
                g.sock.close()
        finally:
            vm.terminate()
            vm.wait(timeout=6)

if __name__ == "__main__":
    main()
