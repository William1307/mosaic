# ADR-0008: Authenticate the side channel with TLS and the Moonlight pairing certificates

- Status: accepted
- Date: 2026-12-10

## Context
- The side channel (TCP 48100, `protocol/PROTOCOL.md`) is plain TCP with no authentication. Anyone on the
  LAN can read every window title and focus or close windows. ADR-0007 says to fix this before shipping.
- The Mac and Vibepollo already trust each other since Moonlight pairing (ADR-0006):
  - The Mac pins Vibepollo's server certificate (`PairedHost.serverCertPem`).
  - Vibepollo stores the Mac's client certificate.
  - The Mac already does client-certificate HTTPS with `ClientIdentity.secIdentity` and a pinned server
    certificate (`Apollo.swift`, `TrustDelegate`).
- What the agent can reach (vendor-explorer on `vendor/vibepollo` 2.18.9, and the ACLs on the dev PC):
  - **Paired clients:** `config\sunshine_state.json` → `root.named_devices[]` with `uuid`, `name`, `cert`
    (PEM), `perm` and `enabled`. Vibepollo saves it right away and atomically on pair, unpair and
    permission changes (`nvhttp.cpp:2486, 8104-8156, 7937`). **Users can read it.**
  - **Server identity:** `credentials\cacert.pem` and `cakey.pem` (`pkey`/`cert`, `config.cpp:110-112`).
    It is both the HTTPS certificate and the one clients pin at pairing (`nvhttp.cpp:3582, 7237`).
    **Only SYSTEM and Administrators can read the key.**
  - **Session client:** commands get `APOLLO_CLIENT_UUID`, the `uuid` of the client that launched
    (`nvhttp.cpp:3081-3090`). `detached` commands get the same environment as `do` (`process.cpp:2503-2520`).
  - **Elevation:** with the app's `elevated: true`, `detached` runs with the console user's
    **elevated linked token**: same session and desktop, no UAC prompt, never SYSTEM
    (`platform/windows/misc.cpp:716-775`). For a non-admin user the token stays limited.
  - **How Vibepollo checks clients:** it compares the whole presented certificate with the stored ones,
    not a fingerprint (`nvhttp.cpp:7254-7318`).

## Decision
1. **TLS 1.3 on port 48100.** The NDJSON messages don't change, only the transport, and nothing is ever
   sent in plaintext. Bump the protocol to v2 so an old peer fails clearly. This protocol change goes
   first and alone (rule 1).
2. **The agent presents Vibepollo's own certificate** (`cacert.pem` and `cakey.pem`), which the Mac
   already pins. No second pairing and no new trust store. Reading the key needs admin rights, so
   **the "Mosaic" app runs with `elevated: true`**: the agent gets the user's elevated token, still in
   the interactive session (rule 5).
3. **The agent requires a client certificate** and accepts only an exact DER match with the `cert` of
   the `named_devices` entry whose `uuid` is `APOLLO_CLIENT_UUID` and that is `enabled`. It re-reads
   `sunshine_state.json` on every connection, so unpairing takes effect at once. Without
   `APOLLO_CLIENT_UUID` (the scheduled task in development), it accepts any enabled paired client.
4. **The Mac** connects with `NWProtocolTLS`, sends `ClientIdentity.secIdentity`, and accepts only a
   server leaf certificate equal to `PairedHost.serverCertPem`, the same check its HTTPS code already
   does.
5. **Dependencies (Rust):** `rustls` with the `ring` provider, so no CMake or NASM on Windows. A small
   custom `ClientCertVerifier` does the exact-DER check, using rustls's own TLS 1.3 signature check.
   PEM is parsed with `rustls-pki-types`. No X.509 parser is needed. The Mac uses only system
   frameworks.
6. **Testing without Windows:**
   - The fake host serves TLS with a test certificate and key from `protocol/` and reads a fixture
     state file, so both sides' tests and the scenarios run over TLS.
   - A `--plain` flag on the fake host and on the client keeps plaintext for loopback debugging only.
     The agent has no such flag.

## Consequences
- Only the Mac that paired with Vibepollo and launched the session can read or change windows. Pairing
  stays a single step, done in Vibepollo's web UI as today.
- **The agent runs elevated.** It can now focus and send input to elevated windows, which M5 needs
  anyway (Windows UI isolation blocks a non-elevated process). But a bug in its network code now runs
  with admin rights: keep the parsing small, the line limit, and TLS before any parsing.
- Mosaic needs an **admin** console user. A standard user would get a limited token and couldn't read
  the key, so the agent logs why and exits.
- `cakey.pem` stays admin-only. Mosaic never copies it and never changes its ACL.
- The agent depends on two Vibepollo file formats (the state file and the credentials paths). The
  version pin (ADR-0007) covers them, and a fixture of the state file catches format changes in CI.
- Vibepollo rewrites the state file atomically, so the agent can read a half-written file at worst
  when a save fails. It reads, and on a parse error refuses that connection.

## Alternatives considered
- **A per-session secret in an environment variable:** no such variable exists, so it needs a patch or
  an upstream change. It also has to reach the Mac some other way.
- **The agent's own self-signed certificate with trust on first use:** a second trust step, and
  the first connection on a hostile LAN is unprotected.
- **Make `cakey.pem` readable by the user (installer ACL or a copy):** any process of that user could
  then impersonate Vibepollo itself. Elevating only the agent keeps the key admin-only.
- **A pre-shared key in both configs:** another secret to install, rotate and leak.
