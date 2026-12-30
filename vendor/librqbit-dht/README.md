This package is a dependency of [rqbit](https://github.com/ikatson/rqbit) torrent client.
It can be used by itself too. See more [at the rqbit Github page](https://github.com/ikatson/rqbit).

## Flow patch

Source is the Apache-2.0 librqbit-dht 9.1.0 crate, upstream revision
4309d38769ef93f6ee4f01a1ab147009a197fa8f in crates/dht. Flow uses the
published Cargo manifest and modifies src/dht.rs and src/routing_table.rs.

The global rate limiter defaults to six queries per second with a burst
of three. Bootstrap follows two referrals per seed to leave capacity for
peer lookups. Each address family searches by XOR distance, with at most
three concurrent requests and 32 unique destinations per round. Successful
responses update the routing table. Cancelling discovery removes pending
transactions.

Each round starts with two nearby contacts and rotates the third across
other usable entries. Flow forwards each distinct peer address once per
round, including replies from the initial contacts. Fewer than eight
distinct addresses, or a pending metadata lookup, trigger retries starting
at five seconds and doubling to a minute. Other searches wait a minute.

Lookups without usable contacts wait for a new or recovered contact in
their own address family. A one-second timeout still checks the bootstrap
refresh deadline when the table remains empty. The routing table test
`new_and_recovered_contacts_wake_only_their_own_table` covers the wakeup.

Failed contacts are pruned on load and skipped when choosing roots.
A stalled search can refresh roots once per minute through the configured
bootstrap servers using find_node with the local node ID. The lookup card
observes reply and unique address counts only while the lookup is pending.

Run the Flow tests `trackerless_magnet_follows_deep_referrals` and
`trackerless_magnet_recovers_without_cached_contacts` before updating the
patch. They use local UDP nodes and a local TCP seeder. The DHT crate's
`alternate_roots_rotate_beyond_nearest_eight` and
`sparse_root_retries_and_deduplicates` tests cover alternate paths and
repeated peer addresses.
