#!/usr/bin/env bash
# Builds the J2 Prime's kernel (Samsung's 3.18.19 source for grandpplte) in WSL.
# The source and output must be on a case-sensitive filesystem, so they live under
# the WSL home, not on the Windows drive.
#
# Usage (in WSL): scripts/build-kernel.sh [DEFCONFIG]
#   J2_KERNEL_DIR  work directory, default ~/.cache/j2-kernel
#   J2_COMPILER    gcc48 (default): AOSP's arm-eabi-4.8, the compiler Samsung's
#                  stock kernel names ("gcc version 4.8 (GCC)"), fetched once
#                  from android.googlesource.com;
#                  gcc49: the A32 project's arm-linux-androideabi-4.9 (J2_GCC).
#                  A gcc49 build hung before the RAM console on 2026-12-05.
#
# Writes $J2_KERNEL_DIR/out/arch/arm/boot/zImage and System.map.
set -euo pipefail

work=${J2_KERNEL_DIR:-$HOME/.cache/j2-kernel}
compiler=${J2_COMPILER:-gcc48}
defconfig=${1:-grandpplte_defconfig}
source_dir=$work/source
out=$work/out

[ -d "$source_dir" ] || git clone --depth 1 https://github.com/speck99/kernel_samsung_grandpplte "$source_dir"

bin=$work/bin-$compiler
mkdir -p "$bin"
case $compiler in
    gcc48)
        gcc_dir=$work/gcc48
        if [ ! -x "$gcc_dir/bin/arm-eabi-gcc" ]; then
            mkdir -p "$gcc_dir"
            curl -sSfL "https://android.googlesource.com/platform/prebuilts/gcc/linux-x86/arm/arm-eabi-4.8/+archive/refs/tags/android-6.0.1_r81.tar.gz" \
                | tar -xz -C "$gcc_dir"
        fi
        for tool in "$gcc_dir"/bin/arm-eabi-*; do
            name=$(basename "$tool")
            ln -sf "$tool" "$bin/j2-${name#arm-eabi-}"
        done
        ;;
    gcc49)
        gcc_dir=${J2_GCC:-/mnt/f/coding/otherPrj/amazing-a32-os/toolchains/arm-linux-androideabi-4.9}
        # Its arm-linux-androideabi-gcc is AOSP's Python 2 wrapper; call the
        # compiler behind it through a prefix of our own, and the binutils as they are.
        for tool in "$gcc_dir"/bin/arm-linux-androideabi-*; do
            name=$(basename "$tool")
            case $name in
                arm-linux-androideabi-gcc) ln -sf "$gcc_dir/bin/arm-linux-androideabi-gcc-4.9.x" "$bin/j2-gcc" ;;
                arm-linux-androideabi-gcc-4.9*) ;;
                *) ln -sf "$tool" "$bin/j2-${name#arm-linux-androideabi-}" ;;
            esac
        done
        ;;
    *) echo "J2_COMPILER must be gcc48 or gcc49" >&2; exit 1 ;;
esac
"$bin/j2-gcc" --version | head -1

# The touch firmware is only in the source as .fw.ihex. Samsung's rule copies a .fw
# from the source into the output, and the assembler (run in the output directory)
# reads it there; with O= make sometimes skips the copy, so convert it into both.
for ihex in "$source_dir"/firmware/*/*.fw.ihex; do
    for fw in "${ihex%.ihex}" "$out/${ihex#"$source_dir"/}"; do
        fw=${fw%.ihex}
        mkdir -p "$(dirname "$fw")"
        [ -e "$fw" ] || "$bin/j2-objcopy" -I ihex -O binary "$ihex" "$fw"
    done
done

# -fcommon: the old dtc defines yylloc twice, which GCC 10 and later refuse.
# array-bounds: GCC 4.9 warns where Samsung's GCC 4.8 did not (MediaTek's Wi-Fi
# nic.c), and the vendor tree builds with -Werror.
make=(make -C "$source_dir" O="$out" ARCH=arm CROSS_COMPILE="$bin/j2-" HOSTCFLAGS=-fcommon
    KCFLAGS=-Wno-error=array-bounds -j"$(nproc)")
"${make[@]}" "$defconfig"
"${make[@]}" zImage
ls -l "$out/arch/arm/boot/zImage" "$out/System.map"
