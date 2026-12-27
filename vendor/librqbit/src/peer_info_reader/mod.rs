use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use bencode::from_bytes;
use buffers::{ByteBuf, ByteBufOwned};
use bytes::Bytes;
use librqbit_core::{
    constants::CHUNK_SIZE,
    hash_id::Id20,
    lengths::{ChunkInfo, last_element_size},
    torrent_metainfo::TorrentMetaV1Info,
};
use parking_lot::{Mutex, RwLock};
use peer_binary_protocol::{
    Handshake, Message,
    extended::{
        ExtendedMessage, PeerExtendedMessageIds,
        handshake::ExtendedHandshake,
        ut_metadata::{UtMetadata, UtMetadataData},
    },
};
use sha1w::{ISha1, Sha1};
use tokio::sync::mpsc::UnboundedSender;
use tracing::trace;

use crate::{
    peer_connection::{
        OpenConnection, PeerConnection, PeerConnectionHandler, PeerConnectionOptions, WriterRequest,
    },
    spawn_utils::BlockingSpawner,
    stream_connect::{ConnectionKind, StreamConnector},
};

/// Changed for sonion: what a peer has said about itself. It says that only once.
#[derive(Default)]
pub(crate) struct Heard {
    pub bitfield: Option<Vec<u8>>,
    pub haves: Vec<u32>,
    pub is_unchoked: bool,
    pub extended: Option<HeardExtended>,
}

pub(crate) struct HeardExtended {
    pub message_ids: PeerExtendedMessageIds,
    pub reqq: Option<u32>,
    pub client: Option<Vec<u8>>,
}

/// Changed for sonion: a peer that is connected already when the torrent starts.
pub(crate) struct OpenPeer {
    pub connection: OpenConnection,
    pub heard: Heard,
}

pub(crate) struct Answer {
    /// Nothing if another peer was faster.
    pub metadata: Option<TorrentAndInfoBytes>,
    pub peer: Option<OpenPeer>,
}

/// Asks a peer for the metadata, until it has sent it or `is_found` says that another one has.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn read_metainfo_from_peer(
    addr: SocketAddr,
    peer_id: Id20,
    info_hash: Id20,
    peer_connection_options: Option<PeerConnectionOptions>,
    spawner: BlockingSpawner,
    connector: Arc<StreamConnector>,
    client_name_and_version: String,
    asked: Arc<AtomicU32>,
    mut is_found: tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<Answer> {
    let (result_tx, result_rx) = tokio::sync::oneshot::channel::<
        Result<(TorrentMetaV1Info<ByteBufOwned>, ByteBufOwned), bencode::DeserializeError>,
    >();
    let (writer_tx, writer_rx) = tokio::sync::mpsc::unbounded_channel::<WriterRequest>();
    let handler = Handler {
        addr,
        info_hash,
        writer_tx: writer_tx.clone(),
        result_tx: Mutex::new(Some(result_tx)),
        locked: RwLock::new(None),
        client_name_and_version,
        asked,
        heard: Mutex::new(None),
    };
    let connection = PeerConnection::new(
        addr,
        info_hash,
        peer_id,
        handler,
        peer_connection_options,
        spawner,
        connector,
    );

    // It is still there while the connection is handed over, so that metadata which arrives a moment
    // too late does no harm.
    let mut result_reader = result_rx;
    let (_, brx) = tokio::sync::broadcast::channel(1);
    let connection_runner = connection.manage_peer_outgoing(writer_rx, brx);
    tokio::pin!(connection_runner);

    let metadata = tokio::select! {
        result = &mut result_reader => Some(result??),
        whatever = &mut connection_runner => match whatever {
            Ok(_) => anyhow::bail!("connection runner completed first"),
            Err(e) => return Err(e.into())
        },
        _ = is_found.wait_for(|is_found| *is_found) => None,
    };

    // Changed for sonion: the connection stays open, for downloading.
    let mut open = None;
    if connection.handler().heard.lock().is_some() {
        const PATIENCE: Duration = Duration::from_millis(300);
        let _ = writer_tx.send(WriterRequest::HandOver);
        if let Ok(Ok(connection)) = tokio::time::timeout(PATIENCE, connection_runner).await {
            open = connection;
        }
    }
    let heard = connection.handler().heard.lock().take();
    Ok(Answer {
        metadata,
        peer: open
            .zip(heard)
            .map(|(connection, heard)| OpenPeer { connection, heard }),
    })
}

#[derive(Default)]
struct HandlerLocked {
    metadata_size: u32,
    total_pieces: usize,
    buffer: Vec<u8>,
    received_pieces: Vec<bool>,
}

impl HandlerLocked {
    fn new(metadata_size: u32) -> anyhow::Result<Self> {
        if metadata_size > 32 * 1024 * 1024 {
            anyhow::bail!("metadata size {} is too big", metadata_size);
        }
        let buffer = vec![0u8; metadata_size as usize];
        let total_pieces: usize = (metadata_size as u64)
            .div_ceil(CHUNK_SIZE as u64)
            .try_into()?;
        let received_pieces = vec![false; total_pieces];
        Ok(Self {
            metadata_size,
            received_pieces,
            buffer,
            total_pieces,
        })
    }
    fn piece_size(&self, index: u32) -> usize {
        if index as usize == self.total_pieces - 1 {
            last_element_size(self.metadata_size as u64, CHUNK_SIZE as u64)
                .try_into()
                .unwrap()
        } else {
            CHUNK_SIZE as usize
        }
    }
    fn record_piece(
        &mut self,
        d: &UtMetadataData<ByteBuf>,
        info_hash: &Id20,
    ) -> anyhow::Result<bool> {
        let piece = d.piece();
        if piece as usize >= self.total_pieces {
            anyhow::bail!("wrong index");
        }
        let offset = (piece * CHUNK_SIZE) as usize;
        let size = self.piece_size(piece);
        if d.len() != size {
            anyhow::bail!(
                "expected length of piece {} to be {}, but got {}",
                piece,
                size,
                d.len()
            );
        }
        if self.received_pieces[piece as usize] {
            anyhow::bail!("already received piece {}", piece);
        }
        d.copy_to_slice(&mut self.buffer[offset..offset + d.len()]);
        self.received_pieces[piece as usize] = true;

        if self.received_pieces.iter().all(|p| *p) {
            // check metadata
            let mut hash = Sha1::new();
            hash.update(&self.buffer);
            if hash.finish() != info_hash.0 {
                anyhow::bail!("info checksum invalid");
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

pub type TorrentAndInfoBytes = (TorrentMetaV1Info<ByteBufOwned>, ByteBufOwned);

struct Handler {
    addr: SocketAddr,
    info_hash: Id20,
    writer_tx: UnboundedSender<WriterRequest>,
    result_tx: Mutex<
        Option<
            tokio::sync::oneshot::Sender<Result<TorrentAndInfoBytes, bencode::DeserializeError>>,
        >,
    >,
    locked: RwLock<Option<HandlerLocked>>,
    client_name_and_version: String,
    /// How many peers were asked for the metadata so far.
    asked: Arc<AtomicU32>,
    /// Nothing until there is a connection.
    heard: Mutex<Option<Heard>>,
}

/// Changed for sonion: how long to wait before asking one more peer for the metadata. Every one
/// sends all of it. On a slow line, dozens of copies at once would take longer than a single one.
fn turn(asked_before: u32) -> Duration {
    const AT_ONCE: u32 = 4;
    const STEP: Duration = Duration::from_millis(700);
    STEP * (asked_before / AT_ONCE).min(8)
}

impl PeerConnectionHandler for Handler {
    fn should_send_bitfield(&self) -> bool {
        false
    }

    fn serialize_bitfield_message_to_buf(&self, _buf: &mut [u8]) -> anyhow::Result<usize> {
        Ok(0)
    }

    fn on_handshake(&self, handshake: Handshake, _kind: ConnectionKind) -> anyhow::Result<()> {
        if !handshake.supports_extended() {
            anyhow::bail!(
                "this peer does not support extended handshaking, which is a prerequisite to download metadata"
            )
        }
        *self.heard.lock() = Some(Heard::default());
        Ok(())
    }

    async fn on_received_message(&self, msg: Message<'_>) -> anyhow::Result<()> {
        trace!("{}: received message: {:?}", self.addr, msg);

        if let Some(heard) = self.heard.lock().as_mut() {
            match &msg {
                Message::Bitfield(bitfield) => {
                    heard.bitfield = Some(bitfield.as_ref().to_vec());
                }
                Message::Have(piece) => heard.haves.push(*piece),
                Message::Unchoke => heard.is_unchoked = true,
                Message::Choke => heard.is_unchoked = false,
                _ => {}
            }
        }

        if let Message::Extended(ExtendedMessage::UtMetadata(UtMetadata::Data(utdata))) = msg {
            let piece_ready = match self.locked.write().as_mut() {
                Some(metadata) => metadata.record_piece(&utdata, &self.info_hash)?,
                // Changed for sonion: used to panic. Nobody has asked for it, or it is there.
                None => false,
            };
            if piece_ready {
                let buf = Bytes::from(self.locked.write().take().unwrap().buffer);
                let info = from_bytes::<TorrentMetaV1Info<ByteBuf>>(&buf)
                    .map(|i| {
                        use clone_to_owned::CloneToOwned;
                        i.clone_to_owned(Some(&buf))
                    })
                    .map_err(|e| {
                        trace!("error deserializing TorrentMetaV1Info: {e:#}");
                        e.into_kind()
                    })
                    .map(|i| (i, ByteBufOwned(buf)));

                self.result_tx
                    .lock()
                    .take()
                    .ok_or_else(|| anyhow::anyhow!("oneshot is consumed"))?
                    .send(info)
                    .map_err(|_| {
                        anyhow::anyhow!("torrent info deserialized, but consumer closed")
                    })?;
            }
        }
        Ok(())
    }

    fn on_uploaded_bytes(&self, _bytes: u32) {}

    fn read_chunk(&self, _chunk: &ChunkInfo, _buf: &mut [u8]) -> anyhow::Result<()> {
        anyhow::bail!("the peer is not supposed to be requesting chunks")
    }

    fn on_extended_handshake(
        &self,
        extended_handshake: &ExtendedHandshake<ByteBuf>,
    ) -> anyhow::Result<()> {
        if let Some(heard) = self.heard.lock().as_mut() {
            heard.extended = Some(HeardExtended {
                message_ids: extended_handshake.peer_extended_messages(),
                reqq: extended_handshake.reqq,
                client: extended_handshake
                    .v
                    .as_ref()
                    .map(|client| client.as_ref().to_vec()),
            });
        }

        let metadata_size = match extended_handshake.metadata_size {
            Some(metadata_size) => metadata_size,
            None => anyhow::bail!("peer does not have metadata_size"),
        };

        if extended_handshake.m.ut_metadata.is_none() {
            anyhow::bail!("peer does not support ut_metadata");
        }

        self.writer_tx
            .send(WriterRequest::Message(Message::Unchoke))?;
        self.writer_tx
            .send(WriterRequest::Message(Message::Interested))?;

        let inner = HandlerLocked::new(metadata_size)?;
        let total_pieces = inner.total_pieces;

        self.locked.write().replace(inner);

        let total_pieces: u32 = total_pieces.try_into()?;
        let ask = move |tx: &UnboundedSender<WriterRequest>| {
            (0..total_pieces).try_for_each(|piece| {
                tx.send(WriterRequest::Message(Message::Extended(
                    ExtendedMessage::UtMetadata(UtMetadata::Request(piece)),
                )))
            })
        };
        let wait = turn(self.asked.fetch_add(1, Ordering::Relaxed));
        if wait.is_zero() {
            ask(&self.writer_tx)?;
        } else {
            let tx = self.writer_tx.clone();
            tokio::spawn(async move {
                tokio::select! {
                    // Another peer had it, or this one is gone.
                    _ = tx.closed() => {}
                    _ = tokio::time::sleep(wait) => {
                        let _ = ask(&tx);
                    }
                }
            });
        }
        Ok(())
    }

    fn should_transmit_have(&self, _id: librqbit_core::lengths::ValidPieceIndex) -> bool {
        false
    }

    fn client_name_and_version(&self) -> &str {
        &self.client_name_and_version
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use librqbit_core::lengths::ValidPieceIndex;
    use peer_binary_protocol::{MAX_MSG_LEN, extended::ut_metadata::UtMetadataData};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::{broadcast, mpsc::unbounded_channel, watch},
    };

    use super::*;
    use crate::stream_connect::StreamConnectorArgs;

    const INFO: &[u8] =
        b"d6:lengthi16384e4:name1:a12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaae";
    const HAVES: u32 = 20;

    /// Listens to a connection that was used for the metadata before.
    #[derive(Default)]
    struct Rest(Mutex<Vec<u32>>);

    impl PeerConnectionHandler for &'_ Rest {
        fn should_send_bitfield(&self) -> bool {
            false
        }
        fn serialize_bitfield_message_to_buf(&self, _buf: &mut [u8]) -> anyhow::Result<usize> {
            Ok(0)
        }
        fn on_handshake(&self, _handshake: Handshake, _kind: ConnectionKind) -> anyhow::Result<()> {
            anyhow::bail!("there was one already")
        }
        fn on_extended_handshake(&self, _: &ExtendedHandshake<ByteBuf>) -> anyhow::Result<()> {
            anyhow::bail!("there was one already")
        }
        async fn on_received_message(&self, message: Message<'_>) -> anyhow::Result<()> {
            if let Message::Have(piece) = message {
                self.0.lock().push(piece);
            }
            Ok(())
        }
        fn should_transmit_have(&self, _id: ValidPieceIndex) -> bool {
            false
        }
        fn on_uploaded_bytes(&self, _bytes: u32) {}
        fn read_chunk(&self, _chunk: &ChunkInfo, _buf: &mut [u8]) -> anyhow::Result<()> {
            anyhow::bail!("nobody asks for chunks")
        }
    }

    /// A peer that has a lot to say right after the metadata, and then hangs up.
    async fn talk(listener: TcpListener, info_hash: Id20) {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = vec![0; MAX_MSG_LEN];
        stream.read_exact(&mut buf[..68]).await.unwrap();
        let len = Handshake::new(info_hash, Id20::new([7; 20])).serialize_unchecked_len(&mut buf);
        stream.write_all(&buf[..len]).await.unwrap();

        let mut all = Vec::new();
        let mut say = |message: Message<'_>| {
            let len = message.serialize(&mut buf, &PeerExtendedMessageIds::my);
            all.extend_from_slice(&buf[..len.unwrap()]);
        };
        #[allow(clippy::cast_possible_truncation)]
        let size = INFO.len() as u32;
        let metadata = || {
            let data = UtMetadataData::from_bytes(0, size, INFO.into());
            Message::Extended(ExtendedMessage::UtMetadata(UtMetadata::Data(data)))
        };
        say(Message::Extended(ExtendedMessage::Handshake(
            ExtendedHandshake {
                m: PeerExtendedMessageIds::my(),
                metadata_size: Some(size),
                ..Default::default()
            },
        )));
        say(metadata());
        for piece in 0..HAVES {
            say(Message::Have(piece));
        }
        // Nobody needs it twice, but that is no reason to fall over.
        say(metadata());
        stream.write_all(&all).await.unwrap();
        stream.shutdown().await.unwrap();
        let _ = stream.read_to_end(&mut Vec::new()).await;
    }

    #[tokio::test]
    async fn nothing_is_lost_when_a_connection_changes_hands() {
        let mut hash = Sha1::new();
        hash.update(INFO);
        let info_hash = Id20::new(hash.finish());
        let peer_id = Id20::new([1; 20]);
        let args = StreamConnectorArgs {
            enable_tcp: true,
            ..Default::default()
        };
        let connector = Arc::new(StreamConnector::new(args).await.unwrap());

        // Who gets to go first is left to chance.
        for _ in 0..40 {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let addr = listener.local_addr().unwrap();
            let peer = tokio::spawn(talk(listener, info_hash));
            let (_found, is_found) = watch::channel(false);
            let answer = read_metainfo_from_peer(
                addr,
                peer_id,
                info_hash,
                None,
                BlockingSpawner::new(1),
                connector.clone(),
                "test".to_owned(),
                Arc::default(),
                is_found,
            );
            let answer = answer.await.unwrap();
            assert!(answer.metadata.is_some());
            let OpenPeer { connection, heard } = answer.peer.expect("it is still open");

            let rest = Rest::default();
            let spawner = BlockingSpawner::new(1);
            let goes_on = PeerConnection::new(
                addr,
                info_hash,
                peer_id,
                &rest,
                None,
                spawner,
                connector.clone(),
            );
            let (_writer, requests) = unbounded_channel();
            let (_haves, haves) = broadcast::channel(1);
            // Until the peer hangs up.
            let end = goes_on.manage_peer_open(requests, connection, haves).await;
            assert!(end.is_err());

            let all = [heard.haves, rest.0.into_inner()].concat();
            assert_eq!(all, (0..HAVES).collect::<Vec<_>>());
            peer.await.unwrap();
        }
    }
}
