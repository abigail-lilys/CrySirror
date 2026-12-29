// SPDX-License-Identifier: MPL-2.0
#pragma once
#ifdef __vita__
// SQLite's Unix VFS includes this header unconditionally. VitaSDK newlib
// has no ioctl API and the configured SQLite build uses no ioctl operations.
// Deliberately declare none so consumers requiring one fail at build time.
#else
#include_next <sys/ioctl.h>
#endif
