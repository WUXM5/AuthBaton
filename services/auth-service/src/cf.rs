//! The Core Foundation glue `pac` and `network_watch` share: an object released on drop, and a
//! string made from Rust text.
use std::ffi::c_void;
use std::ptr::null;

pub(crate) type CFTypeRef = *const c_void;
// kCFStringEncodingUTF8.
pub(crate) const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        external: u8,
    ) -> CFTypeRef;
    fn CFRelease(value: CFTypeRef);
}

/// A Core Foundation object this code created or copied, released on drop.
pub(crate) struct Owned(pub(crate) CFTypeRef);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

pub(crate) fn string(text: &str) -> Owned {
    Owned(unsafe { CFStringCreateWithBytes(null(), text.as_ptr(), text.len() as isize, UTF8, 0) })
}
