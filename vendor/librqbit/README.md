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
and on an early transition error. A crash can lose the current group. Single
changes still flush immediately. Run Flow's
`bulk_pause_checkpoints_and_restores_the_successful_prefix` and `dashboard`
tests when updating this patch.

## Flow session restore patch

In `src/session.rs`, restoring a JSON entry from its cached torrent file
checks the decoded info hash before opening payload files. Matching entries
using the default filesystem storage skip the redundant database and torrent
file writes. A magnet recovered after a cache miss still saves its metadata.
If restore could not load a job, adding valid metadata for the same hash
reuses its JSON entry so a later deletion removes it completely.
Run Flow's `json_restore_reuses_only_matching_torrent_files` and `local_swarm`
tests when updating this patch.

## Flow metadata handshake patch

In `src/dht_utils.rs`, a lookup can retry one peer if the connection closed
during the BitTorrent handshake and discovery supplies that address again
at least two seconds later. The retry uses the existing connection limit
and lookup deadline. Run Flow's
`trackerless_magnet_retries_a_rediscovered_disconnected_peer` test when
updating this patch.
