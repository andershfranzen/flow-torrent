use librqbit::{DhtSessionConfig, Session, SessionOptions};
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Session::new_with_opts(
        dir.path().into(),
        SessionOptions {
            disable_local_service_discovery: true,
            dht: Some(DhtSessionConfig {
                bootstrap_addrs: None,
                persistence: None,
                port: None,
            }),
            ..Default::default()
        },
    )
    .await?;
    for i in 1..=15 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let dht = s.get_dht().unwrap();
        let d = dht.stats();
        let (good, known) = dht.responsive_nodes();
        println!(
            "{i}s  responsive {good}/{known}  IPv4 nodes {}  IPv6 nodes {}  pending requests {}",
            d.routing_table_size, d.routing_table_size_v6, d.outstanding_requests
        );
    }
    s.stop().await;
    Ok(())
}
