# Braid-HTTP client module (`client`)

The client side of Braid-HTTP, for native (Tokio/reqwest) and browser (WebAssembly
`fetch`) runtimes.

## Modules

| Module | Responsibility |
|--------|----------------|
| `fetch.rs` | `BraidClient`: builds requests and runs them through the selected network backend; `fetch` and `subscribe` |
| `native_network.rs`, `wasm_network.rs` | `BraidNetwork` implementations over reqwest and the browser's `fetch` |
| `subscription.rs` | `Subscription`: an update stream with optional heartbeat timeout |
| `reliable.rs` | `subscribe_reliable`: a cancellable subscription that resumes from the frontier the application acknowledged |
| `channel.rs` | `ReliableChannel`: one owner for a subscription, its outgoing updates and their durable cursor |
| `journal.rs` | Channel journals: application state, pending sends and cursor committed in one transaction |
| `browser.rs` | Browser capabilities and an IndexedDB channel journal |
| `credentials.rs` | Credentials scoped to one HTTP origin, kept out of journals |
| `payload.rs` | Digest-checked references for large outgoing bodies |
| `retry.rs` | Retry policy, backoff and `Retry-After` handling |
| `runtime.rs` | Task cancellation and timers without native-only APIs |
| `parser.rs`, `headers.rs`, `utils.rs` | Response body parsing and Braid header helpers (`Version`, `Parents`, `Merge-Type`) |
| `multiplex.rs` | Native-only client multiplexing |
| `config.rs` | `ClientConfig` |
| `fuzzer.rs` | Test-only fault scenarios |

## Usage

`BraidClient`, `Subscription` and the request/update types are re-exported at the
crate root.

```rust
use braid_http::{BraidClient, BraidRequest};

let client = BraidClient::new()?;
let mut subscription = client
    .subscribe("https://example.com/resource", BraidRequest::new().subscribe())
    .await?;
while let Some(update) = subscription.next().await {
    let update = update?;
    // apply the update
}
```

For delivery that must survive reconnects, use `subscribe_reliable` and call
`acknowledge` only after the update has been applied and stored.
