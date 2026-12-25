# The format of an export

An export (`.hbexport`) is a folder of a backup, or a whole one, as one encrypted file that needs neither
the server nor its key: only its password. Open it with the agent, on any computer:

```sh
hangar-backup-agent open-export <file> <folder>
```

This page describes version 1 for programs that read it without the agent. The code is in
`crates/hangar-backup-export`.

## In short

What is encrypted is one ZIP. Its bytes are cut into pieces of 64 KiB, each sealed with AES-256-GCM
under a key made from the password with Argon2id. The nonce of a piece holds its number and whether
it is the last (the construction known as STREAM), so a file that was cut, put together anew, or got
something at its end does not open.

## The head, 40 bytes

All numbers are big-endian and without a sign.

| Offset | Bytes | What |
| --- | --- | --- |
| 0 | 8 | `HBEXPORT` in ASCII |
| 8 | 4 | version, 1 |
| 12 | 4 | Argon2id: memory in KiB |
| 16 | 4 | Argon2id: passes |
| 20 | 4 | Argon2id: lanes |
| 24 | 16 | salt, random for each file |

The key has 32 bytes: Argon2id, version 0x13, of the password as UTF-8 exactly as it was typed (no
normalization, no line end) and the salt, without a secret and without associated data. The server
uses 65536 KiB, 3 passes and 4 lanes.

The head is not secret and has not been checked when it is read. A reader has to limit what it asks
for before it starts; the agent takes 19456 to 1048576 KiB, 1 to 16 passes and 1 to 16 lanes, and
refuses everything else as well as another version.

## The pieces

Behind the head follow the pieces and nothing else. Each is the encrypted content with the tag of 16
bytes at its end. Every piece but the last holds exactly 65536 bytes of content, thus 65552 in the
file. The last holds 0 to 65536; an empty ZIP does not exist, but an empty content would be one last
piece of 16 bytes.

The nonce has 12 bytes:

| Offset | Bytes | What |
| --- | --- | --- |
| 0 | 7 | zero |
| 7 | 4 | number of the piece, from 0 |
| 11 | 1 | 1 for the last piece, else 0 |

The nonce may be a plain count because the salt, and with it the key, is new for every file. The
associated data of every piece is the whole head, so a changed one opens nothing. A file has at most
2^32 pieces, 256 TiB.

A reader knows the last piece by the end of the file: it reads one more byte than a piece has. What
does not open as the last one there means damage or a file that was cut. Nothing that was read may
be used before the last piece was genuine: keep it under another name until then, as the agent does.

A first piece that does not open means a wrong password or a damaged beginning; the two cannot be
told apart.

## An example

The password `a good password`, the content `content`, the salt `0123456789abcdef` in ASCII, 19456
KiB, 1 pass, 1 lane. The file, in hex:

```text
48424558504f5254 00000001 00004c00 00000001 00000001
30313233343536373839616263646566
719a0bc931f7361fef52c65aa1ddac906eadcc3babdf84
```

A test of the crate opens exactly this file, so it stays readable.

## What it protects from, and what not

Whoever has the file without the password sees its size and nothing else, neither names nor a
number of files. The file can be attacked for as long as somebody keeps it, so its strength is that
of the password: the server takes at least 10 characters and refuses common ones; a few words by chance
are far better. Nobody can recover a forgotten one. Whoever knows the password can also make a file
that opens with it: an export proves that it is whole, not who made it.
