# Measurement: curl --insecure with --pinnedpubkey

Date: 2026-12-17. Platform: WSL (Linux x86_64). curl 8.18.0, OpenSSL 3.5.5.

Server: `openssl s_server -accept 18443 -cert c.pem -key k.pem -WWW` with a self-signed P-256
certificate. Pin: SHA-256 of the DER public key, base64.

```
curl -sS -k --pinnedpubkey "sha256//<right pin>" https://localhost:18443/index.html
hi
rc=0
curl -sS -k --pinnedpubkey "sha256//AAAA...=" https://localhost:18443/index.html
curl: (90) SSL: public key does not match pinned public key
rc=90
```

Result: `--insecure` skips the CA check only; the pin is still enforced.
