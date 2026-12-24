// CPU-bound mbedTLS loop: SHA-256 over 4 KiB, AES-128-CBC over 4 KiB, one ECDSA P-256 sign and verify.
// The random source is a fixed xorshift, so every run does the same work and prints the same lines.
#include <stdio.h>
#include <string.h>
#include "mbedtls/aes.h"
#include "mbedtls/ecdsa.h"
#include "mbedtls/ecp.h"
#include "mbedtls/sha256.h"

static uint8_t buf[4096], out[4096];
static uint32_t seed = 0x12345678;
static int rng(void *ctx, unsigned char *p, size_t n) {
    for (size_t i = 0; i < n; i++) { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; p[i] = seed; }
    return 0;
}
void app_main(void) {
    for (int i = 0; i < sizeof buf; i++) buf[i] = i * 7;
    mbedtls_ecdsa_context ec; mbedtls_ecdsa_init(&ec);
    int e = mbedtls_ecdsa_genkey(&ec, MBEDTLS_ECP_DP_SECP256R1, rng, NULL);
    printf("genkey %d\n", e);
    for (unsigned round = 1;; round++) {
        uint8_t h[32], iv[16] = {0}, sig[MBEDTLS_ECDSA_MAX_LEN]; size_t len;
        for (int k = 0; k < 8; k++) { mbedtls_sha256(buf, sizeof buf, h, 0); memcpy(buf, h, 32); }
        mbedtls_aes_context aes; mbedtls_aes_init(&aes);
        mbedtls_aes_setkey_enc(&aes, h, 128);
        for (int k = 0; k < 8; k++) mbedtls_aes_crypt_cbc(&aes, MBEDTLS_AES_ENCRYPT, sizeof buf, iv, buf, out);
        mbedtls_aes_free(&aes);
        memcpy(buf + 64, out, 64);
        int s = mbedtls_ecdsa_write_signature(&ec, MBEDTLS_MD_SHA256, h, 32, sig, sizeof sig, &len, rng, NULL);
        int v = mbedtls_ecdsa_read_signature(&ec, h, 32, sig, len);
        printf("round %u sha %02x%02x%02x%02x sign %d verify %d\n", round, h[0], h[1], h[2], h[3], s, v);
    }
}
