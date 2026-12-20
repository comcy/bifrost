//! Types events into this machine through the RemoteDesktop portal (libei).

use std::{collections::HashSet, os::unix::net::UnixStream, time::Instant};

use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use futures_util::StreamExt;
use reis::{
    ei::{self, button::ButtonState, keyboard::KeyState},
    event::{Connection, Device, DeviceCapability, EiEvent},
    tokio::EiConvertEventStream,
};

use crate::{
    Result,
    protocol::Event,
    screen::{Bounds, Tracker},
};

/// Keys and buttons currently pressed on behalf of the server.
#[derive(Default)]
struct Held {
    keys: HashSet<u32>,
    buttons: HashSet<u32>,
}

impl Held {
    fn set(set: &mut HashSet<u32>, code: u32, pressed: bool) {
        if pressed {
            set.insert(code);
        } else {
            set.remove(&code);
        }
    }

    fn drain(&mut self) -> (Vec<u32>, Vec<u32>) {
        (self.keys.drain().collect(), self.buttons.drain().collect())
    }
}

pub struct Injector {
    connection: Connection,
    events: EiConvertEventStream,
    devices: Vec<Device>,
    held: Held,
    /// Only available if the compositor offers an absolute pointer, which tells us the screen size.
    tracker: Option<Tracker>,
    sequence: u32,
    start: Instant,
    // Keeps the portal session (and with it the permission) alive.
    _session: ashpd::desktop::Session<RemoteDesktop>,
}

impl Injector {
    pub async fn connect() -> Result<Self> {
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
        let (connection, events) = context
            .handshake_tokio("bifrost", ei::handshake::ContextType::Sender)
            .await?;
        Ok(Injector {
            connection,
            events,
            devices: Vec::new(),
            held: Held::default(),
            tracker: None,
            sequence: 0,
            start: Instant::now(),
            _session: session,
        })
    }

    /// Handles one message from the compositor. Must be polled all the time, it answers pings.
    pub async fn pump(&mut self) -> Result {
        match self
            .events
            .next()
            .await
            .ok_or("compositor closed the connection")??
        {
            EiEvent::SeatAdded(e) => e.seat.bind_capabilities(
                DeviceCapability::Pointer
                    | DeviceCapability::PointerAbsolute
                    | DeviceCapability::Keyboard
                    | DeviceCapability::Button
                    | DeviceCapability::Scroll,
            ),
            EiEvent::DeviceResumed(e) => {
                e.device
                    .device()
                    .start_emulating(self.connection.serial(), self.sequence);
                self.sequence += 1;
                if self.tracker.is_none() && e.device.interface::<ei::PointerAbsolute>().is_some() {
                    let regions = e.device.regions().iter();
                    let rects = regions.map(|r| (r.x as i32, r.y as i32, r.width, r.height));
                    self.tracker = Bounds::union(rects).map(Tracker::new);
                }
                self.devices.push(e.device);
            }
            EiEvent::DevicePaused(e) => self.devices.retain(|d| *d != e.device),
            EiEvent::DeviceRemoved(e) => self.devices.retain(|d| *d != e.device),
            EiEvent::Disconnected(_) => return Err("compositor disconnected us".into()),
            _ => {}
        }
        self.connection.flush()?;
        Ok(())
    }

    /// Types one event. Returns a message for the server if the pointer left through the left edge.
    pub fn apply(&mut self, event: Event) -> Result<Option<Event>> {
        let mut reply = None;
        match event {
            Event::Motion(x, y) => {
                reply = self
                    .tracker
                    .as_mut()
                    .and_then(|t| t.moved(x, y))
                    .map(Event::Return);
                self.send::<ei::Pointer>(|p| p.motion_relative(x, y));
            }
            Event::Enter(ratio) => {
                if let Some((x, y)) = self.tracker.as_mut().map(|t| t.enter(ratio)) {
                    self.send::<ei::PointerAbsolute>(|p| p.motion_absolute(x, y));
                } else {
                    eprintln!(
                        "no absolute pointer offered: no way back via the edge, use Scroll Lock"
                    );
                }
            }
            Event::Button(code, pressed) => {
                Held::set(&mut self.held.buttons, code, pressed);
                self.send::<ei::Button>(|b| b.button(code, button_state(pressed)));
            }
            Event::Key(code, pressed) => {
                Held::set(&mut self.held.keys, code, pressed);
                self.send::<ei::Keyboard>(|k| k.key(code, key_state(pressed)));
            }
            Event::Scroll(x, y) => self.send::<ei::Scroll>(|s| s.scroll(x, y)),
            Event::Wheel(x, y) => self.send::<ei::Scroll>(|s| s.scroll_discrete(x, y)),
            Event::Leave => {
                if let Some(t) = self.tracker.as_mut() {
                    t.leave();
                }
                self.release_all();
            }
            Event::Ping | Event::Return(_) => {}
        }
        self.connection.flush()?;
        Ok(reply)
    }

    /// Lets go of everything the server pressed, so no key stays stuck after it leaves or dies.
    pub fn release_all(&mut self) {
        let (keys, buttons) = self.held.drain();
        for code in keys {
            self.send::<ei::Keyboard>(|k| k.key(code, key_state(false)));
        }
        for code in buttons {
            self.send::<ei::Button>(|b| b.button(code, button_state(false)));
        }
        let _ = self.connection.flush();
    }

    /// Calls `f` on the device that offers interface `T`, then closes the frame.
    /// Silently does nothing if the compositor gave us no such device.
    fn send<T: ei::Interface>(&self, f: impl FnOnce(&T)) {
        if let Some((device, interface)) = self
            .devices
            .iter()
            .find_map(|d| d.interface::<T>().map(|i| (d, i)))
        {
            f(&interface);
            let micros = self.start.elapsed().as_micros() as u64;
            device.device().frame(self.connection.serial(), micros);
        }
    }
}

fn key_state(pressed: bool) -> KeyState {
    if pressed {
        KeyState::Press
    } else {
        KeyState::Released
    }
}

fn button_state(pressed: bool) -> ButtonState {
    if pressed {
        ButtonState::Press
    } else {
        ButtonState::Released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_tracks_what_is_still_down() {
        let mut held = Held::default();
        Held::set(&mut held.keys, 30, true);
        Held::set(&mut held.keys, 42, true);
        Held::set(&mut held.keys, 30, false);
        Held::set(&mut held.buttons, 272, true);
        let (keys, buttons) = held.drain();
        assert_eq!((keys, buttons), (vec![42], vec![272]));
        assert!(held.drain() == (vec![], vec![]));
    }
}
