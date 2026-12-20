//! M0 spike: prove that input can be captured and injected on Wayland via the XDG portals.

use std::{os::unix::net::UnixStream, time::Duration};

use ashpd::desktop::{
    input_capture::{Barrier, BarrierID, Capabilities, CreateSessionOptions, InputCapture},
    remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions},
};
use futures_util::StreamExt;
use reis::{
    ei,
    event::{DeviceCapability, EiEvent},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const KEY_ESC: u32 = 1;
const KEY_LEFTSHIFT: u32 = 42;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result {
    match std::env::args().nth(1).as_deref() {
        // Hard time limit: capture grabs keyboard and mouse, exiting always gives them back.
        Some("capture") => tokio::time::timeout(Duration::from_secs(30), capture())
            .await
            .unwrap_or(Ok(())),
        Some("inject") => tokio::time::timeout(Duration::from_secs(60), inject()).await?,
        _ => Err("usage: bifrost capture|inject".into()),
    }
}

fn bind_all(seat: &reis::event::Seat) {
    seat.bind_capabilities(
        DeviceCapability::Pointer
            | DeviceCapability::Keyboard
            | DeviceCapability::Button
            | DeviceCapability::Scroll,
    );
}

/// Push the mouse against the right screen edge, then events get printed here.
async fn capture() -> Result {
    let portal = InputCapture::new().await?;
    let options = CreateSessionOptions::default()
        .set_capabilities(Capabilities::KEYBOARD | Capabilities::POINTER);
    let (session, _) = portal.create_session(None, options).await?;
    let fd = portal.connect_to_eis(&session, Default::default()).await?;

    let zones = portal
        .zones(&session, Default::default())
        .await?
        .response()?;
    let barriers: Vec<Barrier> = zones
        .regions()
        .iter()
        .zip(1..)
        .map(|(r, id)| {
            let (x, y) = (r.x_offset() + r.width() as i32, r.y_offset());
            let id = BarrierID::new(id).expect("ids start at 1");
            Barrier::new(id, (x, y, x, y + r.height() as i32 - 1))
        })
        .collect();
    let response = portal
        .set_pointer_barriers(&session, &barriers, zones.zone_set(), Default::default())
        .await?
        .response()?;
    // Edges between two monitors are rejected, that is expected.
    println!("zones: {:?}", zones.regions());
    println!("rejected barriers: {:?}", response.failed_barriers());
    portal.enable(&session, Default::default()).await?;

    let context = ei::Context::new(UnixStream::from(fd))?;
    let (connection, mut events) = context
        .handshake_tokio("bifrost", ei::handshake::ContextType::Receiver)
        .await?;
    println!("Ready. Push mouse to the right edge. Esc or 30 s ends.");

    while let Some(event) = events.next().await {
        match event? {
            EiEvent::SeatAdded(e) => {
                bind_all(&e.seat);
                connection.flush()?;
            }
            EiEvent::PointerMotion(e) => println!("motion {} {}", e.dx, e.dy),
            EiEvent::Button(e) => println!("button {} {:?}", e.button, e.state),
            EiEvent::ScrollDelta(e) => println!("scroll {} {}", e.dx, e.dy),
            EiEvent::ScrollDiscrete(e) => println!("wheel {} {}", e.discrete_dx, e.discrete_dy),
            // Do not print which keys were typed: a password could end up in a log.
            EiEvent::KeyboardKey(e) if e.key == KEY_ESC => break,
            EiEvent::KeyboardKey(e) => println!("key {:?}", e.state),
            _ => {}
        }
    }
    Ok(())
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
