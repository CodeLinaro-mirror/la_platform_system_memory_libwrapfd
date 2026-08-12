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

use dmabufheap::{BufferAllocator, SyncType_kSyncReadWrite};
use googletest::prelude::*;
use libc::{
    EACCES, EBUSY, EINVAL, ENOENT, F_GETFD, FD_CLOEXEC, MAP_FAILED, MAP_SHARED, PROT_READ,
    PROT_WRITE, c_void,
};
use memmap2::{Mmap, MmapMut};
use nix::errno::Errno;
use std::fs::{File, read_to_string};
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::ptr;
use std::slice;
use tempfile::tempfile;
use wrapfd::*;

extern crate page_size;

struct WrapfdTestMetadata {
    driver: WrapfdDriver,
    buf_fd: OwnedFd,
    content_buf: Vec<u8>,
    content_file: File,
    page_sz: usize,
    buf_sz: usize,
}

impl WrapfdTestMetadata {
    const FILE_SZ_PAGES: usize = 100;

    fn new() -> std::result::Result<Self, Errno> {
        let page_sz = page_size::get();
        let buf_sz = Self::FILE_SZ_PAGES * page_sz;

        let allocator = BufferAllocator::new();
        let buf_fd =
            allocator.alloc_system(true, buf_sz).map_err(|e| nix::errno::Errno::from_raw(e.0))?;

        let mut content_buf: Vec<u8> = Vec::with_capacity(buf_sz);
        for _ in 0..buf_sz {
            content_buf.push(rand::random_range(32..127))
        }

        let io_err_to_errno = |e: std::io::Error| {
            e.raw_os_error().map(nix::errno::Errno::from_raw).unwrap_or(nix::errno::Errno::EINVAL)
        };

        let mut content_file = tempfile().map_err(io_err_to_errno)?;
        content_file.write_all(&content_buf).map_err(io_err_to_errno)?;

        let driver = WrapfdDriver::new()?;
        Ok(Self { driver, buf_fd, page_sz, buf_sz, content_buf, content_file })
    }
}

struct WrapfdTestFixture {
    metadata: Option<WrapfdTestMetadata>,
}

impl StaticFixture for WrapfdTestFixture {
    fn set_up_once() -> Result<Self> {
        if !Path::new("/dev/wrapfd").exists() {
            return Ok(Self { metadata: None });
        }

        // libwrapfd will report ENOTSUP if the kernel is using the old wrapfd UAPI, in which case
        // the current structures are incompatible, so skip the tests.
        match WrapfdTestMetadata::new() {
            Ok(metadata) => Ok(Self { metadata: Some(metadata) }),
            Err(Errno::ENOTSUP) => Ok(Self { metadata: None }),
            Err(e) => Err(e.into()),
        }
    }
}

fn get_metadata_ref(fixture: &WrapfdTestFixture) -> Option<&WrapfdTestMetadata> {
    match fixture.metadata.as_ref() {
        Some(metadata) => Some(metadata),
        None => {
            // There's no GTEST_SKIP() equivalent at the moment as there is for C++, so just log
            // that we're skipping the test.
            succeed!("Skipping test: the kernel on this device does not have wrapfd support");
            None
        }
    }
}

fn wrapfd_matches_buf(wrapfd: &OwnedFd, content_buf: &[u8]) -> Result<bool> {
    // SAFETY: Caller ensures that wrapfd remains valid throughout this call.
    let rd_only_map = unsafe { Mmap::map(wrapfd) }?;
    Ok(&rd_only_map[..] == content_buf)
}

#[gtest]
fn test_wrap(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let driver = &metadata.driver;
    let buf_fd = metadata.buf_fd.as_fd();
    // Ensure that making an executable wrap does not succeed.
    assert_that!(driver.wrap(buf_fd, libc::PROT_EXEC), err(eq(&Errno::from_raw(EINVAL))));

    // Ensure get_state() doesn't work on an fd that isn't a wrapfd.
    assert_that!(get_state(buf_fd), err(eq(&Errno::from_raw(libc::ENOTTY))));

    let wrapfd = driver.wrap(buf_fd, PROT_READ);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // Ensure size matches the underlying buffer size.
    let wrapfd_file = File::from(wrapfd);
    assert_eq!(wrapfd_file.metadata()?.len(), metadata.buf_sz as u64);
    assert_that!(get_state(wrapfd_file.as_fd()), ok(eq(&WrapfdState::RDONLY)));

    Ok(())
}

#[gtest]
fn test_get_state_ffi(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    let mut state: u32 = 0;
    // SAFETY: wrapfd is a valid fd that we just obtained.
    assert_eq!(unsafe { wrapfd_get_state(wrapfd.as_raw_fd(), &mut state as *mut u32) }, 0);
    assert_eq!(state, WrapfdState::RDWR.bits());
    // SAFETY: wrapfd is a valid fd that we just obtained.
    assert_eq!(unsafe { wrapfd_get_state(wrapfd.as_raw_fd(), ptr::null_mut()) }, -EINVAL);

    Ok(())
}

#[gtest]
fn test_load(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;

    assert_that!(
        load(wrapfd.as_fd(), metadata.content_file.as_fd(), 0, 0, metadata.buf_sz as u64),
        ok(eq(()))
    );
    let content_buf = &metadata.content_buf;
    assert_that!(wrapfd_matches_buf(&wrapfd, content_buf), ok(is_true()));

    // SAFETY: wrapfd is owned by this function.
    let mut rdwr_map = unsafe { MmapMut::map_mut(&wrapfd) }?;
    rdwr_map[0] += 1;
    assert_that!(wrapfd_matches_buf(&wrapfd, content_buf), ok(is_false()));
    rdwr_map[0] -= 1;
    assert_that!(wrapfd_matches_buf(&wrapfd, content_buf), ok(is_true()));

    Ok(())
}

#[gtest]
fn test_wrap_rdonly(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // SAFETY: wrapfd is owned by this function.
    let rdonly_map = unsafe { Mmap::map(&wrapfd) }?;

    // Attempt to map as writable.
    assert_eq!(rdonly_map.make_mut().err().and_then(|e| { e.raw_os_error() }), Some(EACCES));

    Ok(())
}

#[gtest]
fn test_wrap_rdwr(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // SAFETY: wrapfd is owned by this function.
    assert_that!(unsafe { MmapMut::map_mut(&wrapfd) }, ok(anything()));

    Ok(())
}

#[gtest]
fn test_remap_file_pages(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    // We'll be managing the mappings ourselves, so we won't rely on Mmap and friends.
    // SAFETY: buf_fd is valid at this point.
    let ptr: *mut c_void = unsafe {
        libc::mmap(
            ptr::null_mut(),
            metadata.buf_sz,
            PROT_READ | PROT_WRITE,
            MAP_SHARED,
            metadata.buf_fd.as_raw_fd(),
            0,
        )
    };
    assert_ne!(ptr, MAP_FAILED);

    // remap_file_pages() should succeed on the buffer.
    assert_eq!(
        // SAFETY: ptr is a new valid pointer we just obtained.
        unsafe { libc::syscall(libc::SYS_remap_file_pages, ptr, metadata.page_sz, 0, 1, 0) },
        0
    );
    // SAFETY: ptr is a valid at this point.
    assert_eq!(unsafe { libc::munmap(ptr, metadata.buf_sz) }, 0);

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // remap_file_pages() is not expected to work, so it's okay to rely on MmapMut here.
    // SAFETY: wrapfd is a new valid fd we just obtained.
    let mut rdrw_map = unsafe { MmapMut::map_mut(&wrapfd) }?;
    assert_eq!(
        // SAFETY: ptr is a new valid pointer we just obtained.
        unsafe {
            libc::syscall(
                libc::SYS_remap_file_pages,
                rdrw_map.as_mut_ptr(),
                metadata.page_sz,
                0,
                1,
                0,
            )
        },
        -1
    );
    assert_eq!(Errno::last_raw(), EINVAL);

    Ok(())
}

#[gtest]
fn test_wrap_remap(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;

    assert_that!(
        load(wrapfd.as_fd(), metadata.content_file.as_fd(), 0, 0, metadata.buf_sz as u64),
        ok(eq(()))
    );

    // Use mmap() directly, since we'll be manipulating the mapping ourselves with mremap().
    // SAFETY: wrapfd is a valid new valid fd we just obtained.
    let ptr: *mut c_void = unsafe {
        libc::mmap(ptr::null_mut(), metadata.buf_sz, PROT_READ, MAP_SHARED, wrapfd.as_raw_fd(), 0)
    };
    assert_ne!(ptr, MAP_FAILED);

    let content_buf = &metadata.content_buf;
    let compare_buf_to_content_buf = |buf_ptr, buf_sz| -> bool {
        // SAFETY: caller ensures that buf_ptr is valid and at least  of size buf_sz.
        let buf_slice = unsafe { slice::from_raw_parts(buf_ptr as *const u8, buf_sz) };
        buf_slice == &content_buf[..buf_sz]
    };

    assert!(compare_buf_to_content_buf(ptr, metadata.buf_sz));

    // libc::[mremap|MREMAP_MAYREMOVE] are only available for target_os = linux, not Android,
    // so bypass this by defining MREMAP_MAYMOVE locally and using syscall().
    const MREMAP_MAYMOVE: libc::c_int = 1;
    // SAFETY: ptr is valid.
    let new_ptr: *mut c_void = unsafe {
        libc::syscall(libc::SYS_mremap, ptr, metadata.buf_sz, metadata.buf_sz, MREMAP_MAYMOVE)
    } as *mut c_void;
    assert_ne!(new_ptr, MAP_FAILED);
    assert!(compare_buf_to_content_buf(new_ptr, metadata.buf_sz));

    // SAFETY: new_ptr is valid.
    let new_ptr: *mut c_void = unsafe {
        libc::syscall(
            libc::SYS_mremap,
            new_ptr,
            metadata.buf_sz,
            metadata.buf_sz / 2,
            MREMAP_MAYMOVE,
        )
    } as *mut c_void;
    assert_ne!(new_ptr, MAP_FAILED);
    assert!(compare_buf_to_content_buf(new_ptr, metadata.buf_sz / 2));

    // SAFETY: new_ptr is valid.
    assert_eq!(unsafe { libc::munmap(new_ptr, metadata.buf_sz / 2) }, 0);

    Ok(())
}

#[gtest]
fn test_wrap_fork(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;

    assert_that!(
        load(wrapfd.as_fd(), metadata.content_file.as_fd(), 0, 0, metadata.buf_sz as u64),
        ok(eq(()))
    );
    let content_buf = &metadata.content_buf;
    assert_that!(wrapfd_matches_buf(&wrapfd, content_buf), ok(is_true()));

    // Use mmap before fork. Otherwise, the child will not be able to map the fd since it is not
    // the owner.
    // SAFETY: wrapfd is a valid fd.
    let rdonly_map = unsafe { Mmap::map(&wrapfd) }?;

    // SAFETY: fork does not take any input arguments.
    let pid: libc::pid_t = unsafe { libc::fork() };
    if pid == 0 {
        // Use exit to not invoke test teardown logic; the parent should do that.
        if &rdonly_map[..] != content_buf {
            // SAFETY: The argument to _exit() is just an integer.
            unsafe { libc::_exit(1) };
        }
        // SAFETY: The argument to _exit() is just an integer.
        unsafe { libc::_exit(0) };
    } else {
        let mut status: i32 = -1;
        // SAFETY: The reference to status remains valid throughout this call.
        assert_ne!(unsafe { libc::wait(&mut status as *mut i32) }, -1);
        assert!(libc::WIFEXITED(status));
        assert_eq!(libc::WEXITSTATUS(status), 0);
    }

    Ok(())
}

#[gtest]
fn test_wrap_dup(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;

    assert_that!(
        load(wrapfd.as_fd(), metadata.content_file.as_fd(), 0, 0, metadata.buf_sz as u64),
        ok(eq(()))
    );
    let content_buf = &metadata.content_buf;

    let wrapfd_dup = wrapfd.try_clone()?;
    assert_that!(wrapfd_matches_buf(&wrapfd, content_buf), ok(is_true()));
    assert_that!(wrapfd_matches_buf(&wrapfd_dup, content_buf), ok(is_true()));

    Ok(())
}

#[gtest]
fn test_owner_ffi(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // SAFETY: wrapfd is a valid fd we just obtained.
    let rdonly_map = unsafe { Mmap::map(&wrapfd) }?;

    // We want to test the acquire/release_ownership C FFI here, so don't use ownership guards.
    // Cannot acquire ownership of a mapped wrapfd.
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_acquire_ownership(wrapfd.as_raw_fd()) }, -EINVAL);

    drop(rdonly_map);
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_acquire_ownership(wrapfd.as_raw_fd()) }, 0);

    // SAFETY: wrapfd is still valid.
    let rdonly_map = unsafe { Mmap::map(&wrapfd) }?;
    // Cannot release ownership of an fd that is mapped.
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_release_ownership(wrapfd.as_raw_fd()) }, -EINVAL);

    drop(rdonly_map);
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_release_ownership(wrapfd.as_raw_fd()) }, 0);

    Ok(())
}

#[gtest]
fn test_owner(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // SAFETY: wrapfd is a valid fd we just obtained.
    let rdonly_map = unsafe { Mmap::map(&wrapfd) }?;

    // We want to test the acquire/release_ownership API, so don't use ownership guards.
    assert_that!(acquire_ownership(wrapfd.as_fd()), err(eq(Errno::from_raw(EINVAL))));

    drop(rdonly_map);
    assert_that!(acquire_ownership(wrapfd.as_fd()), ok(eq(())));

    // SAFETY: wrapfd is still valid.
    let rdonly_map = unsafe { Mmap::map(&wrapfd) }?;
    // Cannot release ownership of an fd that is mapped.
    assert_that!(release_ownership(wrapfd.as_fd()), err(eq(Errno::from_raw(EINVAL))));

    drop(rdonly_map);
    assert_that!(release_ownership(wrapfd.as_fd()), ok(eq(())));

    Ok(())
}

#[gtest]
fn test_rewrap(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // Can't rewrap an unowned buffer.
    assert_that!(rewrap(wrapfd.as_fd(), PROT_WRITE), err(eq(&Errno::from_raw(EBUSY))));

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;
    assert_that!(
        load(wrapfd.as_fd(), metadata.content_file.as_fd(), 0, 0, metadata.buf_sz as u64),
        ok(eq(()))
    );
    let content_buf = &metadata.content_buf;
    assert_that!(wrapfd_matches_buf(&wrapfd, content_buf), ok(is_true()));

    // SAFETY: wrapfd is still valid.
    let rdonly_map = unsafe { Mmap::map(&wrapfd) }?;

    // Can't rewrap a mapped buffer.
    assert_that!(rewrap(wrapfd.as_fd(), PROT_WRITE), err(eq(&Errno::from_raw(EINVAL))));

    drop(rdonly_map);
    let wrapfd2 = rewrap(wrapfd.as_fd(), PROT_WRITE);
    assert_that!(wrapfd2, ok(anything()));
    let wrapfd2 = wrapfd2.unwrap();

    assert_that!(get_state(wrapfd.as_fd()), ok(eq(&WrapfdState::EMPTY)));
    assert_that!(get_state(wrapfd2.as_fd()), ok(eq(&WrapfdState::RDWR)));

    // Ensure rewrapped content still matches.
    assert_that!(wrapfd_matches_buf(&wrapfd2, content_buf), ok(is_true()));

    let _guard2 = WrapfdOwnershipGuard::new(wrapfd2.as_fd())?;

    let wrapfd3 = rewrap(wrapfd2.as_fd(), PROT_READ);
    assert_that!(wrapfd3, ok(anything()));
    let wrapfd3 = wrapfd3.unwrap();

    assert_that!(get_state(wrapfd2.as_fd()), ok(eq(&WrapfdState::EMPTY)));
    assert_that!(get_state(wrapfd3.as_fd()), ok(eq(&WrapfdState::RDONLY)));

    assert_eq!(
        // SAFETY: wrapfd3 is still a valid fd.
        unsafe { MmapMut::map_mut(&wrapfd3).err().and_then(|e| { e.raw_os_error() }) },
        Some(EACCES)
    );

    assert_that!(wrapfd_matches_buf(&wrapfd3, content_buf), ok(is_true()));

    // Mapping original wrapfd should fail since it's empty.
    assert_eq!(
        // SAFETY: wrapfd is still a valid fd.
        unsafe { MmapMut::map_mut(&wrapfd).err().and_then(|e| { e.raw_os_error() }) },
        Some(ENOENT)
    );

    Ok(())
}

#[gtest]
fn test_empty_ffi(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // SAFETY: wrapfd is valid.
    // Can't empty an unowned wrapfd.
    assert_eq!(unsafe { wrapfd_empty(wrapfd.as_raw_fd()) }, -EBUSY);

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;

    // SAFETY: wrapfd is still valid.
    let rdwr_map = unsafe { MmapMut::map_mut(&wrapfd) }?;
    // Can't empty a mapped wrapfd.
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_empty(wrapfd.as_raw_fd()) }, -EINVAL);
    drop(rdwr_map);

    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_empty(wrapfd.as_raw_fd()) }, 0);
    assert_that!(get_state(wrapfd.as_fd()), ok(eq(&WrapfdState::EMPTY)));

    assert_eq!(
        // SAFETY: wrapfd is still valid.
        unsafe { MmapMut::map_mut(&wrapfd).err().and_then(|e| { e.raw_os_error() }) },
        Some(ENOENT)
    );

    Ok(())
}

#[gtest]
fn test_empty(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // Can't empty an unowned wrapfd.
    assert_that!(wrapfd::empty(wrapfd.as_fd()), err(eq(Errno::from_raw(EBUSY))));

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;

    // SAFETY: wrapfd is still valid.
    let rdwr_map = unsafe { MmapMut::map_mut(&wrapfd) }?;
    // Can't empty a mapped wrapfd.
    assert_that!(wrapfd::empty(wrapfd.as_fd()), err(eq(Errno::from_raw(EINVAL))));
    drop(rdwr_map);

    assert_that!(wrapfd::empty(wrapfd.as_fd()), ok(eq(())));
    assert_that!(get_state(wrapfd.as_fd()), ok(eq(&WrapfdState::EMPTY)));

    assert_eq!(
        // SAFETY: wrapfd is still valid.
        unsafe { MmapMut::map_mut(&wrapfd).err().and_then(|e| { e.raw_os_error() }) },
        Some(ENOENT)
    );

    Ok(())
}

#[gtest]
fn test_close_on_exec(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let get_close_on_exec = |fd: BorrowedFd| -> Result<bool> {
        // SAFETY: Caller ensures fd is valid.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), F_GETFD) };
        if flags < 0 {
            return Err(Errno::last().into());
        }
        Ok((flags & FD_CLOEXEC) == FD_CLOEXEC)
    };

    let set_close_on_exec = |fd: BorrowedFd, set: bool| -> Result<i32> {
        // SAFETY: caller ensures fd is valid and remains valid throughout this call.
        let mut flags = unsafe { libc::fcntl(fd.as_raw_fd(), F_GETFD) };
        if flags < 0 {
            return Err(Errno::last().into());
        }

        if set {
            flags |= FD_CLOEXEC;
        } else {
            flags &= !FD_CLOEXEC;
        }

        // SAFETY: caller ensures fd is valid and remains valid throughout this call.
        let ret = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, flags) };
        if ret < 0 {
            return Err(Errno::last().into());
        }
        Ok(0)
    };

    let buf_fd = metadata.buf_fd.as_fd();
    let mut __test_close_on_exec = |close_on_exec: bool| -> Result<()> {
        let wrapfd = metadata.driver.wrap(buf_fd, PROT_READ | PROT_WRITE);
        assert_that!(wrapfd, ok(anything()));
        let wrapfd = wrapfd.unwrap();
        assert_that!(get_close_on_exec(wrapfd.as_fd()), ok(eq(&close_on_exec)));

        let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;
        let wrapfd2 = rewrap(wrapfd.as_fd(), PROT_WRITE);
        assert_that!(wrapfd2, ok(anything()));
        let wrapfd2 = wrapfd2.unwrap();
        assert_that!(get_close_on_exec(wrapfd2.as_fd()), ok(eq(&close_on_exec)));
        Ok(())
    };

    let close_on_exec = get_close_on_exec(buf_fd)?;
    // Ensure that the close_on_exec value is inherited when the buffer is wrapped and rewrapped.
    assert_that!(__test_close_on_exec(close_on_exec), ok(anything()));

    // Toggle the value of O_CLOEXEC and perform the same test. The expectation is that the new
    // value should be inherited.
    assert_that!(set_close_on_exec(buf_fd, !close_on_exec), ok(eq(&0)));
    assert_that!(__test_close_on_exec(!close_on_exec), ok(anything()));

    // Reset to original value.
    assert_that!(set_close_on_exec(buf_fd, close_on_exec), ok(eq(&0)));

    Ok(())
}

#[gtest]
fn test_guests_ffi(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // Can't allow guests for an unowned buffer.
    // SAFETY: wrapfd is a valid fd that we just obtained.
    assert_eq!(unsafe { wrapfd_allow_guests(wrapfd.as_raw_fd()) }, -EBUSY);

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;

    // SAFETY: wrapfd is still valid.
    let rdwr_map = unsafe { MmapMut::map_mut(&wrapfd) }?;

    // Can't allow guests when buffer is currently mapped.
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_allow_guests(wrapfd.as_raw_fd()) }, -EINVAL);

    drop(rdwr_map);
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_allow_guests(wrapfd.as_raw_fd()) }, 0);
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_prohibit_guests(wrapfd.as_raw_fd()) }, 0);
    // SAFETY: wrapfd is still valid.
    assert_eq!(unsafe { wrapfd_allow_guests(wrapfd.as_raw_fd()) }, 0);

    Ok(())
}

#[gtest]
fn test_guests(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    // Can't allow guests for an unowned buffer.
    assert_that!(allow_guests(wrapfd.as_fd()), err(eq(Errno::from_raw(EBUSY))));

    let _guard = WrapfdOwnershipGuard::new(wrapfd.as_fd())?;

    // SAFETY: wrapfd is still valid.
    let rdwr_map = unsafe { MmapMut::map_mut(&wrapfd) }?;

    // Can't allow guests when buffer is currently mapped.
    assert_that!(allow_guests(wrapfd.as_fd()), err(eq(Errno::from_raw(EINVAL))));
    drop(rdwr_map);
    assert_that!(allow_guests(wrapfd.as_fd()), ok(eq(())));
    assert_that!(prohibit_guests(wrapfd.as_fd()), ok(eq(())));
    assert_that!(allow_guests(wrapfd.as_fd()), ok(eq(())));

    Ok(())
}

#[gtest]
fn test_ioctl(fixture: &&WrapfdTestFixture) -> Result<()> {
    let Some(metadata) = get_metadata_ref(fixture) else {
        return Ok(());
    };

    let wrapfd = metadata.driver.wrap(metadata.buf_fd.as_fd(), PROT_READ | PROT_WRITE);
    assert_that!(wrapfd, ok(anything()));
    let wrapfd = wrapfd.unwrap();

    let allocator = BufferAllocator::new();
    // These callbacks ultimately invoke ioctl() on the fd that they are given, even if they're
    // not dmabuf fds.
    assert_that!(allocator.cpu_sync_start(&wrapfd, SyncType_kSyncReadWrite), ok(anything()));
    assert_that!(allocator.cpu_sync_end(&wrapfd, SyncType_kSyncReadWrite), ok(anything()));

    let dmabuf_name = "test_dmabuf";
    assert_that!(allocator.set_name(&wrapfd, dmabuf_name), ok(anything()));

    let fdinfo_path = format!("/proc/{}/fdinfo/{}", std::process::id(), wrapfd.as_raw_fd());
    let fdinfo_path: PathBuf = fdinfo_path.into();
    let fdinfo_output = read_to_string(fdinfo_path)?;
    assert_that!(fdinfo_output, contains_substring(dmabuf_name));

    Ok(())
}
