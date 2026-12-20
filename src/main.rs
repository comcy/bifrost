//! Bifröst: share one mouse and keyboard between machines.

mod client;
mod inject;
mod protocol;
mod screen;
mod server;
mod tls;

use reis::event::DeviceCapability;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "usage:
  bifrost id                                      show this machine's fingerprint
  bifrost server <client-fingerprint> [listen]    default listen: 0.0.0.0:24800
  bifrost client <host:port> <server-fingerprint>";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let identity = || tls::Identity::load_or_create(&tls::Identity::config_dir()?);
    match args[..] {
        ["id"] => println!("{}", identity()?.fingerprint()),
        ["server", peer] => server::run(&identity()?, peer, "0.0.0.0:24800").await?,
        ["server", peer, listen] => server::run(&identity()?, peer, listen).await?,
        ["client", addr, peer] => client::run(&identity()?, peer, addr).await?,
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn bind_all(seat: &reis::event::Seat) {
    seat.bind_capabilities(
        DeviceCapability::Pointer
            | DeviceCapability::Keyboard
            | DeviceCapability::Button
            | DeviceCapability::Scroll,
    );
}
