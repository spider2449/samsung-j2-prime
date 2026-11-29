# Opens a camera sensor through the kernel the way the Rust init's `camera probe`
# does (set driver, set current, open), under stock Android with the camera app
# closed, to see whether the same calls work there. While it is open, samples the
# MCLK pads. Runs as root in the Alpine chroot. Usage:
#   python3 sensor_open.py rear|front [INDEX]
import fcntl, mmap, os, struct, sys

socket = 2 if sys.argv[1] == "front" else 1
index = int(sys.argv[2]) if len(sys.argv) > 2 else (1 if socket == 2 else 0)
SET_DRIVER, SET_CURRENT, OPEN, CLOSE = 0xC0086923, 0xC0046946, 0x6900, 0x6919
SET_MCLK_PLL = 0xC008693C

isp = os.open("/dev/camera-isp", os.O_RDWR | os.O_SYNC)
gpio_map = mmap.mmap(isp, 0x1000, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=0x10211000)
gpio = memoryview(gpio_map).cast("I")
img_map = mmap.mmap(isp, 0x10000, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=0x15000000)
img = memoryview(img_map).cast("I")


def sample(label):
    counts = [0, 0]
    last = gpio[0x210 // 4]
    for _ in range(20000):
        value = gpio[0x210 // 4]
        counts[0] += ((value ^ last) >> 13) & 1
        counts[1] += ((value ^ last) >> 14) & 1
        last = value
    print("%-12s pad 45 %5d, pad 46 %5d changes" % (label, counts[0], counts[1]))


sensor = os.open("/dev/kd_camera_hw", os.O_RDWR)
# The Rust init's mclk(): the PLL ioctl, then for both TGs PCEN, seninf top PCLK
# enables, SEN_CK 48 MHz / 2 and TGCLK_SEL, before the kernel sets the clock enable.
fcntl.ioctl(sensor, SET_MCLK_PLL, struct.pack("II", 1, 1))
for phase, clock in ((0x8200, 0x8204), (0x8600, 0x8604)):
    img[phase // 4] |= 1 << 31
    img[0x8000 // 4] |= 0xC00
    img[clock // 4] = (img[clock // 4] & ~0x3F3F3F) | 1 | (1 << 16)
    img[phase // 4] = (img[phase // 4] & ~((1 << 2) | (1 << 28) | (1 << 6) | 3)) | 1
# Found on 2026-11-29: each TG's MCLK reaches its pad only while that seninf
# block is enabled (SENINF1_CTRL or SENINF2_CTRL bit 0), as stock Android's HAL
# leaves them from its init.
for control in (0x8100, 0x8500):
    img[control // 4] |= 1
print("TG %08x %08x, %08x %08x" % (img[0x8200 // 4], img[0x8204 // 4], img[0x8600 // 4], img[0x8604 // 4]))
fcntl.ioctl(sensor, SET_DRIVER, struct.pack("II", (socket << 16) | index, 0))
fcntl.ioctl(sensor, SET_CURRENT, struct.pack("I", socket))
try:
    fcntl.ioctl(sensor, OPEN)
    print("open: ok")
    sample("open")
    fcntl.ioctl(sensor, CLOSE)
except OSError as error:
    print("open: %s" % error)
sample("after")
fcntl.ioctl(sensor, SET_MCLK_PLL, struct.pack("II", 0, 1))
for phase in (0x8200, 0x8600):
    img[phase // 4] &= ~(1 << 31)
os.close(sensor)
img.release()
img_map.close()
gpio.release()
gpio_map.close()
os.close(isp)
