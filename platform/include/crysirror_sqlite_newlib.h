// SPDX-License-Identifier: MPL-2.0
#pragma once
// SQLite's amalgamation defines these before SQLITE_CUSTOM_INCLUDE.
// Neither console implements fchown. VitaSDK also lacks readlink.
#undef HAVE_FCHOWN
#ifdef __vita__
#undef HAVE_READLINK
#endif

// Private DB pages use memory journals. Neither SDK supplies mmap.
#define SQLITE_OMIT_WAL 1
#define SQLITE_MAX_MMAP_SIZE 0
#define SQLITE_OMIT_LOAD_EXTENSION 1
#define SQLITE_TEMP_STORE 3
