#include "CMosaicCrypto.h"

#include <openssl/evp.h>
#include <openssl/pem.h>
#include <openssl/pkcs12.h>
#include <openssl/x509.h>
#include <string.h>

static char *bio_to_string(BIO *bio) {
    char *data = NULL;
    long n = BIO_get_mem_data(bio, &data);
    char *out = OPENSSL_malloc((size_t)n + 1);
    if (out) {
        memcpy(out, data, (size_t)n);
        out[n] = 0;
    }
    return out;
}

int mosaic_make_certificate(char **cert_pem, char **key_pem) {
    int rc = -1;
    EVP_PKEY *key = EVP_RSA_gen(2048);
    X509 *cert = X509_new();
    BIO *cbio = BIO_new(BIO_s_mem()), *kbio = BIO_new(BIO_s_mem());
    if (!key || !cert || !cbio || !kbio) goto out;

    X509_set_version(cert, 2); // v3
    ASN1_INTEGER_set(X509_get_serialNumber(cert), 0);
    X509_gmtime_adj(X509_getm_notBefore(cert), 0);
    X509_gmtime_adj(X509_getm_notAfter(cert), 60L * 60 * 24 * 365 * 20);
    X509_set_pubkey(cert, key);
    X509_NAME *name = X509_get_subject_name(cert);
    X509_NAME_add_entry_by_txt(name, "CN", MBSTRING_ASC, (const unsigned char *)"NVIDIA GameStream Client", -1, -1, 0);
    X509_set_issuer_name(cert, name);
    if (!X509_sign(cert, key, EVP_sha256())) goto out;
    if (!PEM_write_bio_X509(cbio, cert) || !PEM_write_bio_PrivateKey(kbio, key, NULL, NULL, 0, NULL, NULL)) goto out;

    *cert_pem = bio_to_string(cbio);
    *key_pem = bio_to_string(kbio);
    rc = (*cert_pem && *key_pem) ? 0 : -1;
out:
    BIO_free(cbio);
    BIO_free(kbio);
    X509_free(cert);
    EVP_PKEY_free(key);
    return rc;
}

int mosaic_make_p12(const char *cert_pem, const char *key_pem, const char *password,
                    unsigned char **der, int *der_length) {
    int rc = -1;
    BIO *cbio = BIO_new_mem_buf(cert_pem, -1), *kbio = BIO_new_mem_buf(key_pem, -1);
    X509 *cert = cbio ? PEM_read_bio_X509(cbio, NULL, NULL, NULL) : NULL;
    EVP_PKEY *key = kbio ? PEM_read_bio_PrivateKey(kbio, NULL, NULL, NULL) : NULL;
    PKCS12 *p12 = NULL;
    if (!cert || !key) goto out;

    // mac_iter -1: no MAC here, then a SHA-1 MAC below (OpenSSL 3 defaults to AES/PBKDF2 + SHA-256,
    // which older Security.framework versions refuse).
    p12 = PKCS12_create(password, "Mosaic", key, cert, NULL,
                        NID_pbe_WithSHA1And3_Key_TripleDES_CBC, NID_pbe_WithSHA1And3_Key_TripleDES_CBC,
                        2048, -1, 0);
    if (!p12 || !PKCS12_set_mac(p12, password, -1, NULL, 0, 2048, EVP_sha1())) goto out;
    *der = NULL;
    *der_length = i2d_PKCS12(p12, der);
    rc = *der_length > 0 ? 0 : -1;
out:
    PKCS12_free(p12);
    EVP_PKEY_free(key);
    X509_free(cert);
    BIO_free(cbio);
    BIO_free(kbio);
    return rc;
}

void mosaic_free(void *p) { OPENSSL_free(p); }
