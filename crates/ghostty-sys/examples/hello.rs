//! Raw-FFI port of `ghostty/example/c-vt-hello`: create a terminal, write
//! styled text into it, and print the screen as plain text.

use core::ffi::CStr;
use core::ptr;
use ghostty_sys::*;

fn main() {
    // SAFETY: every out-pointer is a live local; each handle is checked for
    // GHOSTTY_SUCCESS before use and freed once, after its last use; the
    // version string is static; `buf`/`len` are read only after
    // `ghostty_formatter_format_alloc` succeeds and freed with the same
    // (default) allocator.
    unsafe {
        println!(
            "headers {}, library {}",
            GHOSTTY_VT_VERSION.to_str().unwrap(),
            CStr::from_ptr(ghostty_version()).to_str().unwrap()
        );

        let mut terminal: GhosttyTerminal = ptr::null_mut();
        assert_eq!(
            ghostty_terminal_new(ptr::null(), &raw mut terminal, 80, 24),
            GHOSTTY_SUCCESS
        );

        let text = b"Hello, \x1b[1;32mworld\x1b[0m!\r\n";
        ghostty_terminal_vt_write(terminal, text.as_ptr(), text.len());

        let mut formatter: GhosttyFormatter = ptr::null_mut();
        assert_eq!(
            ghostty_formatter_terminal_new(ptr::null(), &raw mut formatter, terminal),
            GHOSTTY_SUCCESS
        );

        let mut buf: *mut u8 = ptr::null_mut();
        let mut len = 0usize;
        assert_eq!(
            ghostty_formatter_format_alloc(formatter, ptr::null(), &raw mut buf, &raw mut len),
            GHOSTTY_SUCCESS
        );
        let screen = core::slice::from_raw_parts(buf, len);
        println!("{}", String::from_utf8_lossy(screen));

        ghostty_free(ptr::null(), buf, len);
        ghostty_formatter_free(formatter);
        ghostty_terminal_free(terminal);
    }
}
