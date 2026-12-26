/* the order readiness check (core/oready.c), offline: the scan on each build named (EXE=0xREADY) and the markup
 * stripping of the game's text. Never touches a running game. */
#include "../core/oready.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/stat.h>

static int fails;
static void check(const char *what, int ok) { if (!ok) { printf("FAIL %s\n", what); fails++; } }

int main(int argc, char **argv) {
    for (int a = 1; a < argc; a++) {
        char *eq = strrchr(argv[a], '=');
        if (!eq) continue;
        *eq = 0;
        uint64_t want = strtoull(eq + 1, NULL, 0);
        int fd = open(argv[a], O_RDONLY); struct stat st;
        if (fd < 0 || fstat(fd, &st)) { printf("FAIL open %s\n", argv[a]); fails++; continue; }
        uint8_t *map = mmap(NULL, (size_t)st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
        close(fd);
        scan_image im; oready_facts f;
        if (map == MAP_FAILED || !scan_image_open_file(&im, map, (size_t)st.st_size)) { printf("FAIL image %s\n", argv[a]); fails++; continue; }
        int ok = oready_scan(&im, &f);
        printf("%s %s\n", ok && f.ready == want ? "ok  " : "FAIL", f.evidence);
        if (!ok || f.ready != want) fails++;
        check("invasion and paradrop checks after the dispatcher", f.invasion > f.ready && f.paradrop > f.invasion && f.paradrop - f.ready < 0x40000);
        printf("     %s\n", f.cap_evidence);
        int bb4c = !strcmp(im.uuid, "159A46AC-9085-3693-BBFF-51198B03538C");
        check("invasion group, country tag and assigned division count", f.caps_ok && f.group_off == 0x38 &&
              f.tag_off == 0x3c && f.assigned_off == (bb4c ? 0x1c4 : 0x1ec));
        if (bb4c) check("inlined country lookup and verified capacity getters", !f.country_of &&
            f.div_cap == 0x101e94200 && f.plan_cap == 0x101e51460 && f.plan_full == 0x101e51870);
        check("plan cap getters are neighbours", f.plan_full > f.plan_cap && f.plan_full - f.plan_cap < 0x1000);
        scan_image_free(&im);
        munmap(map, (size_t)st.st_size);
    }
    char out[256];
    const char in1[] = "\xa7RReserved Convoys: 3/12.\xa7!\nWe have \xa3GFX_naval_dominance_texticon\xa3 40%";
    oready_plain_json(in1, sizeof in1 - 1, out, sizeof out);
    check("colour codes and icons removed, newline escaped", !strcmp(out, "Reserved Convoys: 3/12.\\nWe have  40%"));
    const char in2[] = "\xc2\xa7YA \"quoted\" \\ name\xc2\xa7!";
    oready_plain_json(in2, sizeof in2 - 1, out, sizeof out);
    check("UTF-8 markup removed, quotes escaped", !strcmp(out, "A \\\"quoted\\\" \\\\ name"));
    oready_plain_json("abcdef", 6, out, 5);
    check("bounded", strlen(out) < 5);
    printf(fails ? "OREADY %d FAILED\n" : "OREADY ALL PASS\n", fails);
    return fails != 0;
}
