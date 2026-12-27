use std::{net::Ipv4Addr, time::Duration};

use anyhow::Context;
use tempfile::TempDir;
use tokio::{io::AsyncReadExt, time::timeout};
use tracing::info;

use crate::{
    AddTorrent, CreateTorrentOptions, Session, create_torrent,
    spawn_utils::BlockingSpawner,
    tests::test_util::{TestPeerMetadata, setup_test_logging},
};

use super::test_util::create_default_random_dir_with_torrents;

async fn e2e_stream() -> anyhow::Result<()> {
    setup_test_logging();
    let files = create_default_random_dir_with_torrents(1, 8192, Some("test_e2e_stream"));
    let torrent = create_torrent(
        files.path(),
        CreateTorrentOptions {
            name: None,
            piece_length: Some(1024),
            ..Default::default()
        },
        &BlockingSpawner::new(1),
    )
    .await?;

    let orig_content = std::fs::read(files.path().join("0.data")).unwrap();
    let server_session = Session::new_with_opts(
        files.path().into(),
        crate::SessionOptions {
            dht: None,
            peer_id: Some(TestPeerMetadata::good().as_peer_id()),
            persistence: None,
            listen: Some(crate::listen::ListenerOptions {
                listen_addr: (Ipv4Addr::LOCALHOST, 16001).into(),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await
    .context("error creating server session")?;

    info!("created server session");

    timeout(
        Duration::from_secs(5),
        server_session
            .add_torrent(
                AddTorrent::from_bytes(torrent.as_bytes()?),
                Some(crate::AddTorrentOptions {
                    paused: false,
                    output_folder: Some(files.path().to_str().unwrap().to_owned()),
                    overwrite: true,
                    ..Default::default()
                }),
            )
            .await?
            .into_handle()
            .unwrap()
            .wait_until_completed(),
    )
    .await?
    .context("error adding torrent")?;

    info!("server torrent was completed");

    let peer = server_session
        .listen_addr()
        .context("expected listen_addr to be set")?;

    let client_dir = TempDir::with_prefix("test_e2e_stream_client")?;

    let client_session = Session::new_with_opts(
        client_dir.path().into(),
        crate::SessionOptions {
            dht: None,
            persistence: None,
            peer_id: Some(TestPeerMetadata::good().as_peer_id()),
            ..Default::default()
        },
    )
    .await?;

    info!("created client session");

    let client_handle = client_session
        .add_torrent(
            AddTorrent::from_bytes(torrent.as_bytes()?),
            Some(crate::AddTorrentOptions {
                paused: false,
                initial_peers: Some(vec![peer]),
                ..Default::default()
            }),
        )
        .await?
        .into_handle()
        .unwrap();

    client_handle.wait_until_initialized().await?;

    info!("client torrent initialized, starting stream");

    let mut stream = client_handle.stream(0).await?;
    let mut buf = Vec::<u8>::with_capacity(8192);
    stream.read_to_end(&mut buf).await?;

    if buf != orig_content {
        panic!("contents differ")
    }

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn test_e2e_stream() -> anyhow::Result<()> {
    timeout(Duration::from_secs(10), e2e_stream()).await?
}

/// Changed for sonion: several peers send parts of the same piece to a stream, and half of them
/// hang up now and then, or send garbage.
async fn e2e_stream_from_unreliable_peers() -> anyhow::Result<()> {
    use tokio::io::AsyncSeekExt;

    setup_test_logging();
    let files = create_default_random_dir_with_torrents(1, 6_000_000, Some("test_e2e_many"));
    let torrent = create_torrent(
        files.path(),
        CreateTorrentOptions {
            name: None,
            piece_length: Some(256 * 1024),
            ..Default::default()
        },
        &BlockingSpawner::new(1),
    )
    .await?;
    let orig_content = std::fs::read(files.path().join("0.data")).unwrap();

    let mut servers = Vec::new();
    let mut peers = Vec::new();
    for server_id in 0..8u8 {
        let peer_id = TestPeerMetadata {
            server_id,
            max_random_sleep_ms: 10,
        };
        let session = Session::new_with_opts(
            files.path().into(),
            crate::SessionOptions {
                dht: None,
                peer_id: Some(peer_id.as_peer_id()),
                disable_local_service_discovery: true,
                listen: Some(crate::listen::ListenerOptions {
                    listen_addr: (Ipv4Addr::LOCALHOST, 16100 + u16::from(server_id)).into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await?;
        session
            .add_torrent(
                AddTorrent::from_bytes(torrent.as_bytes()?),
                Some(crate::AddTorrentOptions {
                    output_folder: Some(files.path().to_str().unwrap().to_owned()),
                    overwrite: true,
                    ..Default::default()
                }),
            )
            .await?
            .into_handle()
            .unwrap()
            .wait_until_completed()
            .await?;
        peers.push(session.listen_addr().context("listens")?);
        servers.push(session);
    }

    let client_dir = TempDir::with_prefix("test_e2e_many_client")?;
    let add = |progress, initial_peers| crate::AddTorrentOptions {
        output_folder: Some(client_dir.path().to_str().unwrap().to_owned()),
        overwrite: true,
        initial_peers: Some(initial_peers),
        progress,
        ..Default::default()
    };
    let new_session = || {
        Session::new_with_opts(
            client_dir.path().into(),
            crate::SessionOptions {
                dht: None,
                disable_local_service_discovery: true,
                peer_id: Some(TestPeerMetadata::good().as_peer_id()),
                ..Default::default()
            },
        )
    };
    let client = new_session().await?;
    let bytes = AddTorrent::from_bytes(torrent.as_bytes()?);
    let handle = client.add_torrent(bytes, Some(add(None, peers))).await?;
    let handle = handle.into_handle().unwrap();
    handle.wait_until_initialized().await?;

    // Like a player: from the start and near the end at the same time.
    let mut start = handle.clone().stream(0).await?;
    let mut end = handle.clone().stream(0).await?;
    end.seek(std::io::SeekFrom::Start(5_500_000)).await?;
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    tokio::try_join!(start.read_to_end(&mut head), end.read_to_end(&mut tail))?;
    // What is read before its piece is checked may be garbage, but never a different length.
    assert_eq!((head.len(), tail.len()), (6_000_000, 500_000));
    handle.wait_until_completed().await?;
    let have = handle.progress().context("knows its pieces")?;
    // 23 pieces, and 367 chunks.
    let count = |progress: &[u8]| progress.iter().map(|b| b.count_ones()).sum::<u32>();
    assert_eq!((count(&have[..3]), count(&have[3..])), (23, 367));

    // In the end, everything is right, also for somebody who reads it now.
    let downloaded = std::fs::read(client_dir.path().join("0.data")).unwrap();
    assert!(downloaded == orig_content, "the file differs");
    let mut again = Vec::new();
    handle
        .clone()
        .stream(0)
        .await?
        .read_to_end(&mut again)
        .await?;
    assert!(again == orig_content, "the stream differs");
    drop((start, end, handle));
    client.stop().await;

    // With the list of pieces, the next session goes on without any peer.
    let client = new_session().await?;
    let bytes = AddTorrent::from_bytes(torrent.as_bytes()?);
    let handle = client
        .add_torrent(bytes, Some(add(Some(have.clone()), Vec::new())))
        .await?
        .into_handle()
        .unwrap();
    handle.wait_until_completed().await?;
    client.stop().await;

    // A list that is not true is noticed.
    std::fs::write(client_dir.path().join("0.data"), vec![0; 6_000_000])?;
    let client = new_session().await?;
    let bytes = AddTorrent::from_bytes(torrent.as_bytes()?);
    let handle = client
        .add_torrent(bytes, Some(add(Some(have), Vec::new())))
        .await?
        .into_handle()
        .unwrap();
    handle.wait_until_initialized().await?;
    assert_eq!(count(&handle.progress().unwrap()), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn test_e2e_stream_from_unreliable_peers() -> anyhow::Result<()> {
    timeout(Duration::from_secs(60), e2e_stream_from_unreliable_peers()).await?
}
