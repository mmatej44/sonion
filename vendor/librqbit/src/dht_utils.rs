use std::{
    collections::HashSet,
    net::SocketAddr,
    sync::{Arc, atomic::AtomicU32},
    time::Duration,
};

use anyhow::Context;
use buffers::ByteBufOwned;
use futures::{Stream, StreamExt, stream::FuturesUnordered};
use librqbit_core::torrent_metainfo::TorrentMetaV1Info;
use tokio::time::timeout;
use tracing::{Instrument, debug, debug_span};

use crate::{
    peer_connection::PeerConnectionOptions,
    peer_info_reader::{self, OpenPeer},
    spawn_utils::BlockingSpawner,
    stream_connect::StreamConnector,
};
use librqbit_core::hash_id::Id20;

#[allow(clippy::large_enum_variant)]
pub(crate) enum ReadMetainfoResult<Rx> {
    Found {
        info: TorrentMetaV1Info<ByteBufOwned>,
        info_bytes: ByteBufOwned,
        rx: Rx,
        seen: Vec<SocketAddr>,
        /// Changed for sonion: everyone who is connected by now.
        open: Vec<OpenPeer>,
    },
    ChannelClosed {
        #[allow(dead_code)]
        seen: HashSet<SocketAddr>,
    },
}

pub(crate) async fn read_metainfo_from_peer_receiver<A: Stream<Item = SocketAddr> + Unpin>(
    peer_id: Id20,
    info_hash: Id20,
    initial_addrs: Vec<SocketAddr>,
    addrs_stream: A,
    peer_connection_options: Option<PeerConnectionOptions>,
    connector: Arc<StreamConnector>,
    client_name_and_version: String,
) -> ReadMetainfoResult<A> {
    let mut seen = HashSet::<SocketAddr>::new();
    let mut addrs = addrs_stream;

    let semaphore = tokio::sync::Semaphore::new(128);
    // Changed for sonion: how many peers were asked for it.
    let asked = Arc::new(AtomicU32::new(0));
    let (found_tx, found_rx) = tokio::sync::watch::channel(false);

    let read_info_guarded = |addr| {
        let semaphore = &semaphore;
        let asked = asked.clone();
        let is_found = found_rx.clone();
        let connector = connector.clone();
        let client_name_and_version = client_name_and_version.clone();
        async move {
            let token = semaphore.acquire().await?;
            anyhow::ensure!(!*is_found.borrow(), "another peer had the metainfo");
            let ret = Box::pin(peer_info_reader::read_metainfo_from_peer(
                addr,
                peer_id,
                info_hash,
                peer_connection_options,
                // This shouldn't be called anyway as we aren't reading/writing to disk, so it's
                // ok not to use a shared one.
                BlockingSpawner::new(1),
                connector,
                client_name_and_version,
                asked,
                is_found,
            ))
            .instrument(debug_span!("read_metainfo_from_peer", ?addr));
            tokio::pin!(ret);
            // Changed for sonion: most addresses do not answer at all. The next ones get their
            // turn before that is certain.
            let ret = match timeout(Duration::from_secs(1), &mut ret).await {
                Ok(ret) => ret,
                Err(_) => {
                    drop(token);
                    ret.await
                }
            };
            ret.with_context(|| format!("error reading metainfo from {addr}"))
                .map(|answer| (addr, answer))
        }
    };

    let mut unordered = FuturesUnordered::new();

    for a in initial_addrs {
        seen.insert(a);
        unordered.push(read_info_guarded(a));
    }

    let mut addrs_completed = false;

    loop {
        if addrs_completed && unordered.is_empty() {
            return ReadMetainfoResult::ChannelClosed { seen };
        }

        tokio::select! {
            done = unordered.next(), if !unordered.is_empty() => {
                match done {
                    Some(Ok((addr, answer))) => {
                        let Some((info, info_bytes)) = answer.metadata else {
                            continue;
                        };
                        let mut open: Vec<_> = answer.peer.into_iter().collect();
                        let _ = found_tx.send(true);
                        while let Some(other) = unordered.next().await {
                            open.extend(other.ok().and_then(|(_, answer)| answer.peer));
                        }
                        // This one surely answers, so it goes first.
                        seen.remove(&addr);
                        let seen = std::iter::once(addr).chain(seen).collect();
                        return ReadMetainfoResult::Found {
                            info,
                            info_bytes,
                            seen,
                            open,
                            rx: addrs,
                        };
                    }
                    Some(Err(e)) => {
                        debug!("{:#}", e);
                    },
                    None => unreachable!()
                }
            }

            next_addr = addrs.next(), if !addrs_completed => {
                match next_addr {
                    Some(addr) => {
                        if seen.insert(addr) {
                            unordered.push(read_info_guarded(addr));
                        }
                        continue;
                    },
                    None => {
                        addrs_completed = true;
                    },
                }
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use dht::{DhtBuilder, Id20};
    use librqbit_core::peer_id::generate_peer_id;

    use super::*;
    use std::{
        str::FromStr,
        sync::{Arc, Once},
    };

    static LOG_INIT: Once = Once::new();

    fn init_logging() {
        #[allow(unused_must_use)]
        LOG_INIT.call_once(|| {
            // pretty_env_logger::try_init();
        })
    }

    #[tokio::test]
    #[ignore]
    async fn read_metainfo_from_dht() {
        init_logging();

        let info_hash = Id20::from_str("cab507494d02ebb1178b38f2e9d7be299c86b862").unwrap();
        let dht = DhtBuilder::new().await.unwrap();

        let peer_rx = dht.get_peers(info_hash, None);
        let peer_id = generate_peer_id(b"-xx1234-");
        match read_metainfo_from_peer_receiver(
            peer_id,
            info_hash,
            Vec::new(),
            peer_rx,
            None,
            Arc::new(StreamConnector::new(Default::default()).await.unwrap()),
            crate::client_name_and_version().to_owned(),
        )
        .await
        {
            ReadMetainfoResult::Found { info, .. } => dbg!(info),
            ReadMetainfoResult::ChannelClosed { .. } => todo!("should not have happened"),
        };
    }
}
