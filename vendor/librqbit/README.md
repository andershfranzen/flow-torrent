# librqbit

A fully featured, easy to use torrent downloading library used as a backbone of [rqbit](https://github.com/ikatson/rqbit).

## Basic example
See [examples on GitHub](https://github.com/ikatson/rqbit/tree/main/crates/librqbit/examples).

## Documentation
[librqbit at docs.rs](https://docs.rs/librqbit/latest/librqbit/)

## Flow patch

Flow vendors the [librqbit 9.1.0 crate](https://crates.io/crates/librqbit/9.1.0)
from [rqbit revision 4309d38](https://github.com/ikatson/rqbit/tree/4309d38769ef93f6ee4f01a1ab147009a197fa8f/crates/librqbit)
under the [Apache License 2.0](LICENSE). The published Cargo manifest is
unchanged. The optional web UI and registry metadata are omitted.

- `piece_tracker.rs`, `chunk_tracker.rs` and `file_info.rs` search the queue
  lazily, preserve file priorities and check overdue pieces against one clock
  reading per scan.
- `file_ops.rs` and `torrent_state/live/mod.rs` find the first file for a
  block or piece by binary search. Writes handle partial progress.
- `peer_connection.rs` batches adjacent block requests and uses Tokio's
  cooperative scheduling budget. `listen.rs` and `stream_connect.rs` enable
  TCP_NODELAY. The µTP fallback starts on TCP failure or after 300 ms.
- `torrent_state/live/mod.rs` wakes idle requesters when a peer announces
  pieces and adapts the outstanding request count to the peer's advertised
  capacity and delivery rate. Flow configures a ceiling of 1,024 blocks.
- `torrent_state/live/mod.rs` advertises the listening port on direct
  outgoing public connections, filters peer exchange addresses before sending
  and ignores dropped peer addresses. Peer snapshots include connection
  direction, seeder status, choke state and pending requests.
- On a choke, `peer_connection.rs` discards queued requests from the old
  request epoch. The live peer releases its reservations and clears its request
  window. `piece_tracker.rs` and `chunk_tracker.rs` preserve written blocks
  across a change of owner and requeue the whole piece if verification fails.
- `session.rs`, `session_stats/mod.rs` and `torrent_state/mod.rs` count
  inbound handshakes and support a cancellable, per-transfer tracker for
  resolved public torrents. The subscription follows pause and resume and
  leaves the original metadata unchanged.

Before updating the patch, run `make test` and `make download-test` from the
Flow root. See the [verification guide](../../docs/guide.md#verification)
for the simulated peer workloads.
