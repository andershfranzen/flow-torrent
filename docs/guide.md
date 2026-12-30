# Flow user guide

[Back to Flow](../README.md)

## Controls

| Key | Action |
| --- | --- |
| Ctrl+O | Choose a torrent file |
| Ctrl+N | Add a link, hash or path |
| Ctrl+V | Add a magnet or hash immediately when focus is outside a text field |
| Ctrl+F | Find a transfer by name, tag or hash |
| F9 | Show or hide the sidebar in a wide window |
| Up / Down | Move between visible transfers |
| Home / End | Focus the first or last visible transfer |
| Space | Pause or resume the focused transfer |
| Enter | Focus the first search result or open details for a focused transfer |
| Menu or Shift+F10 | Open actions for the focused transfer |
| Ctrl+Enter | Submit an enabled primary dialog action |
| Delete | Show removal options |
| Escape | Close a menu or dialog, or clear the search field |
| Ctrl+Q | Quit |

Use **+** in the title bar to add a magnet link, hash or torrent file.

Click a row to select it. Double-click to inspect files, peers and trackers. Right-click at the pointer or use the three-dot menu to open a folder, copy a magnet or export metadata. Tracker URLs may contain private access information. Check them before sharing a magnet or torrent.

Choose a status in the sidebar to filter transfers. Use the sidebar button beside **+** or press **F9** to hide it. Flow remembers your choice for wide windows. When the sidebar is hidden or the window is narrow, the status menu next to the sort order keeps your selection. The sidebar counts cover the whole session, even during a search. If [nothing matches](../screenshots/no-results.png), **Clear filters** resets both the search and the status.

In a narrow window, open the menu in the title bar to find **Open torrent**, **Create torrent** and **Settings**.

On A5OS, Flow follows the Day or Dusk appearance and your chosen accent color. High contrast uses the desktop palette. If you turn off desktop animations, the sidebar, filters and progress bars update immediately.

## Transfer behavior

- Add local torrent files, HTTP(S) torrent URLs, v1 magnets or 40-character hexadecimal hashes. Pasting a magnet or hash with Ctrl+V starts discovery immediately. Flow automatically adds it to the download queue once the file list is verified, using the configured folder and any file selection in the link.
- For a custom destination, tags, file selection or a paused start, use Ctrl+N and enable **Choose files and destination before starting**. Externally opened magnets, torrent files and torrent URLs still open a review dialog.
- Existing files require explicit opt-in to recheck and replace mismatched data. Removal keeps files by default. The separate delete option applies to all files in the torrent.
- The download slot limit queues new jobs. Flow starts waiting jobs as slots open. Explicit resume can override it. Use Queue first in the details window to prioritize a waiting job. The paused filter also includes queued jobs.
- Limits apply globally in KiB/s. Zero means unlimited. Nonzero limits below 16 KiB/s round up to one protocol block. The daily alternate schedule uses local whole hours and supports crossing midnight.
- The optional watched directory imports new torrent files while Flow is running. It leaves the source files in place. Use a directory that only trusted users can write to.
- Network settings apply after restart. New profiles enable TCP, µTP, DHT and LAN discovery by default. Flow tries TCP first. With µTP enabled, it starts a parallel µTP attempt after 300 ms or immediately if TCP fails. The first successful connection wins. UPnP remains opt-in. The interface field passes the device name to the engine. Flow has no independently verified VPN kill switch.
- State lives under `$XDG_DATA_HOME/flow` or `~/.local/share/flow`. Close Flow before backing it up. Progress uses verified piece counts. Rates and upload ratios are session statistics. The data summary measures torrent progress, which may differ from filesystem allocation.

Flow starts with up to 500 outstanding block requests per peer and respects smaller advertised limits. When a peer allows more requests and delivers blocks quickly, Flow can increase that limit to 1,024 to keep the connection busy. When a peer disconnects or temporarily stops accepting requests, Flow releases its unfinished pieces for other peers and reuses blocks already written during the live download. Each complete piece still has to pass verification. Actual throughput still depends on available peers, their upload speeds and the network path.

## Checking a slow transfer

Double-click a transfer and open **Peers**. Each connected address shows the connection direction, protocol, client when known, recent rates and cumulative bytes. A **Seeder** has every piece. **Waiting for a slot** means the peer has yet to allow requests or has temporarily stopped accepting them. **Pending requests** counts blocks Flow has requested from that peer and is still waiting for. The first rate appears after two samples. **Overview** also shows how many connected peers have the full torrent.

For an existing public transfer, open **Trackers → Use OpenTrackr…**. Confirming shares your IP address and that torrent’s info hash with OpenTrackr. The choice applies immediately to a running transfer and takes effect on resume for a paused one. Flow remembers it across restarts without changing exported files or magnets. The counter shows new peer addresses queued by OpenTrackr. Some may be unreachable. **Stop using OpenTrackr** ends these additional requests and keeps existing peer connections. Private torrents and torrents that already include this tracker do not offer the extra control.

**Settings → Network** shows the actual listening port and incoming TCP and µTP handshakes since startup. These are valid handshakes for active transfers, including local peers. A zero count alone cannot show whether a firewall or router allows incoming connections. Port 0 chooses a new port at startup. For a fixed firewall rule, set the same port in Flow and allow TCP and, if enabled, UDP for µTP. Flow includes its advertised port in extended handshakes with public peers it connects to directly. A router may still need a matching port forward.

## Magnet discovery

Flow looks up the file list in the background. The initial name comes from the magnet. The DHT count shows responsive nodes out of all known nodes. These nodes help locate peers and may have no files themselves. During lookup, Flow reports replies for the specific magnet and the number of unique peer addresses returned by DHT. A peer still needs to supply a file list that matches the magnet hash. Once verified, Flow shows the address count from all discovery sources. The footer counts active peer connections for added transfers, so it can still show zero during discovery.

For a public magnet with no tracker, **Try public tracker…** lets you retry through OpenTrackr. Confirming shares your IP address and the torrent’s info hash with OpenTrackr. Flow keeps using that tracker if you add the transfer. Skip this option for private torrents. Flow never adds a public tracker automatically.

If no peer returns metadata in two minutes, retry, edit the link to supply a trusted tracker, or open a torrent file from the publisher. Direct peer hints in the link are supported. You can cancel a pending lookup. Unresolved links are temporary until the transfer is added.

![A pasted magnet added automatically to the transfer list](../screenshots/magnet-ready.png)

Flow discards repeatedly failed contacts on startup, paces DHT queries and rotates alternate contacts. It filters duplicate peer addresses each round and retries sooner when it finds fewer than eight addresses. If discovery stalls, Flow requests fresh contacts from the configured DHT bootstrap servers and retries with a backoff. This does not add a tracker. The local [DHT engine patch](../vendor/librqbit-dht/README.md) describes the limits.

The standalone `cargo run --release --example discovery` diagnostic contacts the public DHT bootstrap nodes for 15 seconds without looking up any torrent. The desktop client caches its routing table locally for subsequent starts.

## Verification

`make test` runs the local transfer and scheduling tests, Clippy, rustfmt and desktop file validation. Local swarm tests use a mock HTTP tracker to discover a TCP-only or µTP-only seeder and verify the downloaded bytes. A separate test resolves a trackerless magnet through nine local DHT nodes and verifies metadata from a real loopback seeder. These tests run independently of the public DHT. A multi-file test checks a peer that allows only four outstanding requests and announces its last piece late. Other tests verify recovery after a choke, a handoff between two peers, and a full retry after a checksum failure.

`make download-test` measures verified download speed from one simulated TCP seeder on loopback. It compares small and large pieces, then adds an 80 ms response delay with peer limits of 500 and 1,024 requests. Flow times the transfer through piece verification and checks the resulting file byte for byte afterward. The results depend on the machine and temporary storage. The delay simulates waiting for replies on an otherwise local connection.

`make gui-test` uses Xvfb, a private D-Bus session and temporary files. It exercises two loopback sessions, window resizing, search, keyboard navigation, pointer menu placement, dialogs, file selection, queue scheduling and pause/resume. On Arch install `xorg-server-xvfb xorg-xauth dbus` for the GUI test. Use `make perf-test` to measure the transfer list with 250 paused jobs. To capture the live GUI test with ImageMagick installed, run the following command.

```sh
FLOW_CAPTURE=screenshots/transfers.png FLOW_SIZES=screenshots make gui-test
```

## Compatibility

This is an early release with partial qBittorrent coverage. Missing areas include v2-only torrents, RSS automation, search plugins, qBittorrent's Web UI and remote API, individual file priority levels beyond included or skipped, arbitrary tracker editing for existing transfers, storage relocation, advanced seeding policies and qBittorrent session migration. Controlled local transfer tests do not predict performance on a public swarm. Long-running stability and large public swarms need more testing.
