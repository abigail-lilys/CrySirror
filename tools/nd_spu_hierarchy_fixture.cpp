// SPDX-License-Identifier: MPL-2.0
// Isolated IceAnimation joint-hierarchy handlers (the user supplies the SPU
// job). Text protocol on stdin, one request per line:
//   load ADDR HEX        big-endian bytes into local store
//   base W0 W1 W2 W3     the four buffer slots (the job's E9D0 quad)
//   call PC A0..A7       run a handler with halfword arguments in r3
//   dump ADDR LEN        print LEN bytes as big-endian hex
// After each call the quadwords it loaded and stored outside the job image
// are printed as "loads ..." / "stores ..." lines.
#include <set>
#include <string>
#include <sstream>
#include <iostream>
static std::set<unsigned> nd_loads, nd_stores;
#define ND_SPU_LOAD(a) do { if ((a) >= 0xea80) nd_loads.insert(a); } while (0)
#define ND_SPU_STORE(a) do { if ((a) >= 0xea80) nd_stores.insert(a); } while (0)
// Report the first instruction of a call whose result holds a NaN (the
// SPU has none; a NaN here marks an emulation gap).
static bool nd_nan_seen = false;
#define ND_SPU_FLOAT_OP(x) ((x) == OP_fm || (x) == OP_fa || (x) == OP_fs || (x) == OP_fma || \
    (x) == OP_fnms || (x) == OP_fms || (x) == OP_frest || (x) == OP_frsqest || (x) == OP_fi)
#define ND_SPU_AFTER(o) do { if (!nd_nan_seen && ND_SPU_FLOAT_OP(I[pc / 4][0])) for (int nd_k = 0; nd_k < 4; nd_k++) \
    if (false && ((o).w[nd_k] & 0x7f800000u) == 0x7f800000u && ((o).w[nd_k] & 0x7fffff)) { \
        nd_nan_seen = true; fprintf(stderr, "first NaN at %x op %d\n", pc, I[pc / 4][0]); break; } } while (0)
// ND_DEBUG_PC=hex prints registers 0..63 (preferred-slot floats) when reached.
static int nd_debug_pc = getenv("ND_DEBUG_PC") ? int(strtol(getenv("ND_DEBUG_PC"), nullptr, 16)) : -1;
static int nd_debug_hits = 0;
static bool nd_debug();
#define ND_SPU_INTERCEPT() nd_debug()
#define ND_SPU_EXTENDED_FLOAT
#define ND_INSTRUCTIONS_LIMIT 0xa850
#define ND_START 0x0
#define ND_END 0xa850
#define ND_TILE_MAIN
#include "nd_spu_brightpass_fixture.cpp"

static bool nd_debug() {
    if (pc == nd_debug_pc && nd_debug_hits++ < 3) {
        fprintf(stderr, "pc %x:", pc);
        for (int k = 0; k < 64; k++) fprintf(stderr, " r%d=%08x/%08x/%08x/%08x", k, r[k].w[0], r[k].w[1], r[k].w[2], r[k].w[3]);
        fprintf(stderr, "\n");
    }
    return false;
}

static void put_bytes(U addr, const std::string &hex) {
    for (size_t i = 0; i + 1 < hex.size(); i += 2) {
        U a = addr + U(i / 2), b = U(std::stoul(hex.substr(i, 2), nullptr, 16));
        U &w = mem(a).w[(a & 15) >> 2];
        int sh = 24 - 8 * int(a & 3);
        w = (w & ~(255u << sh)) | (b << sh);
    }
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    init();
    FILE *job = fopen(argv[1], "rb");
    if (!job) return 2;
    unsigned char tmp[4];
    for (U pos = 0x4000; pos < 0xea70; pos += 4) {
        if (fread(tmp, 1, 4, job) != 4) return 2;
        mem(pos).w[(pos & 15) >> 2] = U(tmp[0]) << 24 | U(tmp[1]) << 16 | U(tmp[2]) << 8 | tmp[3];
    }
    fclose(job);
    V base = spl(0);
    std::string line;
    while (std::getline(std::cin, line)) {
        std::istringstream in(line);
        std::string what;
        in >> what;
        if (what == "load") {
            U addr; std::string hex; in >> std::hex >> addr >> hex;
            put_bytes(addr, hex);
        } else if (what == "base") {
            for (int k = 0; k < 4; k++) in >> std::hex >> base.w[k];
        } else if (what == "call") {
            U pc, a[8] = {};
            in >> std::hex >> pc;
            for (int k = 0; k < 8; k++) in >> std::hex >> a[k];
            nd_loads.clear(); nd_stores.clear(); nd_nan_seen = false;
            for (int k = 0; k < 128; k++) r[k] = spl(0);
            r[0] = spl(0x4000 + ND_STOP);
            r[1] = spl(0x3f000);
            r[3] = {{a[0] << 16 | a[1], a[2] << 16 | a[3], a[4] << 16 | a[5], a[6] << 16 | a[7]}};
            r[4] = base;
            run(int(pc));
            printf("loads");
            for (U x : nd_loads) printf(" %x", x);
            printf("\nstores");
            for (U x : nd_stores) printf(" %x", x);
            printf("\n");
        } else if (what == "dump") {
            U addr, len; in >> std::hex >> addr >> len;
            for (U i = 0; i < len; i++) {
                U a = addr + i;
                printf("%02x", (mem(a).w[(a & 15) >> 2] >> (24 - 8 * (a & 3))) & 255);
            }
            printf("\n");
        } else {
            return 3;
        }
        fflush(stdout);
    }
    return 0;
}
