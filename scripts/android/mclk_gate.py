# Tests which register gates the camera MCLK, while stock Android previews: samples
# the MCLK pads, then clears one register bit, samples again, and restores the bit.
# Runs as root in the Alpine chroot. Usage:
#   python3 mclk_gate.py ADDRESS BIT          e.g. 0x15004410 0 (TG1 SEN_MODE CMOS_EN)
#   python3 mclk_gate.py ADDRESS =VALUE       writes VALUE instead, both hex
import mmap, os, sys

address = int(sys.argv[1], 16)
value = int(sys.argv[2][1:], 16) if sys.argv[2].startswith("=") else None
bit = None if value is not None else int(sys.argv[2])
BASES = [(0x15000000, 0x10000), (0x10211000, 0x1000), (0x10215000, 0x3000), (0x1500C000, 0x1000)]
fd = os.open("/dev/camera-isp", os.O_RDWR | os.O_SYNC)
gpio_map = mmap.mmap(fd, 0x1000, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=0x10211000)
gpio = memoryview(gpio_map).cast("I")
base, size = next((b, s) for b, s in BASES if b <= address < b + s)
reg_map = mmap.mmap(fd, size, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=base)
reg = memoryview(reg_map).cast("I")
index = (address - base) // 4


def sample(label):
    counts = {45: 0, 46: 0}
    last = gpio[0x210 // 4]
    for _ in range(20000):
        value = gpio[0x210 // 4]
        counts[45] += ((value ^ last) >> 13) & 1
        counts[46] += ((value ^ last) >> 14) & 1
        last = value
    print("%s: %08x = %08x; pin 45 %d changes, pin 46 %d changes" % (label, address, reg[index], counts[45], counts[46]))


sample("before")
original = reg[index]
reg[index] = value if value is not None else original & ~(1 << bit)
sample("value %08x" % value if value is not None else "bit %d clear" % bit)
reg[index] = original
sample("restored")
for view in (gpio, reg):
    view.release()
gpio_map.close()
reg_map.close()
os.close(fd)
