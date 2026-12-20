//! Bifröst: share one mouse and keyboard between machines.

mod client;
mod protocol;
mod server;
mod tls;

use std::{os::unix::net::UnixStream, time::Duration};

use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use futures_util::StreamExt;
use reis::{
    ei,
    event::{DeviceCapability, EiEvent},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const KEY_LEFTSHIFT: u32 = 42;
const USAGE: &str = "usage:
  bifrost id                                      show this machine's fingerprint
  bifrost server <client-fingerprint> [listen]    default listen: 0.0.0.0:24800
  bifrost client <host:port> <server-fingerprint>
  bifrost inject                                  injection self-test";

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
        ["inject"] => tokio::time::timeout(Duration::from_secs(60), inject()).await??,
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

/// Moves the pointer in a square and taps Left Shift (types nothing).
async fn inject() -> Result {
    let portal = RemoteDesktop::new().await?;
    let session = portal.create_session(Default::default()).await?;
    let options =
        SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD | DeviceType::POINTER);
    portal.select_devices(&session, options).await?.response()?;
    portal
        .start(&session, None, Default::default())
        .await?
        .response()?;
    let fd = portal.connect_to_eis(&session, Default::default()).await?;

    let context = ei::Context::new(UnixStream::from(fd))?;
    let (connection, mut events) = context
        .handshake_tokio("bifrost", ei::handshake::ContextType::Sender)
        .await?;

    let (mut pointer, mut keyboard) = (None, None);
    while let Some(event) = events.next().await {
        match event? {
            EiEvent::SeatAdded(e) => bind_all(&e.seat),
            EiEvent::DeviceResumed(e) => {
                if let Some(p) = e.device.interface::<ei::Pointer>() {
                    pointer = Some((e.device.clone(), p));
                }
                if let Some(k) = e.device.interface::<ei::Keyboard>() {
                    keyboard = Some((e.device.clone(), k));
                }
            }
            _ => {}
        }
        connection.flush()?;
        if pointer.is_some() && keyboard.is_some() {
            break;
        }
    }
    let (Some((pdev, pointer)), Some((kdev, keyboard))) = (pointer, keyboard) else {
        return Err("compositor offered no pointer/keyboard".into());
    };

    let serial = connection.serial();
    // Frame timestamps only need to increase monotonically for this spike.
    let start = std::time::Instant::now();
    let now = || start.elapsed().as_micros() as u64;

    pdev.device().start_emulating(serial, 1);
    for (dx, dy) in [(10.0, 0.0), (0.0, 10.0), (-10.0, 0.0), (0.0, -10.0)] {
        for _ in 0..30 {
            pointer.motion_relative(dx, dy);
            pdev.device().frame(serial, now());
            connection.flush()?;
            tokio::time::sleep(Duration::from_millis(16)).await;
        }
    }
    pdev.device().stop_emulating(serial);

    kdev.device().start_emulating(serial, 2);
    for state in [
        ei::keyboard::KeyState::Press,
        ei::keyboard::KeyState::Released,
    ] {
        keyboard.key(KEY_LEFTSHIFT, state);
        kdev.device().frame(serial, now());
    }
    kdev.device().stop_emulating(serial);
    connection.flush()?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    println!("injected: square mouse path + Left Shift");
    Ok(())
}
