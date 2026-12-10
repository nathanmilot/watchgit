//! POSIX terminal raw mode, WakePipe, signals, and clipboard helpers.
//! Zero external crate dependencies.

#[cfg(not(unix))]
compile_error!("watchgit requires a Unix-like OS (Linux or macOS) for POSIX terminal control.");

use std::io::{self, Write};
use std::os::raw::{c_int, c_ulong, c_void};
#[cfg(not(test))]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Once;

pub const TCSADRAIN: c_int = 1;

#[cfg(target_os = "macos")]
pub type TcflagT = u64;
#[cfg(not(target_os = "macos"))]
pub type TcflagT = u32;

#[cfg(target_os = "macos")]
pub type NfdsT = std::os::raw::c_uint;
#[cfg(not(target_os = "macos"))]
pub type NfdsT = c_ulong;

#[cfg(target_os = "macos")]
pub const ICANON: TcflagT = 0x0000_0100;
#[cfg(not(target_os = "macos"))]
pub const ICANON: TcflagT = 0o000002;

#[cfg(target_os = "macos")]
pub const ECHO: TcflagT = 0x0000_0008;
#[cfg(not(target_os = "macos"))]
pub const ECHO: TcflagT = 0o000010;

#[cfg(target_os = "macos")]
pub const ISIG: TcflagT = 0x0000_0080;
#[cfg(not(target_os = "macos"))]
pub const ISIG: TcflagT = 0o000001;

#[cfg(target_os = "macos")]
pub const IEXTEN: TcflagT = 0x0000_0400;
#[cfg(not(target_os = "macos"))]
pub const IEXTEN: TcflagT = 0o100000;

#[cfg(target_os = "macos")]
pub const IXON: TcflagT = 0x0000_0200;
#[cfg(not(target_os = "macos"))]
pub const IXON: TcflagT = 0o002000;

#[cfg(target_os = "macos")]
pub const ICRNL: TcflagT = 0x0000_0100;
#[cfg(not(target_os = "macos"))]
pub const ICRNL: TcflagT = 0o000400;

#[cfg(target_os = "macos")]
pub const VMIN: usize = 16;
#[cfg(not(target_os = "macos"))]
pub const VMIN: usize = 6;

#[cfg(target_os = "macos")]
pub const VTIME: usize = 17;
#[cfg(not(target_os = "macos"))]
pub const VTIME: usize = 5;

#[cfg(target_os = "macos")]
pub const NCCS: usize = 20;
#[cfg(not(target_os = "macos"))]
pub const NCCS: usize = 32;

#[cfg(target_os = "macos")]
pub const TIOCGWINSZ: c_ulong = 0x4008_7468;
#[cfg(not(target_os = "macos"))]
pub const TIOCGWINSZ: c_ulong = 0x5413;

pub const POLLIN: i16 = 0x0001;
pub const F_SETFD: c_int = 2;
pub const FD_CLOEXEC: c_int = 1;
pub const F_GETFL: c_int = 3;
pub const F_SETFL: c_int = 4;

#[cfg(target_os = "macos")]
pub const O_NONBLOCK: c_int = 0x0004;
#[cfg(not(target_os = "macos"))]
pub const O_NONBLOCK: c_int = 0o4000;

#[cfg(target_env = "musl")]
type IoctlRequest = c_int;
#[cfg(not(target_env = "musl"))]
type IoctlRequest = c_ulong;

pub const SIGINT: c_int = 2;
pub const SIGTERM: c_int = 15;
pub const SIGWINCH: c_int = 28;

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Termios {
    pub c_iflag: u64,
    pub c_oflag: u64,
    pub c_cflag: u64,
    pub c_lflag: u64,
    pub c_cc: [u8; NCCS],
    pub c_ispeed: u64,
    pub c_ospeed: u64,
}

#[cfg(not(target_os = "macos"))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Termios {
    pub c_iflag: u32,
    pub c_oflag: u32,
    pub c_cflag: u32,
    pub c_lflag: u32,
    pub c_line: u8,
    pub c_cc: [u8; NCCS],
    pub c_ispeed: u32,
    pub c_ospeed: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Winsize {
    pub ws_row: u16,
    pub ws_col: u16,
    pub ws_xpixel: u16,
    pub ws_ypixel: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PollFd {
    pub fd: c_int,
    pub events: i16,
    pub revents: i16,
}

extern "C" {
    pub fn tcgetattr(fd: c_int, termios_p: *mut Termios) -> c_int;
    pub fn tcsetattr(fd: c_int, optional_actions: c_int, termios_p: *const Termios) -> c_int;
    pub fn ioctl(fd: c_int, request: IoctlRequest, ...) -> c_int;
    pub fn poll(fds: *mut PollFd, nfds: NfdsT, timeout: c_int) -> c_int;
    pub fn pipe(pipefd: *mut c_int) -> c_int;
    pub fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    pub fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    pub fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    pub fn close(fd: c_int) -> c_int;
    pub fn signal(signum: c_int, handler: extern "C" fn(c_int)) -> extern "C" fn(c_int);
    pub fn isatty(fd: c_int) -> c_int;
}

pub static SIGWINCH_TRIGGERED: AtomicBool = AtomicBool::new(false);
pub static SIGINT_TRIGGERED: AtomicBool = AtomicBool::new(false);
static GLOBAL_WAKE_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_signal(sig: c_int) {
    if sig == SIGWINCH {
        SIGWINCH_TRIGGERED.store(true, Ordering::SeqCst);
    } else if sig == SIGINT || sig == SIGTERM {
        SIGINT_TRIGGERED.store(true, Ordering::SeqCst);
    }
    let wfd = GLOBAL_WAKE_WRITE_FD.load(Ordering::SeqCst);
    if wfd >= 0 {
        let b = 1u8;
        unsafe {
            write(wfd, &b as *const u8 as *const c_void, 1);
        }
    }
}

pub fn setup_signals(wake_w: c_int) {
    GLOBAL_WAKE_WRITE_FD.store(wake_w, Ordering::SeqCst);
    unsafe {
        signal(SIGWINCH, handle_signal);
        signal(SIGINT, handle_signal);
        signal(SIGTERM, handle_signal);
    }
}

pub fn make_pipe() -> io::Result<(c_int, c_int)> {
    let mut fds = [0i32; 2];
    if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        let fl_r = fcntl(fds[0], F_GETFL);
        fcntl(fds[0], F_SETFL, fl_r | O_NONBLOCK);
        fcntl(fds[0], F_SETFD, FD_CLOEXEC);
        let fl_w = fcntl(fds[1], F_GETFL);
        fcntl(fds[1], F_SETFL, fl_w | O_NONBLOCK);
        fcntl(fds[1], F_SETFD, FD_CLOEXEC);
    }
    Ok((fds[0], fds[1]))
}

pub struct WakePipe {
    read_fd: c_int,
    write_fd: c_int,
}

impl WakePipe {
    pub fn new() -> io::Result<Self> {
        let (r, w) = make_pipe()?;
        Ok(Self {
            read_fd: r,
            write_fd: w,
        })
    }

    pub fn read_fd(&self) -> c_int {
        self.read_fd
    }

    pub fn write_fd(&self) -> c_int {
        self.write_fd
    }
}

impl Drop for WakePipe {
    fn drop(&mut self) {
        let _ = GLOBAL_WAKE_WRITE_FD.compare_exchange(
            self.write_fd,
            -1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        close_fd(self.read_fd);
        close_fd(self.write_fd);
    }
}

pub fn close_fd(fd: c_int) {
    if fd >= 0 {
        unsafe {
            close(fd);
        }
    }
}

pub fn drain_fd(fd: c_int) {
    let mut buf = [0u8; 256];
    loop {
        let n = unsafe { read(fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
        if n <= 0 {
            break;
        }
    }
}

pub fn trigger_wake(wfd: c_int) {
    if wfd >= 0 {
        let b = 1u8;
        unsafe {
            write(wfd, &b as *const u8 as *const c_void, 1);
        }
    }
}

static GLOBAL_ORIGINAL_TERMIOS: std::sync::Mutex<Option<Termios>> = std::sync::Mutex::new(None);
static IS_RAW_ACTIVE: AtomicBool = AtomicBool::new(false);
static PANIC_HOOK_ONCE: Once = Once::new();

const ENTER_SEQ: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[?1004h\x1b[2J";
const LEAVE_SEQ: &[u8] = b"\x1b[?1004l\x1b[?1000l\x1b[?1006l\x1b[?25h\x1b[?1049l\x1b[0m";

fn restore_terminal_on_panic() {
    if IS_RAW_ACTIVE.swap(false, Ordering::SeqCst) {
        let mut stdout = io::stdout();
        let _ = stdout.write_all(LEAVE_SEQ);
        let _ = stdout.flush();
        if let Some(orig) = GLOBAL_ORIGINAL_TERMIOS.lock().ok().and_then(|g| *g) {
            unsafe {
                tcsetattr(0, TCSADRAIN, &orig);
            }
        }
    }
}

pub fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal_on_panic();
            prev(info);
        }));
    });
}

pub struct TerminalRawGuard {
    original_termios: Termios,
    restored: bool,
}

impl TerminalRawGuard {
    pub fn enter() -> io::Result<Self> {
        install_panic_hook();
        let mut original = std::mem::MaybeUninit::<Termios>::uninit();
        if unsafe { tcgetattr(0, original.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let original_termios = unsafe { original.assume_init() };

        let mut raw = original_termios;
        raw.c_lflag &= !(ECHO | ICANON | ISIG | IEXTEN);
        raw.c_iflag &= !(IXON | ICRNL);
        raw.c_cc[VMIN] = 0;
        raw.c_cc[VTIME] = 0;

        if unsafe { tcsetattr(0, TCSADRAIN, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }

        let mut stdout = io::stdout();
        let _ = stdout.write_all(ENTER_SEQ);
        let _ = stdout.flush();

        if let Ok(mut guard) = GLOBAL_ORIGINAL_TERMIOS.lock() {
            *guard = Some(original_termios);
        }
        IS_RAW_ACTIVE.store(true, Ordering::SeqCst);

        Ok(Self {
            original_termios,
            restored: false,
        })
    }

    pub fn restore(&mut self) {
        if !self.restored {
            self.restored = true;
            IS_RAW_ACTIVE.store(false, Ordering::SeqCst);
            let mut stdout = io::stdout();
            let _ = stdout.write_all(LEAVE_SEQ);
            let _ = stdout.flush();
            unsafe {
                tcsetattr(0, TCSADRAIN, &self.original_termios);
            }
        }
    }
}

impl Drop for TerminalRawGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

pub fn suspend_terminal() {
    #[cfg(not(test))]
    if IS_RAW_ACTIVE.swap(false, Ordering::SeqCst) {
        let mut stdout = io::stdout();
        let _ = stdout.write_all(LEAVE_SEQ);
        let _ = stdout.flush();
        if let Some(orig) = GLOBAL_ORIGINAL_TERMIOS.lock().ok().and_then(|g| *g) {
            unsafe {
                tcsetattr(0, TCSADRAIN, &orig);
            }
        }
    }
}

pub fn resume_terminal() {
    #[cfg(not(test))]
    if !IS_RAW_ACTIVE.swap(true, Ordering::SeqCst) {
        if let Some(orig) = GLOBAL_ORIGINAL_TERMIOS.lock().ok().and_then(|g| *g) {
            let mut raw = orig;
            raw.c_lflag &= !(ECHO | ICANON | ISIG | IEXTEN);
            raw.c_iflag &= !(IXON | ICRNL);
            raw.c_cc[VMIN] = 0;
            raw.c_cc[VTIME] = 0;
            unsafe {
                tcsetattr(0, TCSADRAIN, &raw);
            }
            let mut stdout = io::stdout();
            let _ = stdout.write_all(ENTER_SEQ);
            let _ = stdout.flush();
        }
    }
}

fn get_term_size(fixed_cols: Option<usize>, fixed_rows: Option<usize>) -> (usize, usize) {
    if let (Some(c), Some(r)) = (fixed_cols, fixed_rows) {
        return (c.max(24), r.max(8));
    }

    let mut ws = Winsize::default();
    let mut detected_cols = 0usize;
    let mut detected_rows = 0usize;

    for &fd in &[1i32, 0, 2] {
        if unsafe { ioctl(fd, TIOCGWINSZ as IoctlRequest, &mut ws) } == 0
            && ws.ws_col > 0
            && ws.ws_row > 0
        {
            detected_cols = ws.ws_col as usize;
            detected_rows = ws.ws_row as usize;
            break;
        }
    }

    if detected_cols == 0 || detected_rows == 0 {
        if let Ok(cols_str) = std::env::var("COLUMNS") {
            if let Ok(c) = cols_str.parse::<usize>() {
                detected_cols = c;
            }
        }
        if let Ok(rows_str) = std::env::var("LINES") {
            if let Ok(r) = rows_str.parse::<usize>() {
                detected_rows = r;
            }
        }
    }

    if detected_cols == 0 {
        detected_cols = 80;
    }
    if detected_rows == 0 {
        detected_rows = 24;
    }

    (
        fixed_cols.unwrap_or(detected_cols).max(24),
        fixed_rows.unwrap_or(detected_rows).max(8),
    )
}

pub fn get_terminal_size() -> (usize, usize) {
    get_term_size(None, None)
}

#[cfg(not(test))]
pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut res = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        res.push(TABLE[(b0 >> 2) as usize] as char);
        res.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            res.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            res.push('=');
        }
        if chunk.len() > 2 {
            res.push(TABLE[(b2 & 0x3F) as usize] as char);
        } else {
            res.push('=');
        }
    }
    res
}

pub fn copy_to_clipboard(text: &str) {
    #[cfg(test)]
    {
        let _ = text;
    }
    #[cfg(not(test))]
    {
        if text.is_empty() {
            return;
        }
        // 1. OSC 52 direct terminal clipboard (works in Alacritty + SSH)
        if unsafe { isatty(1) } != 0 {
            let b64 = base64_encode(text.as_bytes());
            let mut stdout = io::stdout();
            let _ = write!(stdout, "\x1b]52;c;{}\x07", b64);
            let _ = stdout.flush();
        }
        // 2. Tmux buffer + OSC 52 passthrough
        if std::env::var_os("TMUX").is_some() {
            let _ = Command::new("tmux")
                .args(["set-buffer", "-w", "--", text])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        // 3. macOS pbcopy
        #[cfg(target_os = "macos")]
        if let Ok(mut child) = Command::new("pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
            return;
        }
        // 4. Wayland wl-copy
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            if let Ok(mut child) = Command::new("wl-copy")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
                return;
            }
        }
        // 5. X11 xclip / xsel fallback
        if std::env::var_os("DISPLAY").is_some() {
            if let Ok(mut child) = Command::new("xclip")
                .args(["-selection", "clipboard"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
                return;
            }
            if let Ok(mut child) = Command::new("xsel")
                .args(["--clipboard", "--input"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
        }
    }
}
