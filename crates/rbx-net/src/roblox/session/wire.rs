//! The shared RakNet driver behind the client and server sessions.

use std::collections::VecDeque;

use rbx_raknet::{Address, Clock, Config, Event, Output, Reliability, Session, State};

use crate::roblox::error::Error;
use crate::roblox::rtcio::RtcioClientWire;
use crate::roblox::transport::Transport;

#[derive(Debug, Clone, Copy)]
struct FixedClock(u64);

impl Clock for FixedClock {
    fn now_millis(&self) -> u64 {
        self.0
    }
}

/// One RakNet session plus its datagram transport.
///
/// Every operation pushes RakNet events into `pending`; the owning session
/// drains them after it has finished moving bytes. That way a `send` that
/// happens to detect a timeout during its internal pump cannot swallow the
/// disconnect event.
pub(crate) struct Wire {
    session: Session,
    transport: Box<dyn Transport>,
    is_client: bool,
    server: Option<Address>,
    peer: Option<Address>,
    started: bool,
    pending: VecDeque<Event>,
}

impl Wire {
    pub(crate) fn client(
        config: Config,
        client_guid: u64,
        server: Address,
        transport: Box<dyn Transport>,
    ) -> Self {
        Self {
            session: Session::new_client(config, client_guid, server),
            transport,
            is_client: true,
            server: Some(server),
            peer: None,
            started: false,
            pending: VecDeque::new(),
        }
    }

    pub(crate) fn server(config: Config, server_guid: u64, transport: Box<dyn Transport>) -> Self {
        Self {
            session: Session::new_server(config, server_guid),
            transport,
            is_client: false,
            server: None,
            peer: None,
            started: false,
            pending: VecDeque::new(),
        }
    }

    pub(crate) fn state(&self) -> State {
        self.session.state()
    }

    pub(crate) fn mtu(&self) -> Option<u16> {
        self.session.mtu()
    }

    pub(crate) fn take_events(&mut self) -> Vec<Event> {
        self.pending.drain(..).collect()
    }

    /// Starts the client handshake. Idempotent.
    pub(crate) fn start(&mut self, now_ms: u64) -> Result<(), Error> {
        if self.started {
            return Ok(());
        }
        let output = self.session.start(&FixedClock(now_ms))?;
        self.started = true;
        self.pump_output(now_ms, output, None)
    }

    /// Drains every datagram the transport currently holds.
    pub(crate) fn receive(&mut self, now_ms: u64) -> Result<(), Error> {
        if self.session.state() == State::Closing {
            return Ok(());
        }
        while let Some(incoming) = self.transport.receive(now_ms)? {
            if !self.accepts(incoming.from) {
                continue;
            }
            if !self.is_client && self.peer.is_none() {
                self.peer = Some(incoming.from);
            }
            let output =
                self.session
                    .receive(&FixedClock(now_ms), &incoming.bytes, incoming.from)?;
            self.pump_output(now_ms, output, Some(incoming.from))?;
            if self.session.state() == State::Closing {
                break;
            }
        }
        Ok(())
    }

    /// Runs RakNet timers (retransmission, keepalive, timeout).
    pub(crate) fn poll(&mut self, now_ms: u64) -> Result<(), Error> {
        if self.session.state() == State::Closing {
            return Ok(());
        }
        let output = self.session.poll(&FixedClock(now_ms))?;
        let destination = if output.datagrams.is_empty() {
            None
        } else {
            Some(self.destination()?)
        };
        self.pump_output(now_ms, output, destination)
    }

    /// Queues one unreliable application message and pumps it.
    ///
    /// Physics (`0x85`) is exempt from reliable acknowledgement
    /// (application spec section 12.3), so its sender uses this path.
    pub(crate) fn send_unreliable(&mut self, now_ms: u64, payload: &[u8]) -> Result<(), Error> {
        if !self.session.is_connected() {
            return Err(Error::State(
                "application messages require a connected session",
            ));
        }
        self.session
            .send(Reliability::Unreliable, 0, payload.to_vec())?;
        self.poll(now_ms)
    }

    /// Queues one reliable-ordered application message and pumps it.
    pub(crate) fn send(&mut self, now_ms: u64, payload: &[u8]) -> Result<(), Error> {
        if !self.session.is_connected() {
            return Err(Error::State(
                "application messages require a connected session",
            ));
        }
        self.session
            .send(Reliability::ReliableOrdered, 0, payload.to_vec())?;
        self.poll(now_ms)
    }

    /// Sends the RakNet disconnect and pumps its datagram.
    pub(crate) fn close(&mut self, now_ms: u64, reason: Option<i32>) -> Result<(), Error> {
        let output = self.session.close(reason);
        let destination = if output.datagrams.is_empty() {
            None
        } else {
            Some(self.destination()?)
        };
        self.pump_output(now_ms, output, destination)
    }

    fn destination(&self) -> Result<Address, Error> {
        if self.is_client {
            self.server
                .ok_or(Error::State("client session has no server address"))
        } else {
            self.peer
                .ok_or(Error::State("server session has not seen a datagram"))
        }
    }

    fn accepts(&self, from: Address) -> bool {
        if self.is_client {
            self.server == Some(from)
        } else {
            self.peer.is_none() || self.peer == Some(from)
        }
    }

    fn pump_output(
        &mut self,
        now_ms: u64,
        output: Output,
        destination: Option<Address>,
    ) -> Result<(), Error> {
        if !output.datagrams.is_empty() {
            let to = match destination {
                Some(address) => address,
                None => self.destination()?,
            };
            for datagram in output.datagrams {
                self.transport.send(now_ms, to, &datagram)?;
            }
        }
        self.pending.extend(output.events);
        Ok(())
    }
}

/// The client session's transport driver.
///
/// The RakNet variant owns the UDP session; the RtcIo variant owns a QUIC
/// connection carrying `Replication` channel messages (`docs/spec/rtcio-app.md`
/// §8). Both expose the same operations so the join state machine above is
/// transport-agnostic.
pub(crate) enum ClientWire {
    /// RakNet over a datagram transport.
    RakNet(Box<Wire>),
    /// RtcIo reliable channel messages over QUIC.
    Rtcio(Box<RtcioClientWire>),
}

impl ClientWire {
    /// Wraps one RakNet session.
    pub(crate) fn raknet(wire: Wire) -> Self {
        Self::RakNet(Box::new(wire))
    }

    /// Wraps one RtcIo message wire.
    pub(crate) fn rtcio(wire: RtcioClientWire) -> Self {
        Self::Rtcio(Box::new(wire))
    }

    pub(crate) fn state(&self) -> State {
        match self {
            Self::RakNet(wire) => wire.state(),
            Self::Rtcio(wire) => wire.state(),
        }
    }

    pub(crate) fn mtu(&self) -> Option<u16> {
        match self {
            Self::RakNet(wire) => wire.mtu(),
            Self::Rtcio(wire) => wire.mtu(),
        }
    }

    pub(crate) fn take_events(&mut self) -> Vec<Event> {
        match self {
            Self::RakNet(wire) => wire.take_events(),
            Self::Rtcio(wire) => wire.take_events(),
        }
    }

    /// Application packets the RtcIo wire delivered; zero on the RakNet path.
    pub(crate) fn received_messages(&self) -> u64 {
        match self {
            Self::RakNet(_) => 0,
            Self::Rtcio(wire) => wire.received_messages(),
        }
    }

    pub(crate) fn start(&mut self, now_ms: u64) -> Result<(), Error> {
        match self {
            Self::RakNet(wire) => wire.start(now_ms),
            Self::Rtcio(wire) => {
                wire.start();
                Ok(())
            }
        }
    }

    pub(crate) fn receive(&mut self, now_ms: u64) -> Result<(), Error> {
        match self {
            Self::RakNet(wire) => wire.receive(now_ms),
            Self::Rtcio(wire) => wire.receive().map_err(Error::Transport),
        }
    }

    pub(crate) fn poll(&mut self, now_ms: u64) -> Result<(), Error> {
        match self {
            Self::RakNet(wire) => wire.poll(now_ms),
            Self::Rtcio(wire) => {
                wire.poll();
                Ok(())
            }
        }
    }

    pub(crate) fn send_unreliable(&mut self, now_ms: u64, payload: &[u8]) -> Result<(), Error> {
        match self {
            Self::RakNet(wire) => wire.send_unreliable(now_ms, payload),
            Self::Rtcio(wire) => wire.send_unreliable(payload).map_err(Error::Transport),
        }
    }

    pub(crate) fn send(&mut self, now_ms: u64, payload: &[u8]) -> Result<(), Error> {
        match self {
            Self::RakNet(wire) => wire.send(now_ms, payload),
            Self::Rtcio(wire) => wire.send(payload).map_err(Error::Transport),
        }
    }

    pub(crate) fn close(&mut self, now_ms: u64, reason: Option<i32>) -> Result<(), Error> {
        match self {
            Self::RakNet(wire) => wire.close(now_ms, reason),
            Self::Rtcio(wire) => {
                wire.close(reason);
                Ok(())
            }
        }
    }
}

impl std::fmt::Debug for ClientWire {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RakNet(wire) => formatter.debug_tuple("RakNet").field(wire).finish(),
            Self::Rtcio(wire) => formatter.debug_tuple("Rtcio").field(wire).finish(),
        }
    }
}

impl std::fmt::Debug for Wire {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Wire")
            .field("role", &if self.is_client { "client" } else { "server" })
            .field("state", &self.session.state())
            .field("started", &self.started)
            .finish()
    }
}
