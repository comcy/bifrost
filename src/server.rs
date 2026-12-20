//! The machine with mouse and keyboard: captures input and sends it to one client.

use std::{os::unix::net::UnixStream, time::Duration};

use ashpd::desktop::{
    Session,
    input_capture::{
        Barrier, BarrierID, Capabilities, CreateSessionOptions, InputCapture, ReleaseOptions,
    },
};
use futures_util::StreamExt;
use reis::{
    ei::{self, button::ButtonState, keyboard::KeyState},
    event::EiEvent,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    time::{Instant, interval, sleep_until, timeout},
};

use crate::{
    Result, bind_all,
    protocol::{self, Event},
    tls,
};

/// Scroll Lock: gives mouse and keyboard back to this machine.
const KEY_RELEASE: u32 = 70;
/// Clients ping every second. Silence for this long means the client is gone.
const SILENCE: Duration = Duration::from_secs(3);
/// Until its first ping the client may still wait for its own permission dialog.
const STARTUP: Duration = Duration::from_secs(120);
// ponytail: safety net while the hotkey is new, raise or drop once it has proven itself.
const MAX_CAPTURE: Duration = Duration::from_secs(30);

pub async fn run(id: &tls::Identity, peer: &str, listen: &str) -> Result {
    let acceptor = tls::acceptor(id, peer)?;
    let listener = TcpListener::bind(listen).await?;
    println!("listening on {listen}");
    // ponytail: one client at a time, more clients need the screen layout from M2.
    loop {
        let (tcp, addr) = listener.accept().await?;
        tcp.set_nodelay(true)?;
        // Nothing is captured before the peer has proven its identity.
        match timeout(Duration::from_secs(5), acceptor.accept(tcp)).await {
            Ok(Ok(stream)) => {
                println!("{addr} connected");
                if let Err(e) = forward(stream).await {
                    println!("{addr}: {e}");
                }
                println!("{addr} disconnected, input is local again");
            }
            Ok(Err(e)) => println!("{addr} rejected: {e}"),
            Err(_) => println!("{addr} rejected: handshake timeout"),
        }
    }
}

async fn forward(stream: impl AsyncRead + AsyncWrite) -> Result {
    let portal = InputCapture::new().await?;
    let options = CreateSessionOptions::default()
        .set_capabilities(Capabilities::KEYBOARD | Capabilities::POINTER);
    let (session, _) = portal.create_session(None, options).await?;
    let result = capture(&portal, &session, stream).await;
    // Whatever happened above: a session left behind keeps mouse and keyboard captured
    // with nobody reading them. Errors here are ignored, there is nothing left to try.
    let _ = portal.release(&session, Default::default()).await;
    let _ = portal.disable(&session, Default::default()).await;
    let _ = session.close().await;
    result
}

async fn capture(
    portal: &InputCapture,
    session: &Session<InputCapture>,
    stream: impl AsyncRead + AsyncWrite,
) -> Result {
    let (mut from_client, mut to_client) = tokio::io::split(stream);
    let fd = portal.connect_to_eis(session, Default::default()).await?;
    let zones = portal
        .zones(session, Default::default())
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
    // Edges between two monitors are rejected by the compositor, that is expected.
    portal
        .set_pointer_barriers(session, &barriers, zones.zone_set(), Default::default())
        .await?
        .response()?;
    let mut activated = portal.receive_activated().await?;
    portal.enable(session, Default::default()).await?;

    let context = ei::Context::new(UnixStream::from(fd))?;
    let (connection, mut events) = context
        .handshake_tokio("bifrost", ei::handshake::ContextType::Receiver)
        .await?;
    println!("push the mouse to the right edge; Scroll Lock returns (30 s at most)");

    let mut deadline: Option<Instant> = None;
    let (mut activation, mut cursor) = (None, None);
    let mut last_heard = Instant::now();
    let mut limit = STARTUP;
    let mut ping = interval(Duration::from_secs(1));
    let mut buf = [0u8; protocol::LEN];
    loop {
        let release = tokio::select! {
            event = events.next() => {
                let event = match event.ok_or("compositor closed the capture")?? {
                    EiEvent::SeatAdded(e) => {
                        bind_all(&e.seat);
                        connection.flush()?;
                        continue;
                    }
                    EiEvent::PointerMotion(e) => Event::Motion(e.dx, e.dy),
                    EiEvent::Button(e) => Event::Button(e.button, e.state == ButtonState::Press),
                    EiEvent::KeyboardKey(e) => Event::Key(e.key, e.state == KeyState::Press),
                    EiEvent::ScrollDelta(e) => Event::Scroll(e.dx, e.dy),
                    EiEvent::ScrollDiscrete(e) => Event::Wheel(e.discrete_dx, e.discrete_dy),
                    _ => continue,
                };
                deadline.get_or_insert_with(|| Instant::now() + MAX_CAPTURE);
                match event {
                    // The hotkey itself stays on this machine.
                    Event::Key(KEY_RELEASE, _) => event == Event::Key(KEY_RELEASE, true),
                    _ => {
                        send(&mut to_client, event).await?;
                        false
                    }
                }
            }
            signal = activated.next() => {
                let signal = signal.ok_or("portal closed")?;
                activation = signal.activation_id();
                cursor = signal.cursor_position();
                deadline = Some(Instant::now() + MAX_CAPTURE);
                false
            }
            // The client only sends pings: any bytes are a sign of life, none means it is gone.
            n = from_client.read(&mut buf) => {
                if n? == 0 {
                    break;
                }
                last_heard = Instant::now();
                limit = SILENCE;
                false
            }
            _ = ping.tick() => {
                if last_heard.elapsed() > limit {
                    return Err("client went silent".into());
                }
                send(&mut to_client, Event::Ping).await?;
                false
            }
            _ = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => true,
        };
        if release {
            // Tell the client first, so it lets go of held keys and buttons.
            send(&mut to_client, Event::Leave).await?;
            // Put the cursor a bit inside the edge so it does not re-trigger at once.
            let position = cursor.map(|(x, y)| (f64::from(x) - 10.0, f64::from(y)));
            let options = ReleaseOptions::default()
                .set_activation_id(activation)
                .set_cursor_position(position);
            portal.release(session, options).await?;
            deadline = None;
        }
    }
    Ok(())
}

/// A stalled client must not keep our input captured, hence the timeout.
async fn send(to_client: &mut (impl AsyncWrite + Unpin), event: Event) -> Result {
    timeout(Duration::from_secs(1), async {
        to_client.write_all(&event.encode()).await?;
        to_client.flush().await
    })
    .await??;
    Ok(())
}
