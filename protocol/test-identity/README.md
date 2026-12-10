# Test identity (ADR-0008)

TLS material for tests and local runs only. These keys are public and nothing real trusts them:
the agent trusts only Vibepollo's own `sunshine_state.json`.

- `host.crt`/`host.key`: the fake host's server certificate (stands in for Vibepollo's `cacert.pem`).
- `client.crt`/`client.key`, `uniqueid`, `hosts.json`: laid out like the Mac's identity folder, so
  `MosaicClient --identity` and `mosaic-fake-client --identity` can use it. `hosts.json` pins `host.crt`.
- `sunshine_state.json`: Vibepollo's paired clients. `client` is uuid `AAAAAAAA-…01`, `other` is
  `BBBBBBBB-…02`, and a disabled entry holds `stranger.crt`.
- `other.*`: a second paired client, rejected when the session belongs to `client`.
