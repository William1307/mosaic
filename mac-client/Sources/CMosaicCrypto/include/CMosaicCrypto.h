#ifndef CMOSAIC_CRYPTO_H
#define CMOSAIC_CRYPTO_H

// The client identity Moonlight pairing needs (ADR-0006): a self-signed RSA certificate, and the
// same identity as PKCS#12 so URLSession can present it (SecPKCS12Import). OpenSSL 3.

// New RSA-2048 key and self-signed X.509 certificate, as PEM strings. Free both with mosaic_free.
// Returns 0 on success.
int mosaic_make_certificate(char **cert_pem, char **key_pem);

// PKCS#12 (DER) of cert + key, encrypted with `password` (3DES, SHA-1 MAC: what Apple imports).
// Free *der with mosaic_free. Returns 0 on success.
int mosaic_make_p12(const char *cert_pem, const char *key_pem, const char *password,
                    unsigned char **der, int *der_length);

void mosaic_free(void *p);

#endif
