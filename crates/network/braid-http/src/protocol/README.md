# Braid-HTTP protocol module (`protocol`)

The wire format: converts `Update`, `Version` and `Patch` values to and from
Braid-HTTP bytes. It has no networking of its own.

| Module | Responsibility |
|--------|----------------|
| `headers.rs`, `parser.rs` | Parsing `Version`, `Parents`, `Content-Range` and related headers (Structured Field Values) |
| `formatter.rs` | Formatting headers and subscription updates, including the bare-CRLF heartbeat |
| `text.rs` | Text patches: ranges count Unicode scalar values and every patch addresses the same base |
| `multiplex.rs` | Framing for the Braid Multiplexing Protocol v1.0 |
| `constants.rs` | Header names, status codes (209 subscription update, 293 merge conflict) and patch MIME types |

The subscription stream parser accepts LF and CRLF, single range patches,
`Patches:` counts and MIME patch counts, and rejects conflicting lengths or
counts and incomplete frames. Braid has no MIME boundaries between updates.
