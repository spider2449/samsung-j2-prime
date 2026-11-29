# Dumps the camera hardware registers while stock Android's camera previews, to
# copy its settings, as amazing-a32-os did with its cam-dump.py. Runs as root in
# the Alpine chroot under stock Android (capture.sh cam NAME).
#
# The ranges are the ones MediaTek's MT6735 ISP driver (camera_isp_D1.c, used on
# the MT6737T) lets /dev/camera-isp map, with the offset as the physical address.
# The interrupt status registers its handlers read are skipped, because reading
# them may clear them and lose an interrupt Android's camera waits for. Those of the
# D2 driver (MT6735M) are skipped too, in case this kernel built that one.
# Usage: python3 cam_dump.py OUT.txt
import mmap, os, sys

# (name, mapping base, mapping size, first, last)
RANGES = [
    ("imgsys", 0x15000000, 0x10000, 0x15000000, 0x15001000),
    ("cam", 0x15000000, 0x10000, 0x15004000, 0x15008000),
    ("seninf", 0x15000000, 0x10000, 0x15008000, 0x15009000),
    ("camsv", 0x15000000, 0x10000, 0x15009000, 0x1500A000),
    ("mipirx", 0x1500C000, 0x1000, 0x1500C000, 0x1500D000),
    ("mipi_ana", 0x10215000, 0x3000, 0x10215000, 0x10218000),
    ("gpio", 0x10211000, 0x1000, 0x10211000, 0x10212000),
]
CAM = 0x15004000
SKIP = {CAM + o for o in (
    # D1: INT_P1_ST, _ST2, _ST_D, _ST2_D, INT_P2_ST, INT_STATUSX, 2X, 3X
    0x4C, 0x54, 0x5C, 0x64, 0x6C, 0x70, 0x74, 0x78,
    # D1: CAMSV and CAMSV2 interrupt status
    0x500C, 0x580C,
    # D2: INT, DMA, INTB, DMAB, INTC, DMAC, INTX, DMAX status and FBC_INT
    0x24, 0x28, 0x30, 0x34, 0x3C, 0x40, 0x44, 0x48, 0xFC,
)}

fd = os.open("/dev/camera-isp", os.O_RDWR | os.O_SYNC)
lines = []
for name, base, size, first, last in RANGES:
    try:
        m = mmap.mmap(fd, size, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=base)
    except OSError as error:
        lines.append("%s mmap %08x failed: %s" % (name, base, error))
        continue
    words = memoryview(m).cast("I")
    for addr in range(first, last, 4):
        value = "skipped" if addr in SKIP else "%08x" % words[(addr - base) // 4]
        lines.append("%s %08x %s" % (name, addr, value))
    words.release()
    m.close()
os.close(fd)
open(sys.argv[1], "w").write("\n".join(lines) + "\n")
print("wrote %d lines to %s" % (len(lines), sys.argv[1]))
