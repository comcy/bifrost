//! The controlled machine: receives events from the server and types them.

use std::time::Duration;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
    time::{interval, timeout},
};
use tokio_rustls::rustls::pki_types::ServerName;

use crate::{
    Result,
    inject::Injector,
    protocol::{self, Event},
    tls,
};

/// The server pings every second. Silence for this long means it is gone.
const SILENCE: Duration = Duration::from_secs(3);
/// Until the first message the server may still wait for its own permission dialog.
const STARTUP: Duration = Duration::from_secs(120);

pub async fn run(id: &tls::Identity, peer: &str, addr: &str) -> Result {
    let tcp = TcpStream::connect(addr).await?;
    tcp.set_nodelay(true)?;
    // The name is irrelevant, the certificate is checked by fingerprint.
    let name = ServerName::try_from("bifrost")?;
    let stream = tls::connector(id, peer)?.connect(name, tcp).await?;
    // In TLS 1.3 the server checks our certificate after this point, so it may still reject us.
    println!("server {addr} verified, asking for permission to inject input");
    let mut injector = Injector::connect().await?;
    println!("ready, waiting for the server to take over the mouse");

    let (mut reader, mut writer) = tokio::io::split(stream);
    // Own task because `read_exact` must not be cancelled half way through a message.
    let (tx, mut rx) = mpsc::channel(256);
    tokio::spawn(async move {
        let mut message = [0; protocol::LEN];
        let mut limit = STARTUP;
        loop {
            let result = match timeout(limit, reader.read_exact(&mut message)).await {
                Err(_) => Err("server went silent".into()),
                Ok(Err(e)) => Err(e.to_string()),
                Ok(Ok(_)) => Event::decode(message).ok_or_else(|| "unknown message".to_string()),
            };
            limit = SILENCE;
            let failed = result.is_err();
            if tx.send(result).await.is_err() || failed {
                break;
            }
        }
    });

    let mut ping = interval(Duration::from_secs(1));
    let result: Result = async {
        loop {
            tokio::select! {
                message = rx.recv() => {
                    if let Some(reply) = injector.apply(message.ok_or("reader stopped")??)? {
                        writer.write_all(&reply.encode()).await?;
                        writer.flush().await?;
                    }
                }
                done = injector.pump() => done?,
                _ = ping.tick() => {
                    writer.write_all(&Event::Ping.encode()).await?;
                    writer.flush().await?;
                }
            }
        }
    }
    .await;
    injector.release_all();
    result
}
