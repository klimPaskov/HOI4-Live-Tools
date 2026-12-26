/* the test-bed save load (core/testload.c), offline: the scan on each build named (EXE=0xLOAD), the name rule, the save
 * folder and the save's first bytes. Never touches a running game. */
#include "../core/testload.h"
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
        scan_image im; testload_facts f;
        if (map == MAP_FAILED || !scan_image_open_file(&im, map, (size_t)st.st_size)) { printf("FAIL image %s\n", argv[a]); fails++; continue; }
        int ok = testload_scan(&im, &f);
        printf("%s %s\n", ok && f.load == want ? "ok  " : "FAIL", f.evidence);
        if (!ok || f.load != want) fails++;
        if (!strcmp(im.uuid, "159A46AC-9085-3693-BBFF-51198B03538C"))
            check("9926 save description and player tag", f.ctrl_slot == 0x398 && f.tag_off == 0x468 && f.tag_alt_off == 0x46c &&
                  f.desc_size == 0xb8 && f.desc_ctor == 0x10229f5b0 && f.desc_dtor == 0x10229fa00);
        else
            check("controller slot 0x398, player tag +0x4d8/+0x4dc", f.ctrl_slot == 0x398 && f.tag_off == 0x4d8 && f.tag_alt_off == 0x4dc);
        check("destructor after constructor", f.desc_dtor > f.desc_ctor && f.desc_dtor - f.desc_ctor < 0x1000);
        scan_image_free(&im);
        munmap(map, (size_t)st.st_size);
    }
    /* the name rule */
    check("a bed save name", !testload_name_check("bed_t3_ger.hoi4"));
    check("22 bytes", !testload_name_check("abcdefghijklmnop.hoi4") && strlen("abcdefghijklmnopq.hoi4") == 22 && !testload_name_check("abcdefghijklmnopq.hoi4"));
    check("23 bytes refused", testload_name_check("abcdefghijklmnopqr.hoi4") != NULL);
    check("a folder refused", testload_name_check("../x.hoi4") != NULL && testload_name_check("a/b.hoi4") != NULL);
    check("a dot first refused", testload_name_check(".x.hoi4") != NULL);
    check("another extension refused", testload_name_check("save.zip") != NULL && testload_name_check("savehoi4") != NULL);
    check("a space refused", testload_name_check("a b.hoi4") != NULL);
    check("empty refused", testload_name_check("") != NULL && testload_name_check(NULL) != NULL);
    /* the save folder */
    char d[1024];
    char *a1[] = {"hoi4", "-userdir=/tmp/run/userdata", "--continuelastsave", NULL};
    check("-userdir", testload_save_dir(3, a1, "/Users/x", d, sizeof d) && !strcmp(d, "/tmp/run/userdata/save games"));
    char *a2[] = {"hoi4", "-userdir=/tmp/run/userdata/", NULL};
    check("-userdir with a slash", testload_save_dir(2, a2, "/Users/x", d, sizeof d) && !strcmp(d, "/tmp/run/userdata/save games"));
    char *a3[] = {"hoi4", NULL};
    check("the default folder", testload_save_dir(1, a3, "/Users/x", d, sizeof d) && !strcmp(d, "/Users/x/Documents/Paradox Interactive/Hearts of Iron IV/save games"));
    check("no home, no -userdir", !testload_save_dir(1, a3, NULL, d, sizeof d));
    char *a4[] = {"hoi4", "-userdir=", NULL};
    check("an empty -userdir is not one", testload_save_dir(2, a4, "/Users/x", d, sizeof d) && strstr(d, "/Users/x/") == d);
    /* the first bytes */
    check("text save", testload_magic_ok((const uint8_t *)"HOI4txt\n", 8));
    check("binary save", testload_magic_ok((const uint8_t *)"HOI4bin", 7));
    check("compressed save", testload_magic_ok((const uint8_t *)"PK\3\4abcd", 8));
    check("another file refused", !testload_magic_ok((const uint8_t *)"#!/bin/s", 8) && !testload_magic_ok((const uint8_t *)"HOI", 3));
    printf(fails ? "TESTLOAD %d FAILED\n" : "TESTLOAD ALL PASS\n", fails);
    return fails != 0;
}
