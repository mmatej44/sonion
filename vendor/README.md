# Patched dependencies

Both are from [rqbit](https://github.com/ikatson/rqbit) by Igor Katson, under the Apache License 2.0
(see `LICENSE` in each folder). What differs is marked with "Changed for sonion".

Remove a folder and its line below `[patch.crates-io]` in `Cargo.toml` once a release of librqbit
does the same.

## librqbit 9.1.0

The original can stream as well, but what it does best is to get the whole torrent. In sonion,
somebody waits for the first picture, maybe on a slow line.

- **What is watched comes first.** All peers together fetch what is read next, a few chunks of 16 KB
  at a time and in that order. Before, each of them got a whole piece to itself, so the one that
  mattered had to share a slow line with dozens that did not. A chunk that takes too long is asked
  of another peer as well. (`piece_tracker.rs`, `torrent_state/live`)
- **No waiting for whole pieces.** Streams read chunks as soon as they have arrived. Every piece is
  still checked once it is complete. After a check has failed, streams only get what was checked
  until that piece is right, and whoever sent the wrong part is found out and disconnected.
  (`torrent_state/streaming.rs`, `chunk_tracker.rs`)
- **Connections are kept.** A magnet link is resolved by asking peers what is in the torrent. The
  same connections now go on with the download, because many peers do not pick up again right
  after. (`peer_info_reader`, `peer_connection.rs`, `dht_utils.rs`)
- **More patience, and less.** Peers that make us wait for our turn are not hung up on after 10
  seconds. Addresses that do not answer make way for the next after one second, and are tried again
  sooner.
- **Torrents go on where they stopped.** `AddTorrentOptions::progress` takes what
  `ManagedTorrent::progress` returned earlier. Then a few samples are checked instead of all files.
- **Smaller things.** `AddTorrentOptions::choose_files` picks the files of a magnet link in one step.
  Requests are sent without delay. Trackers hear that something is missing while a magnet link is
  resolved, or some of them leave out those who have everything.

Left out are the web interface, the examples and the files for tests. To run its own tests, put
`resources` from the published crate next to `src`.

## librqbit-tracker-comms 9.1.0

- When an IPv6 socket cannot be made, it uses an IPv4 one. Without that, no torrent plays on a system
  where IPv6 is switched off. (`UdpTrackerClient::new`)
- Trackers are asked for 200 addresses instead of their usual 50, because most of those do not answer.
- UDP requests are sent again after 1.5 and 4.5 seconds if there is no answer. Packets get lost,
  mostly on Wi-Fi.
