//! Simulated TCP seeders with a predictable response delay and advertised request
//! queue. It never uses the public network or reads the desktop session.
use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc,
    time::{Instant, sleep_until, timeout},
};

const MIB: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Normal,
    LateHave,
    Choke,
    CorruptPartial,
    Disconnect,
    Replacement,
}

async fn seed(
    listener: TcpListener,
    payload: &[u8],
    piece_size: usize,
    reqq: usize,
    delay: Duration,
    scenario: Scenario,
) -> Result<()> {
    let late_piece = scenario == Scenario::LateHave;
    let (mut socket, _) = listener.accept().await?;
    socket.set_nodelay(true)?;
    let mut handshake = [0; 68];
    socket.read_exact(&mut handshake).await?;
    handshake[20..28].fill(0);
    handshake[25] = 0x10; // BEP 10 extension protocol
    handshake[48..].copy_from_slice(b"-FT0001-LocalTest001");
    if scenario == Scenario::Replacement {
        handshake[67] = b'2';
    }
    socket.write_all(&handshake).await?;
    let ext_len = socket.read_u32().await? as usize;
    ensure!((2..4096).contains(&ext_len));
    let mut extended = vec![0; ext_len];
    socket.read_exact(&mut extended).await?;
    ensure!(extended.starts_with(&[20, 0]));
    ensure!(
        extended
            .windows(b"1:pi62071e".len())
            .any(|w| w == b"1:pi62071e")
    );
    let pieces = payload.len().div_ceil(piece_size);
    let mut bits = vec![0u8; pieces.div_ceil(8)];
    for i in 0..pieces - usize::from(late_piece) {
        bits[i / 8] |= 0x80 >> (i % 8);
    }
    socket.write_u32((1 + bits.len()) as u32).await?;
    socket.write_u8(5).await?;
    socket.write_all(&bits).await?;
    let ext = format!("\x14\0d1:mde4:reqqi{reqq}ee");
    socket.write_u32(ext.len() as u32).await?;
    socket.write_all(ext.as_bytes()).await?;
    socket.write_all(&[0, 0, 0, 1, 1]).await?; // unchoke

    // Delay responses independently. Sleeping in the read loop would limit
    // throughput to one block per round trip regardless of the request window.
    let (input, mut output) = socket.split();
    let (tx, mut rx) = mpsc::channel(reqq);
    // Include the block held by the writer while it waits for the response delay.
    let outstanding = &std::cell::Cell::new(0usize);
    let read = async move {
        let mut reader = BufReader::new(input);
        let mut msg = vec![0; 32768];
        let mut requested = if scenario == Scenario::Replacement {
            16384
        } else {
            0
        };
        let mut choked = false;
        let mut first_block = None;
        let total = if scenario == Scenario::CorruptPartial {
            2 * payload.len()
        } else {
            payload.len()
        };
        while requested < total {
            let len = reader.read_u32().await? as usize;
            ensure!(len <= msg.len());
            reader.read_exact(&mut msg[..len]).await?;
            if len != 13 || msg[0] != 6 {
                continue;
            }
            let index = u32::from_be_bytes(msg[1..5].try_into()?) as usize;
            let begin = u32::from_be_bytes(msg[5..9].try_into()?) as usize;
            let size = u32::from_be_bytes(msg[9..13].try_into()?) as usize;
            let offset = index * piece_size + begin;
            ensure!(size <= 16384 && offset + size <= payload.len());
            // With a one-block queue the second request proves the first block
            // was received. Drop the socket before answering the second one.
            if scenario == Scenario::Disconnect && requested > 0 {
                break;
            }
            if scenario == Scenario::Replacement {
                ensure!(offset != 0, "replacement peer sent a duplicate block");
            }
            if matches!(scenario, Scenario::Choke | Scenario::CorruptPartial)
                && requested < payload.len()
            {
                if requested == 0 {
                    first_block = Some(offset);
                } else if !choked {
                    // A legacy peer discards its pending request when it chokes us.
                    // Keep the socket open and offer the slot again a moment later.
                    choked = true;
                    tx.try_send((Instant::now(), 0, 0))?;
                    continue;
                } else {
                    ensure!(
                        Some(offset) != first_block,
                        "requested a completed block again"
                    );
                }
            }
            ensure!(outstanding.get() < reqq, "peer request limit exceeded");
            outstanding.set(outstanding.get() + 1);
            requested += size;
            tx.try_send((Instant::now() + delay, offset, size))?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let write = async move {
        let mut frame = vec![0; 13 + 16384];
        frame[4] = 7; // piece
        let mut sent = 0;
        while let Some((at, offset, size)) = rx.recv().await {
            if size == 0 {
                output.write_all(&[0, 0, 0, 1, 0]).await?;
                tokio::time::sleep(Duration::from_millis(40)).await;
                output.write_all(&[0, 0, 0, 1, 1]).await?;
                continue;
            }
            if at > Instant::now() {
                sleep_until(at).await;
            }
            frame[..4].copy_from_slice(&((size + 9) as u32).to_be_bytes());
            frame[5..9].copy_from_slice(&((offset / piece_size) as u32).to_be_bytes());
            frame[9..13].copy_from_slice(&((offset % piece_size) as u32).to_be_bytes());
            frame[13..13 + size].copy_from_slice(&payload[offset..offset + size]);
            if scenario == Scenario::CorruptPartial && sent == 0 {
                frame[13] ^= 1;
            }
            output.write_all(&frame[..13 + size]).await?;
            outstanding.set(outstanding.get() - 1);
            sent += size;
            if late_piece && sent == (pieces - 1) * piece_size {
                // Let the client run out of work, then announce the last piece.
                tokio::time::sleep(Duration::from_millis(50)).await;
                output.write_all(&[0, 0, 0, 5, 4]).await?;
                output.write_u32((pieces - 1) as u32).await?;
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::try_join!(read, write)?;
    Ok(())
}

async fn local_client(dest: &Path) -> Result<Arc<Session>> {
    Session::new_with_opts(
        dest.to_path_buf(),
        SessionOptions {
            connect: Some(Config::connections()),
            dht: None,
            disable_local_service_discovery: true,
            disable_trackers: true,
            listen: Some(ListenerOptions {
                listen_addr: "127.0.0.1:0".parse()?,
                announce_port: Some(62071),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await
}

async fn download(
    mib: usize,
    piece_size: usize,
    reqq: usize,
    delay_ms: u64,
    scenario: Scenario,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let dest = root.path().join("download");
    let source = root.path().join("payload.bin");
    let payload: Vec<_> = (0..mib * MIB).map(|i| (i % 251) as u8).collect();
    fs::write(&source, &payload)?;
    let meta = create_torrent(
        &source,
        CreateTorrentOptions {
            piece_length: Some(piece_size as u32),
            ..Default::default()
        },
        &BlockingSpawner::new(2),
    )
    .await?;
    let path = root.path().join("test.torrent");
    fs::write(&path, meta.as_bytes()?)?;
    let client = local_client(&dest).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut r = inspect(client.clone(), path.display().to_string()).await?;
    r.seen_peers.push(listener.local_addr()?);
    let replacement = if scenario == Scenario::Disconnect {
        let other = TcpListener::bind("127.0.0.1:0").await?;
        r.seen_peers.push(other.local_addr()?);
        Some(other)
    } else {
        None
    };
    let h = add(
        client.clone(),
        Arc::new(r),
        dest.clone(),
        vec![0],
        true,
        false,
    )
    .await?;
    h.wait_until_initialized().await?;
    let start = Instant::now();
    client.unpause(&h).await?;
    let serve = async {
        let delay = Duration::from_millis(delay_ms);
        seed(listener, &payload, piece_size, reqq, delay, scenario).await?;
        if let Some(other) = replacement {
            seed(
                other,
                &payload,
                piece_size,
                reqq,
                delay,
                Scenario::Replacement,
            )
            .await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    timeout(Duration::from_secs(30), async {
        tokio::try_join!(serve, h.wait_until_completed())
    })
    .await??;
    let elapsed = start.elapsed().as_secs_f64();
    ensure!(h.stats().finished);
    ensure!(fs::read(dest.join("payload.bin"))? == payload);
    eprintln!(
        "{mib} MiB, {} KiB pieces, reqq {reqq}, {delay_ms} ms delay: {:.1} MiB/s verified ({elapsed:.3}s)",
        piece_size / 1024,
        mib as f64 / elapsed
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacement_peer_only_sends_missing_blocks() -> Result<()> {
    timeout(
        Duration::from_secs(3),
        download(1, MIB, 1, 0, Scenario::Disconnect),
    )
    .await
    .context("replacement peer did not finish the partial piece")?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumes_partial_piece_after_choke() -> Result<()> {
    timeout(
        Duration::from_secs(3),
        download(1, MIB, 1, 0, Scenario::Choke),
    )
    .await
    .context("peer stayed blocked after unchoke")?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retries_whole_piece_if_retained_block_is_corrupt() -> Result<()> {
    timeout(
        Duration::from_secs(3),
        download(1, MIB, 1, 0, Scenario::CorruptPartial),
    )
    .await
    .context("failed to retry damaged partial piece")?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Run with make download-test"]
async fn download_benchmark() -> Result<()> {
    download(128, 2 * MIB, 500, 0, Scenario::Normal).await?;
    download(128, 16 * 1024, 500, 0, Scenario::Normal).await?;
    download(64, 2 * MIB, 500, 80, Scenario::Normal).await?;
    download(64, 2 * MIB, 1024, 80, Scenario::Normal).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn small_queue_and_late_piece_across_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("files");
    fs::create_dir(&source)?;
    for (i, len) in [5, 32777, 13, 599_998, 255_503].into_iter().enumerate() {
        fs::write(source.join(i.to_string()), vec![i as u8 + 1; len])?;
    }
    let piece_size = 64 * 1024;
    let meta = create_torrent(
        &source,
        CreateTorrentOptions {
            piece_length: Some(piece_size as u32),
            ..Default::default()
        },
        &BlockingSpawner::new(2),
    )
    .await?;
    let path = dir.path().join("files.torrent");
    fs::write(&path, meta.as_bytes()?)?;
    let dest = dir.path().join("client");
    let client = local_client(&dest).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut r = inspect(client.clone(), path.display().to_string()).await?;
    let mut payload = Vec::new();
    let mut files = Vec::new();
    for file in r.info.iter_file_details() {
        let path = file.filename.to_pathbuf();
        payload.extend(fs::read(source.join(&path))?);
        files.push((path, file.len));
    }
    r.seen_peers.push(listener.local_addr()?);
    let h = add(
        client.clone(),
        Arc::new(r),
        dest.clone(),
        (0..files.len()).collect(),
        true,
        false,
    )
    .await?;
    h.wait_until_initialized().await?;
    client.unpause(&h).await?;
    // The usual no-work retry is five seconds. A HAVE must wake the peer sooner.
    timeout(Duration::from_secs(3), async {
        tokio::try_join!(
            seed(
                listener,
                &payload,
                piece_size,
                4,
                Duration::from_millis(5),
                Scenario::LateHave
            ),
            h.wait_until_completed(),
        )
    })
    .await??;
    let stats = h.stats();
    assert!(stats.finished);
    assert_eq!(stats.file_progress.len(), files.len());
    for ((path, length), progress) in files.iter().zip(&stats.file_progress) {
        assert_eq!(length, progress);
        assert_eq!(fs::read(dest.join(path))?, fs::read(source.join(path))?);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn optional_tracker_is_scoped_to_one_public_transfer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let client = Session::new_with_opts(
        dir.path().to_owned(),
        SessionOptions {
            dht: None,
            disable_local_service_discovery: true,
            listen: None,
            ..Default::default()
        },
    )
    .await?;
    let tracker = TcpListener::bind("127.0.0.1:0").await?;
    let url = url::Url::parse(&format!("http://{}/announce", tracker.local_addr()?))?;
    let private = dir.path().join("private.torrent");
    fs::write(&private, b"d4:infod6:lengthi1e4:name1:x12:piece lengthi16384e6:pieces20:123456789012345678907:privatei1eee")?;
    let import = async |path: &Path| -> Result<Job> {
        let r = inspect(client.clone(), path.display().to_string()).await?;
        let h = add(
            client.clone(),
            Arc::new(r),
            dir.path().join("files"),
            vec![0],
            true,
            false,
        )
        .await?;
        h.wait_until_initialized().await?;
        Ok(h)
    };
    let restricted = import(&private).await?;
    assert!(!can_add_public_tracker(&restricted));
    assert!(restricted.set_extra_tracker(Some(url.clone())).is_err());
    let source = dir.path().join("public");
    fs::write(&source, b"test")?;
    let meta = dir.path().join("public.torrent");
    create(source, meta.clone(), vec![]).await?;
    let h = import(&meta).await?;
    assert!(can_add_public_tracker(&h));
    assert_eq!(h.extra_tracker_peers(), None);
    let original = magnet(&h);
    h.set_extra_tracker(Some(url.clone()))?;
    assert!(
        timeout(Duration::from_millis(100), tracker.accept())
            .await
            .is_err()
    );
    assert_eq!(magnet(&h), original);
    client.unpause(&h).await?;
    let live = h.live().unwrap();
    let peer = TcpListener::bind("127.0.0.1:0").await?;
    let respond = async || -> Result<()> {
        let (mut socket, _) = timeout(Duration::from_secs(3), tracker.accept()).await??;
        let mut buf = [0; 4096];
        let n = socket.read(&mut buf).await?;
        ensure!(String::from_utf8_lossy(&buf[..n]).contains("info_hash="));
        let mut response = b"d8:intervali600e5:peers12:".to_vec();
        for _ in 0..2 {
            response.extend([127, 0, 0, 1]);
            response.extend(peer.local_addr()?.port().to_be_bytes());
        }
        response.push(b'e');
        socket
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    response.len()
                )
                .as_bytes(),
            )
            .await?;
        socket.write_all(&response).await?;
        timeout(Duration::from_secs(3), peer.accept()).await??;
        Ok(())
    };
    respond().await?;
    assert_eq!(h.extra_tracker_peers(), Some(1));
    h.set_extra_tracker(Some(url.clone()))?;
    assert_eq!(h.extra_tracker_peers(), Some(1));
    h.set_extra_tracker(None)?;
    assert!(Arc::ptr_eq(&live, &h.live().unwrap()));
    client.pause(&h).await?;
    client.unpause(&h).await?;
    assert!(
        timeout(Duration::from_millis(100), tracker.accept())
            .await
            .is_err()
    );
    h.set_extra_tracker(Some(url))?;
    respond().await?;
    assert_eq!(h.extra_tracker_peers(), Some(1));
    assert_eq!(restricted.extra_tracker_peers(), None);
    Ok(())
}
