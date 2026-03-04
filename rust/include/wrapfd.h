/*
 * Copyright 2026, The Android Open Source Project
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

#ifndef LIBWRAPFD_WRAPFD_H
#define LIBWRAPFD_WRAPFD_H

#include <stdint.h>

struct WrapfdDriver;

/**
 * wrapfd_driver_new() - Allocates a new WrapfdDriver instance.
 *
 * Return: An opaque pointer to the WrapfdDriver instance or NULL on failure.
 */
struct WrapfdDriver* wrapfd_driver_new();

/**
 * wrapfd_driver_destroy() - Deallocates resources for a WrapfdDriver instance.
 *
 * This does not destroy the wrapfds that has been created with
 * wrapfd_driver_wrap().
 *
 * @driver: An opaque pointer to the WrapfdDrive instance.
 */
void wrapfd_driver_destroy(struct WrapfdDriver* driver);

/**
 * wrapfd_driver_wrap() - Uses a WrapfdDriver instance to wrap an fd.
 * @driver: The opaque pointer to the WrapfdDriver instance.
 * @fd: The fd to wrap.
 * @prot: A bitmask of permissions to apply (e.g. PROT_READ | PROT_WRITE).
 *
 * It is important to note that ownership of @fd is given to this function
 * so the caller must not try to close(@fd) after this call.
 *
 * The fd that is returned wraps @fd, and can be used with the wrapfd functions
 * to control how the underlying file can be mapped.
 *
 * Return: An fd on success or -1 on failure, and errno is set.
 */
int wrapfd_driver_wrap(struct WrapfdDriver* driver, int fd, uint64_t prot);

enum WrapfdState : uint64_t {
    WRAPFD_STATE_EMPTY = 0,
    WRAPFD_STATE_RDONLY = 1,
    WRAPFD_STATE_RDWR = 2,
};

/**
 * wrapfd_driver_get_state() - Query the state of a wrapfd.
 * @driver: The opaque pointer to the WrapfdDriver instance.
 * @wrapfd: The wrapfd to query.
 * @state_out: A pointer to where to store the state of the wrapfd. Values are
 *     one of the WrapfdState enum values.
 *
 * Return: 0 on success or -1 on failure, and errno is set.
 */
int32_t wrapfd_driver_get_state(struct WrapfdDriver* driver, int wrapfd, uint64_t* state_out);

/**
 * wrapfd_get() - Get ownership of buffer.
 * @wrapfd: The wrapfd.
 *
 * Return: 0 on success or -1 on failure, and errno is set.
 */
int32_t wrapfd_get(int wrapfd);

/**
 * wrapfd_put() - Release ownership of buffer.
 * @wrapfd: The wrapfd.
 *
 * Return: 0 on success or -1 on failure, and errno is set.
 */
int32_t wrapfd_put(int wrapfd);

/**
 * wrapfd_load() - Loads a segment of a file into the buffer at the given
 * offset.
 * @wrapfd: The wrapfd.
 * @file: The fd corresponding to the file being loaded.
 * @file_offset: Offset into the file.
 * @buf_offset: Offset into the buffer we're loading into.
 * @len: length of the data.
 *
 * Return: 0 on success or -1 on failure, and errno is set.
 */
int32_t wrapfd_load(int wrapfd, int file, uint64_t file_offset, uint64_t buf_offset,
                    uint64_t len);

/**
 * wrapfd_rewrap() - Move the buffer into a new wrap.
 * @wrapfd: The wrapfd. The contents of this wrapfd are empty after this call.
 *     The wrapfd itself is closed by this call; the caller does not need to
 *     close it.
 * @prot: New prot bitmask.
 *
 * Return: the new wrapfd on success or -1 on failure, and errno is set.
 */
int wrapfd_rewrap(int wrapfd, uint64_t prot);

/**
 * wrapfd_empty() - Empty the wrap and closes the internal buffer.
 * @wrapfd: The wrapfd. The contents of this wrapfd are empty after this call.
 *     This empties the content, but the user is still responsible for
 *     closing the wrapfd itself.
 *
 * Return: 0 on success or -1 on failure, and errno is set.
 */
int32_t wrapfd_empty(int wrapfd);

/**
 * wrapfd_allow_guests() - Allow non-owner processes to map the buffer.
 * @wrapfd: The wrapfd.
 *
 * Return: 0 on success or -1 on failure, and errno is set.
 */
int32_t wrapfd_allow_guests(int wrapfd);

/**
 * wrapfd_prohibit_guests() - Disallow non-owner processes to map the buffer.
 * @wrapfd: The wrapfd.
 *
 * Return: 0 on success or -1 on failure, and errno is set.
 */
int32_t wrapfd_prohibit_guests(int wrapfd);

#endif  // LIBWRAPFD_WRAPFD_H
