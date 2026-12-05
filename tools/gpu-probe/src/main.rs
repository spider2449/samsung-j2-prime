//! Draws a Mandelbrot set with the Mali-T720 through the stock EGL and GLES 2
//! libraries, into an off-screen pbuffer, and saves it as a PPM file.
//!
//! It runs under bionic, the phone's Android C library, because the GPU's user
//! space driver (`libGLES_mali.so`) is built for it. There is no NDK here, so the
//! program needs no C runtime objects: `_start` hands the stack to bionic's
//! `__libc_init`, as Android's `crtbegin_dynamic.o` does.
//!
//! Usage: gpu-probe OUTPUT.ppm [SIZE [ITERATIONS [CENTER_X CENTER_Y HALF_WIDTH]]]
//!
//! It prints two lines: the GL vendor, renderer and version, then the times.

#![no_std]
#![no_main]

use core::ffi::{c_char, c_int, c_void, CStr};
use core::ptr::{null, null_mut};

// The kernel enters in ARM state, while this target compiles to Thumb. The PC
// reads 8 bytes ahead in ARM state; the words hold offsets from there.
core::arch::global_asm!(
    ".arm",
    ".globl _start",
    ".type _start, %function",
    "_start:",
    "mov r0, sp",
    "mov r1, #0",
    "ldr r2, 1f",
    "2: add r2, pc, r2",
    "ldr r3, 3f",
    "4: add r3, pc, r3",
    "b __libc_init",
    "1: .word main - (2b + 8)",
    "3: .word STRUCTORS - (4b + 8)",
    ".thumb",
);

/// The preinit, init and fini arrays bionic's `__libc_init` takes. The linker
/// runs the first two itself; there are no destructors.
#[repr(C)]
struct Structors([*const c_void; 3]);
unsafe impl Sync for Structors {}
#[no_mangle]
static STRUCTORS: Structors = Structors([null(); 3]);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { exit(3) }
}

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglSurface = *mut c_void;
type EglContext = *mut c_void;

extern "C" {
    fn printf(format: *const c_char, ...) -> c_int;
    fn exit(code: c_int) -> !;
    fn open(path: *const c_char, flags: c_int, mode: c_int) -> c_int;
    fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn malloc(size: usize) -> *mut u8;
    fn atoi(text: *const c_char) -> c_int;
    fn atof(text: *const c_char) -> f64;
    fn clock_gettime(clock: c_int, time: *mut [i32; 2]) -> c_int;

    fn eglGetDisplay(display: *mut c_void) -> EglDisplay;
    fn eglInitialize(display: EglDisplay, major: *mut i32, minor: *mut i32) -> u32;
    fn eglChooseConfig(display: EglDisplay, attributes: *const i32, configs: *mut EglConfig, size: i32, count: *mut i32) -> u32;
    fn eglCreatePbufferSurface(display: EglDisplay, config: EglConfig, attributes: *const i32) -> EglSurface;
    fn eglCreateContext(display: EglDisplay, config: EglConfig, share: EglContext, attributes: *const i32) -> EglContext;
    fn eglMakeCurrent(display: EglDisplay, draw: EglSurface, read: EglSurface, context: EglContext) -> u32;
    fn eglGetError() -> i32;
    fn eglTerminate(display: EglDisplay) -> u32;

    fn glGetString(name: u32) -> *const c_char;
    fn glCreateShader(kind: u32) -> u32;
    fn glShaderSource(shader: u32, count: i32, sources: *const *const c_char, lengths: *const i32);
    fn glCompileShader(shader: u32);
    fn glGetShaderiv(shader: u32, name: u32, value: *mut i32);
    fn glGetShaderInfoLog(shader: u32, size: i32, length: *mut i32, log: *mut c_char);
    fn glCreateProgram() -> u32;
    fn glAttachShader(program: u32, shader: u32);
    fn glBindAttribLocation(program: u32, index: u32, name: *const c_char);
    fn glLinkProgram(program: u32);
    fn glGetProgramiv(program: u32, name: u32, value: *mut i32);
    fn glUseProgram(program: u32);
    fn glGetUniformLocation(program: u32, name: *const c_char) -> i32;
    fn glUniform1f(location: i32, value: f32);
    fn glUniform2f(location: i32, x: f32, y: f32);
    fn glVertexAttribPointer(index: u32, size: i32, kind: u32, normalized: u8, stride: i32, data: *const c_void);
    fn glEnableVertexAttribArray(index: u32);
    fn glViewport(x: i32, y: i32, width: i32, height: i32);
    fn glDrawArrays(mode: u32, first: i32, count: i32);
    fn glFinish();
    fn glReadPixels(x: i32, y: i32, width: i32, height: i32, format: u32, kind: u32, pixels: *mut c_void);
    fn glGetError() -> u32;
}

const EGL_NONE: i32 = 0x3038;
const EGL_RED_SIZE: i32 = 0x3024;
const EGL_GREEN_SIZE: i32 = 0x3023;
const EGL_BLUE_SIZE: i32 = 0x3022;
const EGL_ALPHA_SIZE: i32 = 0x3021;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: i32 = 0x1;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_ES2_BIT: i32 = 0x4;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;

const GL_VENDOR: u32 = 0x1F00;
const GL_RENDERER: u32 = 0x1F01;
const GL_VERSION: u32 = 0x1F02;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_FLOAT: u32 = 0x1406;
const GL_TRIANGLE_STRIP: u32 = 5;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const CLOCK_MONOTONIC: c_int = 1;
const O_WRONLY_CREAT_TRUNC: c_int = 0o1 | 0o100 | 0o1000;

const VERTEX: &CStr = c"attribute vec2 position;
uniform vec2 center;
uniform float half_width;
varying vec2 point;
void main() {
    point = center + half_width * position;
    gl_Position = vec4(position, 0.0, 1.0);
}";

const FRAGMENT: &CStr = c"precision highp float;
varying vec2 point;
uniform float limit;
void main() {
    vec2 z = vec2(0.0);
    float steps = 0.0;
    for (int i = 0; i < 1024; i++) {
        if (float(i) >= limit || dot(z, z) > 4.0) break;
        z = vec2(z.x * z.x - z.y * z.y, 2.0 * z.x * z.y) + point;
        steps += 1.0;
    }
    float t = steps / limit;
    gl_FragColor = steps >= limit ? vec4(0.05, 0.06, 0.09, 1.0)
        : vec4(0.95 * sqrt(t), 0.55 * t, 0.2 + 0.6 * (1.0 - t) * t * 4.0, 1.0);
}";

fn milliseconds() -> f64 {
    let mut time = [0i32; 2];
    unsafe { clock_gettime(CLOCK_MONOTONIC, &mut time) };
    time[0] as f64 * 1000.0 + time[1] as f64 / 1_000_000.0
}

fn fail(what: &CStr) -> ! {
    unsafe {
        printf(c"failed: %s (EGL 0x%x, GL 0x%x)\n".as_ptr(), what.as_ptr(), eglGetError(), glGetError());
        exit(1)
    }
}

unsafe fn shader(kind: u32, source: &CStr) -> u32 {
    let shader = glCreateShader(kind);
    let text = source.as_ptr();
    glShaderSource(shader, 1, &text, null());
    glCompileShader(shader);
    let mut ok = 0;
    glGetShaderiv(shader, GL_COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut log = [0 as c_char; 1024];
        glGetShaderInfoLog(shader, log.len() as i32, null_mut(), log.as_mut_ptr());
        printf(c"shader log: %s\n".as_ptr(), log.as_ptr());
        fail(c"compile a shader");
    }
    shader
}

fn header(size: i32, buffer: &mut [u8; 32]) -> usize {
    // "P6\n<size> <size>\n255\n"
    let mut length = 0;
    let mut push = |byte: u8, length: &mut usize| {
        buffer[*length] = byte;
        *length += 1;
    };
    for &byte in b"P6\n" {
        push(byte, &mut length);
    }
    for _ in 0..2 {
        let mut digits = [0u8; 10];
        let mut count = 0;
        let mut value = size;
        loop {
            digits[count] = b'0' + (value % 10) as u8;
            count += 1;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        for index in (0..count).rev() {
            push(digits[index], &mut length);
        }
        push(b' ', &mut length);
    }
    length -= 1;
    for &byte in b"\n255\n" {
        push(byte, &mut length);
    }
    length
}

#[no_mangle]
pub unsafe extern "C" fn main(argc: c_int, argv: *const *const c_char) -> c_int {
    if argc < 2 {
        printf(c"usage: gpu-probe OUTPUT.ppm [SIZE] [ITERATIONS]\n".as_ptr());
        return 2;
    }
    let output = *argv.add(1);
    let size = if argc > 2 { atoi(*argv.add(2)).clamp(16, 2048) } else { 512 };
    let limit = if argc > 3 { atoi(*argv.add(3)).clamp(1, 1024) } else { 256 };
    // The whole set by default: real part -2.2 to 0.8, imaginary part -1.5 to 1.5.
    let (center_x, center_y, half_width) =
        if argc > 6 { (atof(*argv.add(4)), atof(*argv.add(5)), atof(*argv.add(6))) } else { (-0.7, 0.0, 1.5) };

    let started = milliseconds();
    let display = eglGetDisplay(null_mut());
    let (mut major, mut minor) = (0, 0);
    if eglInitialize(display, &mut major, &mut minor) == 0 {
        fail(c"eglInitialize");
    }
    let wanted = [
        EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT,
        EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8, EGL_NONE,
    ];
    let mut config = null_mut();
    let mut count = 0;
    if eglChooseConfig(display, wanted.as_ptr(), &mut config, 1, &mut count) == 0 || count == 0 {
        fail(c"eglChooseConfig");
    }
    let surface = eglCreatePbufferSurface(display, config, [EGL_WIDTH, size, EGL_HEIGHT, size, EGL_NONE].as_ptr());
    if surface.is_null() {
        fail(c"eglCreatePbufferSurface");
    }
    let context = eglCreateContext(display, config, null_mut(), [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE].as_ptr());
    if context.is_null() {
        fail(c"eglCreateContext");
    }
    if eglMakeCurrent(display, surface, surface, context) == 0 {
        fail(c"eglMakeCurrent");
    }
    printf(c"EGL %d.%d, %s, %s, %s\n".as_ptr(), major, minor, glGetString(GL_VENDOR), glGetString(GL_RENDERER), glGetString(GL_VERSION));
    let ready = milliseconds();

    let program = glCreateProgram();
    glAttachShader(program, shader(GL_VERTEX_SHADER, VERTEX));
    glAttachShader(program, shader(GL_FRAGMENT_SHADER, FRAGMENT));
    glBindAttribLocation(program, 0, c"position".as_ptr());
    glLinkProgram(program);
    let mut linked = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &mut linked);
    if linked == 0 {
        fail(c"link the program");
    }
    glUseProgram(program);
    glUniform1f(glGetUniformLocation(program, c"limit".as_ptr()), limit as f32);
    glUniform2f(glGetUniformLocation(program, c"center".as_ptr()), center_x as f32, center_y as f32);
    glUniform1f(glGetUniformLocation(program, c"half_width".as_ptr()), half_width as f32);
    let square: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
    glVertexAttribPointer(0, 2, GL_FLOAT, 0, 0, square.as_ptr().cast());
    glEnableVertexAttribArray(0);
    glViewport(0, 0, size, size);

    let drawing = milliseconds();
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    glFinish();
    let drawn = milliseconds();

    let pixels = size as usize * size as usize;
    let rgba = malloc(pixels * 4);
    let rgb = malloc(pixels * 3);
    if rgba.is_null() || rgb.is_null() {
        fail(c"allocate pixels");
    }
    glReadPixels(0, 0, size, size, GL_RGBA, GL_UNSIGNED_BYTE, rgba.cast());
    if glGetError() != 0 {
        fail(c"glReadPixels");
    }
    // GL's rows run bottom up; the file's run top down.
    let row = size as usize;
    for y in 0..row {
        for x in 0..row {
            let from = rgba.add(((row - 1 - y) * row + x) * 4);
            let to = rgb.add((y * row + x) * 3);
            for channel in 0..3 {
                *to.add(channel) = *from.add(channel);
            }
        }
    }
    let fd = open(output, O_WRONLY_CREAT_TRUNC, 0o644);
    if fd < 0 {
        fail(c"open the output");
    }
    let mut head = [0u8; 32];
    let length = header(size, &mut head);
    write(fd, head.as_ptr().cast(), length);
    write(fd, rgb.cast(), pixels * 3);
    close(fd);
    printf(
        c"%dx%d, %d iterations: setup %d ms, draw %d ms, saved %s\n".as_ptr(),
        size,
        size,
        limit,
        (ready - started) as c_int,
        (drawn - drawing) as c_int,
        output,
    );
    eglTerminate(display);
    0
}
