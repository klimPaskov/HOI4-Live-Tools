/* HOI4 Live Tools in-process module: the national focus's readers (bridge c9 slice 2). Pure reads over a reader callback,
 * shared by the module (its own process) and the offline test (a synthetic image): the completed set probed the way the
 * focus's "can start" probes it inline, a focus's key (a libc++ std::string), and the reason text of a refusal. The
 * offsets come from focus_facts (core/cmd2.h), each read from the code that uses it. */
#ifndef HOI4_INPROC_FOCUS_H
#define HOI4_INPROC_FOCUS_H
#include <stddef.h>
#include <stdint.h>
#include "cmd2.h"

typedef int (*focus_reader)(uint64_t addr, void *buf, size_t n);

/* 1: the focus is in the completed set of this focus progress, 0: it is not, -1: unreadable (nothing guessed) */
int focus_done_probe(const focus_facts *ff, focus_reader rd, uint64_t progress, uint64_t focus);
/* the focus's key into out (letters, digits, _ - . only); 1 on success, 0 (out empty) otherwise */
int focus_key_read(const focus_facts *ff, focus_reader rd, uint64_t focus, char *out, size_t n);
/* "KEY: part" from the receipt's why object ({"key":"...","part":"..."}); out empty when there is no key */
void focus_reason_text(const char *why, char *out, size_t n);
#endif
