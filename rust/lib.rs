// Copyright 2026, The Android Open Source Project
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Wrappers for wrapfd driver.

use errno::{set_errno, Errno};
use nix::fcntl::{open, OFlag};
use nix::sys::stat::Mode;
use std::os::fd::FromRawFd;
use std::os::unix::io::{AsRawFd, BorrowedFd, IntoRawFd, OwnedFd, RawFd};
use std::ptr;
use wrapfd_bindings::{
    WrapfdState as CWrapfdState, WrapfdState_WRAPFD_STATE_EMPTY, WrapfdState_WRAPFD_STATE_RDONLY,
    WrapfdState_WRAPFD_STATE_RDWR,
};

mod ioctls;

bitflags::bitflags! {
    /// Represents Wrapfd state.
    pub struct WrapfdState : CWrapfdState {
        /// Wrapfd is empty.
        const EMPTY  = WrapfdState_WRAPFD_STATE_EMPTY;
        /// Wrapfd is read-only.
        const RDONLY = WrapfdState_WRAPFD_STATE_RDONLY;
        /// Wrapfd is read-write.
        const RDWR   = WrapfdState_WRAPFD_STATE_RDWR;
    }
}

/// Represents API on /dev/wrapfd.
pub struct WrapfdDriver {
    dev_fd: OwnedFd,
}
impl WrapfdDriver {
    /// Opens the driver device node.
    pub fn new() -> nix::Result<WrapfdDriver> {
        open("/dev/wrapfd", OFlag::O_RDONLY, Mode::empty()).map(|fd| WrapfdDriver {
            // SAFETY: open() returns a raw fd that is owned by the OwnedFd.
            dev_fd: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }
    /// Wraps a buffer represented by a file descriptor.
    ///
    /// # Arguments
    /// - `fd`: The fd to wrap
    /// - `prot`: Protection flags. Either `PROT_NONE` or bitwise-or of some or all
    ///   of `PROT_READ`, `PROT_WRITE`, and `PROT_EXEC`.
    pub fn wrap(&self, fd: OwnedFd, prot: u64) -> nix::Result<OwnedFd> {
        let wrap = ioctls::wrapfd_wrap { fd: fd.as_raw_fd() as i64, prot, reserved: 0 };
        // SAFETY: The wrapfd_wrap_ioctl is a generated ioctl.
        let raw_fd = unsafe { ioctls::wrapfd_wrap_ioctl(self.dev_fd.as_raw_fd(), &wrap) }?;
        // SAFETY: raw_fd is a new, valid file descriptor returned by the kernel
        // from a successful ioctl call, and we are taking ownership of it.
        Ok(unsafe { OwnedFd::from_raw_fd(raw_fd) })
    }
    /// Gets the state of a wrapfd.
    ///
    /// # Arguments
    /// - `fd`: The fd to get the state of.
    pub fn get_state(&self, fd: BorrowedFd) -> nix::Result<WrapfdState> {
        let mut get_state =
            ioctls::wrapfd_get_state { fd: fd.as_raw_fd() as i64, state: 0, reserved: 0 };
        // SAFETY: The wrapfd_get_state_ioctl is a generated ioctl. get_state is a valid pointer.
        unsafe { ioctls::wrapfd_get_state_ioctl(self.dev_fd.as_raw_fd(), &mut get_state)? };
        Ok(WrapfdState::from_bits_retain(get_state.state))
    }
}

/// Get buffer ownership.
///
/// Use [WrapfdOwnershipGuard] for an RAII guard.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
pub fn get(wrapfd: BorrowedFd) -> nix::Result<()> {
    // SAFETY: The wrapfd_get_ioctl is a generated ioctl.
    unsafe { ioctls::wrapfd_get_ioctl(wrapfd.as_raw_fd())? };
    Ok(())
}

/// Release buffer ownership.
///
/// Use [WrapfdOwnershipGuard] for an RAII guard.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
pub fn put(wrapfd: BorrowedFd) -> nix::Result<()> {
    // SAFETY: The wrapfd_put_ioctl is a generated ioctl.
    unsafe { ioctls::wrapfd_put_ioctl(wrapfd.as_raw_fd())? };
    Ok(())
}

/// A RAII guard that holds ownership of a wrapfd.
///
/// When the guard is dropped, the wrapfd is put. The user can also call
/// `put()` to release the ownership early to get the result of the put
/// operation. If you rely on the `drop` to put the wrapfd, the result from
/// the `put()` operation is ignored.
pub struct WrapfdOwnershipGuard<'a> {
    fd: Option<BorrowedFd<'a>>,
}

impl<'a> WrapfdOwnershipGuard<'a> {
    /// Creates the guard by getting ownership of the wrapfd.
    pub fn new(fd: BorrowedFd<'a>) -> nix::Result<Self> {
        get(fd)?;
        Ok(Self { fd: Some(fd) })
    }

    /// Releases ownership of the wrapfd.
    pub fn put(&mut self) -> nix::Result<()> {
        if let Some(fd) = self.fd.take() {
            put(fd)
        } else {
            Ok(())
        }
    }
}

impl<'a> Drop for WrapfdOwnershipGuard<'a> {
    /// Releases ownership of the wrapfd, suppressing any errors.
    fn drop(&mut self) {
        if let Err(e) = self.put() {
            log::error!("Failed to put wrapfd ownership: {:?}", e);
        }
    }
}

/// Loads a segment of a file into the buffer at the given offset.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
pub fn load(
    wrapfd: BorrowedFd,
    file: BorrowedFd,
    file_offset: u64,
    buf_offset: u64,
    len: u64,
) -> nix::Result<()> {
    let load = ioctls::wrapfd_load {
        fd: file.as_raw_fd() as i64,
        file_offs: file_offset,
        buf_offs: buf_offset,
        len,
        reserved: 0,
    };
    // SAFETY: The wrapfd_load_ioctl is a generated ioctl.
    unsafe { ioctls::wrapfd_load_ioctl(wrapfd.as_raw_fd(), &load)? };
    Ok(())
}

/// Move the buffer into a new wrap.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
pub fn rewrap(wrapfd: OwnedFd, prot: u64) -> nix::Result<OwnedFd> {
    let rewrap = ioctls::wrapfd_rewrap { prot, reserved: 0 };
    // SAFETY: The wrapfd_rewrap_ioctl is a generated ioctl. `rewrap` is a valid
    // pointer.
    let raw_fd = unsafe { ioctls::wrapfd_rewrap_ioctl(wrapfd.as_raw_fd(), &rewrap) }?;
    // SAFETY: raw_fd is a new, valid file descriptor returned by the kernel
    // from a successful ioctl call, and we are taking ownership of it.
    Ok(unsafe { OwnedFd::from_raw_fd(raw_fd) })
}

/// Free the wrapped buffer.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
pub fn empty(wrapfd: OwnedFd) -> nix::Result<()> {
    // SAFETY: The wrapfd_empty_ioctl is a generated ioctl. The OwnedFd is
    // consumed, ensuring the fd (the wrap) is closed after this operation.
    unsafe { ioctls::wrapfd_empty_ioctl(wrapfd.as_raw_fd())? };
    Ok(())
}

/// Allow non-owner processes to map the buffer.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
pub fn allow_guests(wrapfd: BorrowedFd) -> nix::Result<()> {
    // SAFETY: The wrapfd_allow_guests_ioctl is a generated ioctl.
    unsafe { ioctls::wrapfd_allow_guests_ioctl(wrapfd.as_raw_fd())? };
    Ok(())
}

/// Disallow non-owner processes from mapping the buffer.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
pub fn prohibit_guests(wrapfd: BorrowedFd) -> nix::Result<()> {
    // SAFETY: The wrapfd_prohibit_guests_ioctl is a generated ioctl.
    unsafe { ioctls::wrapfd_prohibit_guests_ioctl(wrapfd.as_raw_fd())? };
    Ok(())
}

fn handle_nix_result<T>(res: nix::Result<T>, success: impl FnOnce(T) -> i32) -> i32 {
    match res {
        Ok(v) => success(v),
        Err(e) => {
            set_errno(Errno(e as i32));
            -1
        }
    }
}

/// Create an instance of a WrapfdDriver and opens the /dev/wrapfd node.
#[no_mangle]
pub extern "C" fn wrapfd_driver_new() -> *mut WrapfdDriver {
    match WrapfdDriver::new() {
        Ok(driver) => Box::into_raw(Box::new(driver)),
        Err(_e) => ptr::null_mut(),
    }
}

/// Destroys an instance of a WrapfdDriver.
///
/// # Safety
/// The caller ensures that `driver` is from [wrapfd_driver_new].
///
/// # Arguments
/// - `driver`: A pointer to a WrapfdDriver instance.
#[no_mangle]
pub unsafe extern "C" fn wrapfd_driver_destroy(driver: *mut WrapfdDriver) {
    if !driver.is_null() {
        // SAFETY: Reconstruct the box to let it drop and close the dev_fd.
        unsafe { drop(Box::from_raw(driver)) };
    }
}

/// Wraps a buffer represented by a file descriptor.
///
/// # Safety
/// The caller ensures that `driver` is from [wrapfd_driver_new].
///
/// The caller donates the ownership of `fd` to this function.
///
/// # Arguments
/// - `driver`: A pointer to a WrapfdDriver instance.
/// - `fd`: The fd to wrap. The FD is consumed by this function.
/// - `prot`: Protection flags. Either `PROT_NONE` or bitwise-or of some or all
///   of `PROT_READ`, `PROT_WRITE`, and `PROT_EXEC`.
#[no_mangle]
pub unsafe extern "C" fn wrapfd_driver_wrap(
    driver: *mut WrapfdDriver,
    fd: RawFd,
    prot: u64,
) -> i32 {
    if driver.is_null() {
        set_errno(Errno(libc::EINVAL));
        return -1;
    }

    // SAFETY: Caller provides a valid pointer to a WrapfdDriver and we know it is not NULL.
    let driver = unsafe { &*driver };
    // SAFETY: Caller gives us an fd; we take ownership as required by the wrap() method.
    let owned_input_fd = unsafe { OwnedFd::from_raw_fd(fd) };

    handle_nix_result(driver.wrap(owned_input_fd, prot), |new_fd| new_fd.into_raw_fd())
}

/// Gets the state of a wrapfd.
///
/// # Safety
/// The caller ensures that `driver` is from [wrapfd_driver_new].
///
/// The caller ensures that `wrapfd` is a valid file descriptor from [wrapfd_driver_wrap]
/// throughout the call.
///
/// The caller ensures that `state_out` is a valid pointer to a u64.
///
/// # Arguments
/// - `driver`: The WrapfdDriver instance.
/// - `fd`: The fd to get the state of.
/// - `state_out`: A pointer that is used to store the wrapfd state.
#[no_mangle]
pub unsafe extern "C" fn wrapfd_driver_get_state(
    driver: *mut WrapfdDriver,
    wrapfd: RawFd,
    state_out: *mut u64,
) -> i32 {
    if driver.is_null() || state_out.is_null() {
        set_errno(Errno(libc::EINVAL));
        return -1;
    }

    // SAFETY: Caller provides a valid pointer to a WrapfdDriver, and we know it is not NULL.
    let driver = unsafe { &*driver };
    // SAFETY:  Caller provides a valid wrapfd and it remains valid while the fd is borrowed.
    let borrowed_fd = unsafe { BorrowedFd::borrow_raw(wrapfd) };

    handle_nix_result(driver.get_state(borrowed_fd), |flags| {
        // SAFETY: Caller provides a valid pointer to store the output and we know it is not
        // NULL.
        unsafe { *state_out = flags.bits() };
        0
    })
}

/// Get buffer ownership.
///
/// # Safety
/// The caller ensures that `wrapfd` is a valid file descriptor from [wrapfd_driver_wrap]
/// throughout the call.
///
/// # Arguments
/// - `wrapfd`: An fd from [wrapfd_driver_wrap].
#[no_mangle]
pub unsafe extern "C" fn wrapfd_get(wrapfd: RawFd) -> i32 {
    // SAFETY: Caller provides a valid fd that remains valid while the fd is borrowed.
    let borrowed_fd = unsafe { BorrowedFd::borrow_raw(wrapfd) };
    handle_nix_result(get(borrowed_fd), |_| 0)
}

/// Release buffer ownership.
///
/// # Safety
/// The caller ensures that `wrapfd` is a valid file descriptor from [wrapfd_driver_wrap]
/// throughout the call.
///
/// # Arguments
/// - `wrapfd`: An fd from [wrapfd_driver_get_state].
#[no_mangle]
pub unsafe extern "C" fn wrapfd_put(wrapfd: RawFd) -> i32 {
    // SAFETY: Caller provides a valid fd that remains valid while the fd is borrowed.
    let borrowed_fd = unsafe { BorrowedFd::borrow_raw(wrapfd) };
    handle_nix_result(put(borrowed_fd), |_| 0)
}

/// Loads a segment of a file into the buffer at the given offset.
///
/// # Safety
/// The caller ensures that `wrapfd` is a valid file descriptor from [wrapfd_driver_wrap]
/// throughout the call.
///
/// The caller ensures that `file` is a valid file descriptor that remains valid throughout
/// the call.
///
/// # Arguments
/// - `wrapfd`: An fd from [wrapfd_driver_wrap].
/// - `file`: An fd that we're loading data from.
/// - `file_offset`: Offset into the file being loaded.
/// - `buf_offset`: Offset into the buffer we're loading into.
/// - `len`: Length of the data.
#[no_mangle]
pub unsafe extern "C" fn wrapfd_load(
    wrapfd: RawFd,
    file: RawFd,
    file_offset: u64,
    buf_offset: u64,
    len: u64,
) -> i32 {
    // SAFETY: Caller provides a valid fd that remains valid while the fd is borrowed.
    let b_wrapfd = unsafe { BorrowedFd::borrow_raw(wrapfd) };
    // SAFETY: Caller provides a valid fd that remains valid while the fd is borrowed.
    let b_file = unsafe { BorrowedFd::borrow_raw(file) };
    handle_nix_result(load(b_wrapfd, b_file, file_offset, buf_offset, len), |_| 0)
}

/// Move the buffer into a new wrap.
///
/// # Safety
/// The caller ensures that `wrapfd` is a valid file descriptor from [wrapfd_driver_wrap]
/// throughout the call. The caller donates the ownership of `wrapfd` to this function.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
#[no_mangle]
pub unsafe extern "C" fn wrapfd_rewrap(wrapfd: RawFd, prot: u64) -> i32 {
    // SAFETY: Caller gives us an fd; we take ownership as required by the wrap() method.
    let owned_fd = unsafe { OwnedFd::from_raw_fd(wrapfd) };
    handle_nix_result(rewrap(owned_fd, prot), |new_fd| new_fd.into_raw_fd())
}

/// Free the wrapped buffer.
/// # Safety
/// The caller ensures that `wrapfd` is a valid file descriptor from [wrapfd_driver_wrap]
/// throughout the call. The caller donates the ownership of `wrapfd` to this function.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
#[no_mangle]
pub unsafe extern "C" fn wrapfd_empty(wrapfd: RawFd) -> i32 {
    // SAFETY: Caller gives us an fd; we take ownership as required by the wrap() method.
    let owned_fd = unsafe { OwnedFd::from_raw_fd(wrapfd) };
    handle_nix_result(empty(owned_fd), |_| 0)
}

/// Allow non-owner processes to map the buffer.
///
/// # Safety
/// The caller ensures that `wrapfd` is a valid file descriptor from [wrapfd_driver_wrap]
/// throughout the call.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
#[no_mangle]
pub unsafe extern "C" fn wrapfd_allow_guests(wrapfd: RawFd) -> i32 {
    // SAFETY:  Caller provides a valid wrapfd and it remains valid while the fd is borrowed.
    let borrowed_fd = unsafe { BorrowedFd::borrow_raw(wrapfd) };
    handle_nix_result(allow_guests(borrowed_fd), |_| 0)
}

/// Disallow non-owner processes from mapping the buffer.
///
/// # Safety
/// The caller ensures that `wrapfd` is a valid file descriptor from [wrapfd_driver_wrap]
/// throughout the call.
///
/// # Arguments
/// - `wrapfd`: An fd from [WrapfdDriver::wrap].
#[no_mangle]
pub unsafe extern "C" fn wrapfd_prohibit_guests(wrapfd: RawFd) -> i32 {
    // SAFETY:  Caller provides a valid wrapfd and it remains valid while the fd is borrowed.
    let borrowed_fd = unsafe { BorrowedFd::borrow_raw(wrapfd) };
    handle_nix_result(prohibit_guests(borrowed_fd), |_| 0)
}
