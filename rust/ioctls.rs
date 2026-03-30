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

//! Ioctls for wrapfd. Wrap it in a module so we can allow missing docs.
// TODO: Generate the following from the UAPI header.

#![allow(missing_docs)]
#![allow(non_camel_case_types)]
use nix::{ioctl_none, ioctl_readwrite, ioctl_write_ptr};

const WRAPFD_DEV_IOC: u8 = 0xBC;

#[repr(C)]
pub(crate) struct wrapfd_wrap {
    pub fd: u32,   /* [in] file to wrap */
    pub prot: u32, /* [in] protection bits */
    pub reserved: u64,
}

#[repr(C)]
pub(crate) struct wrapfd_get_state {
    pub state: u32, /* [out] wrapfd content state */
    pub pad: u32,
    pub reserved: u64,
}

#[repr(C)]
pub(crate) struct wrapfd_load {
    pub fd: u32, /* [in] file to load */
    pub pad: u32,
    pub file_offs: u64, /* [in] file offset */
    pub buf_offs: u64,  /* [in] buffer offset */
    pub len: u64,       /* [in] number of bytes to load */
    pub reserved: u64,
}

#[repr(C)]
pub(crate) struct wrapfd_rewrap {
    pub prot: u32, /* [in] protection bits */
    pub pad: u32,
    pub reserved: u64,
}

/* ioctls for /dev/wrapfd */
ioctl_write_ptr!(wrapfd_wrap_ioctl, WRAPFD_DEV_IOC, 0, wrapfd_wrap);

/* ioctl for wrapfd */
ioctl_readwrite!(wrapfd_get_state_ioctl, WRAPFD_DEV_IOC, 1, wrapfd_get_state);
ioctl_none!(wrapfd_acquire_ownership_ioctl, WRAPFD_DEV_IOC, 2);
ioctl_none!(wrapfd_release_ownership_ioctl, WRAPFD_DEV_IOC, 3);
ioctl_write_ptr!(wrapfd_load_ioctl, WRAPFD_DEV_IOC, 4, wrapfd_load);
ioctl_write_ptr!(wrapfd_rewrap_ioctl, WRAPFD_DEV_IOC, 5, wrapfd_rewrap);
ioctl_none!(wrapfd_empty_ioctl, WRAPFD_DEV_IOC, 6);
ioctl_none!(wrapfd_allow_guests_ioctl, WRAPFD_DEV_IOC, 7);
ioctl_none!(wrapfd_prohibit_guests_ioctl, WRAPFD_DEV_IOC, 8);
