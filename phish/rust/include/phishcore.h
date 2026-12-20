#ifndef PHISHCORE_H
#define PHISHCORE_H

#include <stddef.h>
#include <stdint.h>

/* Owned byte buffer returned across the FFI boundary. Free with rh_free(). */
typedef struct {
    uint8_t *ptr;
    size_t len;
    size_t cap;
} RhBuf;

void rh_free(uint8_t *ptr, size_t len, size_t cap);

/*
 * Rewrite phishlet hosts in a response/request body.
 * pairs: "from\tto\n" records, already ordered longest-from first.
 * Returns a new buffer (copy of body when pairs is empty).
 */
RhBuf rh_patch_urls(const uint8_t *body, size_t body_len,
                    const uint8_t *pairs, size_t pairs_len);

/*
 * Inject <script ...>...</script> before every </body> tag, copying the nonce
 * of the first <script nonce="..."> tag when present. Literal insertion (no
 * $-expansion). Returns a copy of body when both script and src_url are empty.
 */
RhBuf rh_inject_js(const uint8_t *body, size_t body_len,
                   const uint8_t *script, size_t script_len,
                   const uint8_t *src_url, size_t src_url_len);

#endif
