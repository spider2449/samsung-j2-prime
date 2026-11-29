# Finds what stock Android's camera has on that makes the MCLK reach its pad, with
# the camera app closed: opens the ISP as the Rust init does, then adds one step
# at a time and samples the pads after each. Runs as root in the Alpine chroot.
# Usage: python3 mclk_steps.py rear|front [ADDRESS=VALUE ...]
# Each ADDRESS=VALUE (hex, under 0x15000000-0x1500ffff) is written in turn after
# the seninf step, and kept, with a sample after each.
import fcntl, mmap, os, struct, sys

front = sys.argv[1] == "front"
phase = 0x8600 if front else 0x8200   # seninf TG2 or TG1 PH_CNT, from 0x15000000
SET_MCLK_PLL = 0xC008693C             # _IOWR('i', 60, 8 bytes), as in the strace

isp = os.open("/dev/camera-isp", os.O_RDWR | os.O_SYNC)
gpio_map = mmap.mmap(isp, 0x1000, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=0x10211000)
gpio = memoryview(gpio_map).cast("I")
img_map = mmap.mmap(isp, 0x10000, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=0x15000000)
img = memoryview(img_map).cast("I")


def clocks():
    try:
        lines = open("/sys/kernel/debug/clk/clk_summary").read().splitlines()
    except OSError as error:
        return str(error)
    keep = [l.split()[:3] for l in lines if any(n in l for n in ("camtg_sel", "sen_tg", "sen_cam"))]
    return "; ".join(" ".join(k) for k in keep)


def sample(label):
    counts = [0, 0]
    last = gpio[0x210 // 4]
    for _ in range(20000):
        value = gpio[0x210 // 4]
        counts[0] += ((value ^ last) >> 13) & 1
        counts[1] += ((value ^ last) >> 14) & 1
        last = value
    print("%-28s TG %08x %08x, pad 45 %5d, pad 46 %5d changes | %s"
          % (label, img[phase // 4], img[(phase + 4) // 4], counts[0], counts[1], clocks()))


sample("ISP open")
img[(phase + 4) // 4] = 0x00010001           # TG SEN_CK: 48 MHz / 2
img[phase // 4] = 0xA0000001                 # PCEN, clock enable, TGCLK_SEL
sample("seninf on")
for write in sys.argv[2:]:
    address, value = (int(part, 16) for part in write.split("="))
    img[(address - 0x15000000) // 4] = value
    sample("+ %08x = %08x" % (address, value))
sensor = os.open("/dev/kd_camera_hw", os.O_RDWR)
for on, freq in ((1, 1),):
    try:
        fcntl.ioctl(sensor, SET_MCLK_PLL, struct.pack("II", on, freq))
        sample("+ MCLK PLL ioctl {%d,%d}" % (on, freq))
    except OSError as error:
        print("MCLK PLL ioctl failed: %s" % error)
img[0x8000 // 4] |= 0xC00                    # seninf top: PCLK enables
sample("+ seninf top 0xc00")
fcntl.ioctl(sensor, SET_MCLK_PLL, struct.pack("II", 0, 1))
img[phase // 4] = 0
sample("off")
os.close(sensor)
for view in (gpio, img):
    view.release()
gpio_map.close()
img_map.close()
os.close(isp)
