# librqbit

A fully featured, easy to use torrent downloading library used as a backbone of [rqbit](https://github.com/ikatson/rqbit).

## Basic example
See [examples on GitHub](https://github.com/ikatson/rqbit/tree/main/crates/librqbit/examples).

## Documentation
[librqbit at docs.rs](https://docs.rs/librqbit/latest/librqbit/)

## Flow vendoring

Source is the Apache-2.0 [librqbit 9.1.0 crate](https://crates.io/crates/librqbit/9.1.0),
upstream revision 4309d38769ef93f6ee4f01a1ab147009a197fa8f in crates/librqbit.
The published archive has SHA-256
`4e35a06e481e854f69141928d067406397b3ad7a47bfdc095bc31325f44f5d13`.
Flow uses the published Cargo manifest, build script, source, resources and
examples. The optional web UI is omitted.

## Flow interrupted download patch

In `src/torrent_state/live`, an outgoing peer's first error gets a short
retry delay (400–600 ms) only for a transport disconnect after a requested
chunk arrived and while the peer owned unfinished pieces. The normal
backoff still applies on repeat failures, even if a verified piece reset
that backoff. Run Flow's `interrupted_download_retries_promptly_only_once`
and `local_swarm` tests when updating this patch.

## Flow bulk pause and resume patch

Only the explicit bulk commands use `Session::set_paused_many`. JSON persistence
merges current pause flags into existing rows and checkpoints every 32 handles
and on an early transition error. Bulk commands run one at a time. The next
command or orderly shutdown retries an unconfirmed checkpoint. The JSON
writer holds its lock through rename even if the caller is cancelled. A
process crash can still lose the current group. Single changes still flush
immediately. Run Flow's
`bulk_pause_checkpoints_and_restores_the_successful_prefix` and `dashboard`
tests when updating this patch.

## Flow session restore patch

In `src/session.rs`, restoring a JSON entry from its cached torrent file
checks the decoded info hash before opening payload files. Matching entries
using the default filesystem storage skip the redundant database and torrent
file writes. A magnet recovered after a cache miss still saves its metadata.
If restore could not load a job, adding valid metadata for the same hash
reuses its JSON entry. A failed JSON checkpoint rolls back a repair or removal
before another save can include it. Deletion keeps the payload on checkpoint
failure and retains shared cache files while another row references the hash.
Run Flow's `json_` tests and `local_swarm` when updating this patch.

## Flow metadata handshake patch

In `src/dht_utils.rs`, a lookup can retry one peer if the connection closed
during the BitTorrent handshake and discovery supplies that address again
at least two seconds later. The retry uses the existing connection limit
and lookup deadline. Run Flow's
`trackerless_magnet_retries_a_rediscovered_disconnected_peer` test when
updating this patch.

## Flow torrent creation patch

In `src/create_torrent_file.rs`, each active creation reuses up to 256 KiB
across files to reduce read calls. When updating this patch, compare the
bytes from `flow create` for a single file and a directory with a piece
spanning two files.

## Flow piece selection patch

In `src/piece_tracker.rs`, `acquire_piece` stops iterating the queue at the
first piece the peer has. This avoids collecting every queued piece while
holding the torrent write lock. Run the library's
`test_queue_order_for_all_peer_bitfields` and Flow's `local_swarm` tests
when updating this patch.

## Flow dashboard stats patch

`ManagedTorrent::stats_without_file_progress` shares the state and selected
byte calculations with `stats()` but skips copying per-file progress for
paused and live transfers. The Files dialog still uses `stats()`. Run Flow's
`selective_download_and_existing_files` and
`explicit_file_selection_survives_initialization_and_restart` tests when
updating this patch.

## Flow peer availability patch

In `src/torrent_state/live/mod.rs`, an idle requester also waits for its
peer's bitfield to change. New HAVE messages wake only that peer's requester.
Peers that omit the initial bitfield can still receive HAVE messages as
pieces arrive. Run Flow's `relay_announces_new_pieces_to_idle_clients` test
when updating this patch.

## Additional Flow runtime changes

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
