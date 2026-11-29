# Reads the input levels of the camera MCLK pads many times while stock Android's
# camera previews, to see whether a clock reaches them: GPIO 45 (rear) and 46
# (front), bits 13 and 14 of the DIN register for pins 32-63 at 0x10211210. The
# Rust init's `camera mclk` does the same test and finds them never changing.
# Also counts the camera I2C pins 47 and 48. Runs as root in the Alpine chroot
# (capture.sh camclk NAME).
# Usage: python3 mclk_sample.py [SAMPLES]
import mmap, os, sys

samples = int(sys.argv[1]) if len(sys.argv) > 1 else 50000
fd = os.open("/dev/camera-isp", os.O_RDWR | os.O_SYNC)
m = mmap.mmap(fd, 0x1000, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=0x10211000)
words = memoryview(m).cast("I")
pins = {45: 13, 46: 14, 47: 15, 48: 16}
ones = dict.fromkeys(pins, 0)
changes = dict.fromkeys(pins, 0)
last = words[0x210 // 4]
for _ in range(samples):
    value = words[0x210 // 4]
    for pin, bit in pins.items():
        ones[pin] += (value >> bit) & 1
        changes[pin] += ((value ^ last) >> bit) & 1
    last = value
for pin in pins:
    print("pin %d high %d/%d, %d changes" % (pin, ones[pin], samples, changes[pin]))
words.release()
m.close()
os.close(fd)
