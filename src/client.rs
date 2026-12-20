//! The controlled machine. Step 1a: dry run, events are printed, not injected.

use tokio::{io::AsyncReadExt, net::TcpStream};
use tokio_rustls::rustls::pki_types::ServerName;

use crate::{
    Result,
    protocol::{self, Event},
    tls,
};

pub async fn run(id: &tls::Identity, peer: &str, addr: &str) -> Result {
    let tcp = TcpStream::connect(addr).await?;
    tcp.set_nodelay(true)?;
    // The name is irrelevant, the certificate is checked by fingerprint.
    let name = ServerName::try_from("bifrost")?;
    let mut stream = tls::connector(id, peer)?.connect(name, tcp).await?;
    // In TLS 1.3 the server checks our certificate after this point, so it may still reject us.
    println!("server {addr} verified, waiting for events (dry run)");

    let mut message = [0; protocol::LEN];
    loop {
        stream.read_exact(&mut message).await?;
        match Event::decode(message).ok_or("unknown message from server")? {
            // Do not print key codes: a password could end up in a log.
            Event::Key(_, pressed) => println!("key pressed={pressed}"),
            event => println!("{event:?}"),
        }
    }
}
