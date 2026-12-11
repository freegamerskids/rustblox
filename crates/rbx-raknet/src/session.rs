//! The connection state machine, retransmission, congestion pacing, keepalives
//! and application dispatch.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::Limits;
use crate::address::Address;
use crate::datagram::{
    self, AckNak, AckRecord, Datagram, DatagramFlags, Frame, Reliability, SEQUENCE_MASK,
    SplitHeader, coalesce_records, sequence_after, sequence_distance,
};
use crate::error::{Error, Result};
use crate::link::Clock;
use crate::offline::{
    self, ConnectionRequest, ConnectionRequestAccepted, MtuDiscovery, NewIncomingConnection,
    OfflinePacket, OfflineProfile, OpenConnectionReply1, OpenConnectionReply2,
    OpenConnectionRequest2, Rejection, UnconnectedPong,
};
use crate::reliable::{IncomingMessage, OrderingState, Reassembler, ReliableWindow};
use crate::roblox;

/// Largest congestion window the endpoint grows to.
const MAX_CONGESTION_WINDOW: usize = 4 * 1024 * 1024;
/// Largest number of datagrams one poll emits before the caller must call again.
const MAX_DATAGRAMS_PER_POLL: usize = 256;
/// Recent datagram sequences remembered for duplicate detection.
const RECENT_DATAGRAMS: usize = 4096;
/// Missing datagrams NAKed per gap and per hole before falling back to the RTO.
const MAX_NAK_HOLES: u32 = 4;
const MAX_NAK_ROUNDS: u8 = 2;
/// Upper bound on remembered NAK holes, so a long session with permanent
/// losses cannot grow the map without bound.
const MAX_NAK_STATE: usize = 1024;

/// Which side of the connection this endpoint is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Sends the open-connection requests and the join.
    Client,
    /// Answers open-connection requests and accepts the join.
    Server,
}

/// The transport state machine's collapsed states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// No handshake in progress.
    Disconnected,
    /// Any part of the offline handshake is in progress.
    Connecting,
    /// The connection is established; application messages flow.
    Connected,
    /// A local or remote close was recorded.
    Closing,
}

/// Server-side admission policy.
#[derive(Debug, Clone, Default)]
pub struct ServerPolicy {
    /// When set, every open-connection request is rejected with this message.
    pub reject: Option<Rejection>,
    /// When set, the Connection Request password must equal these bytes.
    pub required_password: Option<Vec<u8>>,
}

/// Tunables for one session.
#[derive(Debug, Clone)]
pub struct Config {
    /// Decoder policy limits.
    pub limits: Limits,
    /// Offline ID generation used to emit messages; decoders accept both when
    /// this is [`OfflineProfile::Dual`].
    pub profile: OfflineProfile,
    /// Largest MTU this side accepts.
    pub maximum_mtu: u16,
    /// RakNet protocol version carried in OCR1.
    pub protocol_version: u8,
    /// Roblox `supported_version` carried in OCR2/Reply2 (candidate 36).
    pub supported_version: u32,
    /// Roblox capability bitmap (default `CapabilityRoblox`).
    pub capabilities: u64,
    /// Product password sent in Connection Request.
    pub password: Vec<u8>,
    /// Server admission policy.
    pub server: ServerPolicy,
    /// Opaque server advertisement string answered to unconnected pings.
    pub server_id: Vec<u8>,
    /// Declare the connection lost after this long without a valid datagram.
    pub connection_timeout_ms: u64,
    /// Connected-ping interval.
    pub ping_interval_ms: u64,
    /// OCR1 retry interval.
    pub ocr1_retry_ms: u64,
    /// Sends per MTU candidate before falling back.
    pub ocr1_attempts_per_mtu: u32,
    /// Timeout for OCR2/Connection-Request accepted exchanges.
    pub handshake_timeout_ms: u64,
    /// Initial retransmission timeout.
    pub initial_rto_ms: u64,
    /// Maximum retransmission timeout.
    pub max_rto_ms: u64,
    /// ACK batching delay; zero sends ACKs on the next poll.
    pub ack_delay_ms: u64,
    /// Largest queued application bytes before `send` fails.
    pub max_send_queue_bytes: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            limits: Limits::DEFAULT,
            profile: OfflineProfile::Current,
            maximum_mtu: 1200,
            protocol_version: offline::RAKNET_PROTOCOL_VERSION,
            supported_version: 36,
            capabilities: 0x2CFE,
            password: offline::PLAYER_PASSWORD.to_vec(),
            server: ServerPolicy::default(),
            server_id: b"rustblox".to_vec(),
            connection_timeout_ms: 10_000,
            ping_interval_ms: 5_000,
            ocr1_retry_ms: 500,
            ocr1_attempts_per_mtu: 12,
            handshake_timeout_ms: 10_000,
            initial_rto_ms: 2_000,
            max_rto_ms: 2_000,
            ack_delay_ms: 0,
            max_send_queue_bytes: 8 * 1024 * 1024,
        }
    }
}

/// Why a session stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisconnectReason {
    /// The local side closed.
    Local {
        /// Optional Roblox reason code sent in `0x15`.
        reason: Option<i32>,
    },
    /// The peer sent `0x15`.
    Remote {
        /// Optional Roblox reason code.
        reason: Option<i32>,
    },
    /// No valid datagram arrived within the configured timeout.
    Timeout,
    /// The offline handshake failed.
    HandshakeFailed(&'static str),
    /// The peer rejected the connection.
    Rejected(Rejection),
    /// The peer's RakNet protocol version differs.
    IncompatibleProtocol {
        /// The server's advertised version.
        server_version: u8,
    },
}

/// An event produced by a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The transport connection is established.
    Connected,
    /// A complete application message was delivered in order.
    Message {
        /// The frame or split message's reliability class.
        reliability: Reliability,
        /// The ordering channel.
        channel: u8,
        /// Opaque message bytes, starting with the application message ID.
        payload: Vec<u8>,
    },
    /// A connected pong arrived.
    Ping {
        /// Round-trip time derived from the echoed timestamp, saturating at zero.
        rtt_ms: u64,
    },
    /// The session closed.
    Disconnected(DisconnectReason),
}

/// Datagrams to send and events produced by one session operation.
#[derive(Debug, Default)]
pub struct Output {
    /// UDP payloads to hand to the socket layer.
    pub datagrams: Vec<Vec<u8>>,
    /// Delivered events, in order.
    pub events: Vec<Event>,
}

impl Output {
    fn push_datagram(&mut self, datagram: Vec<u8>) {
        if !datagram.is_empty() {
            self.datagrams.push(datagram);
        }
    }
}

#[derive(Debug)]
enum Handshake {
    Idle,
    ClientOcr1 {
        discovery: MtuDiscovery,
        last_sent_ms: u64,
    },
    ClientOcr2 {
        attempts: u32,
        last_sent_ms: u64,
    },
    ClientAwaitAccepted {
        attempts: u32,
        last_sent_ms: u64,
    },
    ServerAwaitOcr2,
    ServerAwaitRequest,
    ServerAwaitIncoming,
    Established,
}

enum HandshakeAction {
    Send(Vec<u8>),
    Fail(&'static str),
}

/// One encoder-side message waiting to be framed and sent.
#[derive(Debug, Clone)]
struct OutgoingFrame {
    reliability: Reliability,
    channel: u8,
    sequencing_index: u32,
    ordering_index: u32,
    split: Option<SplitHeader>,
    payload: Vec<u8>,
}

/// One reliable frame retained for retransmission until acknowledged.
#[derive(Debug, Clone)]
struct SentFrame {
    reliability: Reliability,
    channel: u8,
    sequencing_index: u32,
    ordering_index: u32,
    split: Option<SplitHeader>,
    payload: Vec<u8>,
    retries: u32,
}

#[derive(Debug)]
struct Outstanding {
    sent_ms: u64,
    deadline_ms: u64,
    frame: SentFrame,
}

struct FrameParts {
    reliability: Reliability,
    channel: u8,
    sequencing_index: u32,
    ordering_index: u32,
    split: Option<SplitHeader>,
    payload: Vec<u8>,
    retries: u32,
}

/// The reliability, ordering, split and acknowledgement engine for one peer.
///
/// It is independent of the offline handshake and of the application layer;
/// [`Session`] wires all three together.
#[derive(Debug)]
pub struct ReliabilityEndpoint {
    limits: Limits,
    mtu: u16,
    datagram_overhead: usize,
    next_datagram_sequence: u32,
    next_reliable_index: u32,
    next_ordering: [u32; 32],
    next_sequencing: [u32; 32],
    next_split_id: u16,
    send_queue: VecDeque<OutgoingFrame>,
    send_queue_bytes: usize,
    retransmit: VecDeque<SentFrame>,
    outstanding: BTreeMap<u32, Outstanding>,
    reliable_window: ReliableWindow,
    ordering: OrderingState,
    reassembler: Reassembler,
    ack_pending: BTreeSet<u32>,
    ack_due_ms: Option<u64>,
    ack_delay_ms: u64,
    nak_pending: BTreeSet<u32>,
    recent_datagrams: BTreeSet<u32>,
    highest_datagram: Option<u32>,
    nak_rounds: BTreeMap<u32, u8>,
    srtt: Option<f64>,
    rttvar: f64,
    rto_ms: u64,
    max_rto_ms: u64,
    cwnd: usize,
    ssthresh: usize,
    in_flight: usize,
    max_send_queue_bytes: usize,
}

impl ReliabilityEndpoint {
    /// Creates an endpoint for a negotiated MTU.
    pub fn new(
        mtu: u16,
        limits: Limits,
        initial_rto_ms: u64,
        max_rto_ms: u64,
        ack_delay_ms: u64,
        max_send_queue_bytes: usize,
    ) -> Result<Self> {
        if mtu < offline::MIN_MTU {
            return Err(Error::Malformed("MTU below 576 bytes"));
        }
        let payload = usize::from(mtu) - offline::IPV4_OVERHEAD as usize;
        Ok(Self {
            limits,
            mtu,
            datagram_overhead: offline::IPV4_OVERHEAD as usize,
            next_datagram_sequence: 0,
            next_reliable_index: 0,
            next_ordering: [0; 32],
            next_sequencing: [0; 32],
            next_split_id: 0,
            send_queue: VecDeque::new(),
            send_queue_bytes: 0,
            retransmit: VecDeque::new(),
            outstanding: BTreeMap::new(),
            reliable_window: ReliableWindow::new(),
            ordering: OrderingState::new(limits),
            reassembler: Reassembler::new(limits),
            ack_pending: BTreeSet::new(),
            ack_due_ms: None,
            ack_delay_ms,
            nak_pending: BTreeSet::new(),
            recent_datagrams: BTreeSet::new(),
            highest_datagram: None,
            nak_rounds: BTreeMap::new(),
            srtt: None,
            rttvar: 0.0,
            rto_ms: initial_rto_ms.max(1),
            max_rto_ms: max_rto_ms.max(1),
            cwnd: payload,
            ssthresh: payload.max(MAX_CONGESTION_WINDOW / 2),
            in_flight: 0,
            max_send_queue_bytes,
        })
    }

    /// The negotiated MTU.
    pub fn mtu(&self) -> u16 {
        self.mtu
    }

    /// Retransmission timeout in milliseconds.
    pub fn rto_ms(&self) -> u64 {
        self.rto_ms
    }

    /// Bytes currently in flight.
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Current congestion window in bytes.
    pub fn congestion_window(&self) -> usize {
        self.cwnd
    }

    /// Datagrams awaiting acknowledgement.
    pub fn outstanding_datagrams(&self) -> usize {
        self.outstanding.len()
    }

    /// Queues one application message, splitting it when it exceeds the frame limit.
    pub fn send(&mut self, reliability: Reliability, channel: u8, payload: Vec<u8>) -> Result<()> {
        if channel > 31 {
            return Err(Error::InvalidChannel(channel));
        }
        if payload.is_empty() {
            return Err(Error::Malformed("empty application message"));
        }
        if payload.len() > self.limits.max_message_bytes {
            return Err(Error::LimitExceeded {
                what: "application message",
                limit: self.limits.max_message_bytes,
            });
        }
        if self.send_queue_bytes + payload.len() > self.max_send_queue_bytes {
            return Err(Error::LimitExceeded {
                what: "queued send bytes",
                limit: self.max_send_queue_bytes,
            });
        }
        let max_single = self.max_frame_payload(reliability, false);
        if max_single == 0 {
            return Err(Error::Malformed("MTU leaves no frame payload"));
        }
        if payload.len() <= max_single {
            let (ordering, sequencing) = self.allocate_indices(reliability, channel);
            self.send_queue_bytes += payload.len();
            self.send_queue.push_back(OutgoingFrame {
                reliability,
                channel,
                sequencing_index: sequencing,
                ordering_index: ordering,
                split: None,
                payload,
            });
            return Ok(());
        }

        let reliability = match reliability {
            Reliability::Unreliable => Reliability::Reliable,
            Reliability::UnreliableSequenced => Reliability::ReliableSequenced,
            other => other,
        };
        let max_fragment = self.max_frame_payload(reliability, true);
        if max_fragment == 0 {
            return Err(Error::Malformed("MTU leaves no split fragment payload"));
        }
        let count = payload.len().div_ceil(max_fragment);
        if count > self.limits.max_split_fragments || count > u32::MAX as usize {
            return Err(Error::LimitExceeded {
                what: "split fragments",
                limit: self.limits.max_split_fragments,
            });
        }
        let (ordering, sequencing) = self.allocate_indices(reliability, channel);
        let split_id = self.next_split_id;
        self.next_split_id = self.next_split_id.wrapping_add(1);
        self.send_queue_bytes += payload.len();
        for (index, chunk) in payload.chunks(max_fragment).enumerate() {
            self.send_queue.push_back(OutgoingFrame {
                reliability,
                channel,
                sequencing_index: sequencing,
                ordering_index: ordering,
                split: Some(SplitHeader {
                    count: count as u32,
                    id: split_id,
                    index: index as u32,
                }),
                payload: chunk.to_vec(),
            });
        }
        Ok(())
    }

    /// Decodes and processes one connected datagram, returning delivered messages.
    pub fn receive(&mut self, now_ms: u64, wire: &[u8]) -> Result<Vec<IncomingMessage>> {
        match datagram::decode_datagram(wire, &self.limits)? {
            Datagram::Ack(records) => {
                self.process_ack(now_ms, &records);
                Ok(Vec::new())
            }
            Datagram::Nak(records) => {
                self.process_nak(&records);
                Ok(Vec::new())
            }
            Datagram::Frames(frame_set) => self.receive_frames(now_ms, frame_set),
        }
    }

    fn receive_frames(
        &mut self,
        now_ms: u64,
        frame_set: datagram::FrameDatagram<'_>,
    ) -> Result<Vec<IncomingMessage>> {
        let sequence = frame_set.sequence;
        if self.recent_datagrams.contains(&sequence) {
            // Exact duplicate copy: acknowledge again, deliver nothing.
            self.schedule_ack(now_ms, sequence);
            return Ok(Vec::new());
        }
        let mut delivered = Vec::new();
        for frame in frame_set.frames {
            if frame.reliability.is_reliable() && !self.reliable_window.accept(frame.reliable_index)
            {
                continue;
            }
            let produced = if let Some(split) = frame.split_header {
                match self.reassembler.push(
                    split,
                    crate::reliable::FragmentMeta {
                        reliability: frame.reliability,
                        ordering_index: frame.ordering_index,
                        sequencing_index: frame.sequencing_index,
                        channel: frame.channel,
                    },
                    frame.payload,
                    now_ms,
                ) {
                    Ok(Some(reassembled)) => self.ordering.accept(reassembled.into_message())?,
                    Ok(None) => Vec::new(),
                    Err(Error::InvalidSplit { id, .. }) => {
                        self.reassembler.discard(id);
                        return Err(Error::InvalidSplit {
                            id,
                            count: split.count,
                            index: split.index,
                        });
                    }
                    Err(error) => return Err(error),
                }
            } else {
                self.ordering.accept(IncomingMessage {
                    reliability: frame.reliability,
                    ordering_index: frame.ordering_index,
                    sequencing_index: frame.sequencing_index,
                    channel: frame.channel,
                    payload: frame.payload.to_vec(),
                })?
            };
            delivered.extend(produced);
        }
        self.note_datagram(sequence);
        self.schedule_ack(now_ms, sequence);
        Ok(delivered)
    }

    fn schedule_ack(&mut self, now_ms: u64, sequence: u32) {
        self.ack_pending.insert(sequence);
        let due = now_ms.saturating_add(self.ack_delay_ms);
        self.ack_due_ms = Some(self.ack_due_ms.map_or(due, |existing| existing.min(due)));
    }

    fn note_datagram(&mut self, sequence: u32) {
        if let Some(highest) = self.highest_datagram {
            if sequence_after(sequence, highest) {
                let gap = sequence_distance(sequence, highest).saturating_sub(1);
                if gap > 0 && gap <= MAX_NAK_HOLES {
                    for offset in 1..=gap {
                        let hole = highest.wrapping_add(offset) & SEQUENCE_MASK;
                        if !self.recent_datagrams.contains(&hole) {
                            let rounds = self.nak_rounds.entry(hole).or_insert(0);
                            if *rounds < MAX_NAK_ROUNDS {
                                self.nak_pending.insert(hole);
                                *rounds += 1;
                            }
                        }
                    }
                }
                self.highest_datagram = Some(sequence);
            } else {
                self.nak_rounds.remove(&sequence);
            }
        } else {
            self.highest_datagram = Some(sequence);
        }
        self.recent_datagrams.insert(sequence);
        while self.recent_datagrams.len() > RECENT_DATAGRAMS {
            if let Some(first) = self.recent_datagrams.iter().next().copied() {
                self.recent_datagrams.remove(&first);
            } else {
                break;
            }
        }
        while self.nak_rounds.len() > MAX_NAK_STATE {
            if let Some(first) = self.nak_rounds.keys().next().copied() {
                self.nak_rounds.remove(&first);
            } else {
                break;
            }
        }
    }

    /// Emits acknowledgement, retransmission and queued-data datagrams.
    pub fn poll(&mut self, now_ms: u64, out: &mut Vec<Vec<u8>>) -> Result<()> {
        self.reassembler.reap(now_ms);

        let expired: Vec<u32> = self
            .outstanding
            .iter()
            .filter(|(_, entry)| entry.deadline_ms <= now_ms)
            .map(|(sequence, _)| *sequence)
            .collect();
        for sequence in expired {
            if let Some(mut entry) = self.outstanding.remove(&sequence) {
                self.in_flight = self.in_flight.saturating_sub(entry.frame.payload.len());
                entry.frame.retries = entry.frame.retries.saturating_add(1);
                self.retransmit.push_back(entry.frame);
                self.on_loss();
            }
        }

        self.flush_control(now_ms, out)?;

        let mut budget = MAX_DATAGRAMS_PER_POLL;
        while budget > 0 {
            budget -= 1;
            if let Some(frame) = self.retransmit.pop_front() {
                self.transmit_sent(frame, now_ms, out)?;
                continue;
            }
            let Some(next) = self.send_queue.front() else {
                break;
            };
            let payload_len = next.payload.len();
            if self.in_flight > 0 && self.in_flight + payload_len > self.cwnd {
                break;
            }
            let frame = self
                .send_queue
                .pop_front()
                .ok_or(Error::Malformed("send queue disappeared"))?;
            self.send_queue_bytes = self.send_queue_bytes.saturating_sub(payload_len);
            self.transmit(frame, now_ms, out)?;
        }
        Ok(())
    }

    fn flush_control(&mut self, now_ms: u64, out: &mut Vec<Vec<u8>>) -> Result<()> {
        if !self.ack_pending.is_empty()
            && let Some(due) = self.ack_due_ms
            && now_ms < due
        {
            return Ok(());
        }
        self.ack_due_ms = None;
        while !self.ack_pending.is_empty() {
            let sequences: Vec<u32> = self
                .ack_pending
                .iter()
                .copied()
                .take(self.limits.max_ack_records)
                .collect();
            for sequence in &sequences {
                self.ack_pending.remove(sequence);
            }
            let records = coalesce_records(&sequences);
            out.push(AckNak::new(records).encode(DatagramFlags::ACK)?);
        }
        if !self.nak_pending.is_empty() {
            let sequences: Vec<AckRecord> = self
                .nak_pending
                .iter()
                .copied()
                .take(self.limits.max_ack_records)
                .map(AckRecord::Single)
                .collect();
            self.nak_pending.clear();
            out.push(AckNak::new(sequences).encode(DatagramFlags::NAK)?);
        }
        Ok(())
    }

    fn transmit(
        &mut self,
        frame: OutgoingFrame,
        now_ms: u64,
        out: &mut Vec<Vec<u8>>,
    ) -> Result<()> {
        let parts = FrameParts {
            reliability: frame.reliability,
            channel: frame.channel,
            sequencing_index: frame.sequencing_index,
            ordering_index: frame.ordering_index,
            split: frame.split,
            payload: frame.payload,
            retries: 0,
        };
        self.transmit_parts(parts, now_ms, out)
    }

    fn transmit_sent(
        &mut self,
        frame: SentFrame,
        now_ms: u64,
        out: &mut Vec<Vec<u8>>,
    ) -> Result<()> {
        let parts = FrameParts {
            reliability: frame.reliability,
            channel: frame.channel,
            sequencing_index: frame.sequencing_index,
            ordering_index: frame.ordering_index,
            split: frame.split,
            payload: frame.payload,
            retries: frame.retries,
        };
        self.transmit_parts(parts, now_ms, out)
    }

    fn transmit_parts(
        &mut self,
        parts: FrameParts,
        now_ms: u64,
        out: &mut Vec<Vec<u8>>,
    ) -> Result<()> {
        let reliable_index = if parts.reliability.is_reliable() {
            let index = self.next_reliable_index;
            self.next_reliable_index = (index + 1) & SEQUENCE_MASK;
            Some(index)
        } else {
            None
        };
        let sequence = self.next_datagram_sequence;
        self.next_datagram_sequence = (sequence + 1) & SEQUENCE_MASK;
        let wire_frame = Frame {
            reliability: parts.reliability,
            split: parts.split.is_some(),
            length_bits: Frame::bits_for(parts.payload.len())?,
            reliable_index: reliable_index.unwrap_or(0),
            sequencing_index: parts.sequencing_index,
            ordering_index: parts.ordering_index,
            channel: parts.channel,
            split_header: parts.split,
            payload: &parts.payload,
        };
        let bytes =
            datagram::encode_frame_datagram(sequence, DatagramFlags::FRAME_SET, &[wire_frame])?;
        out.push(bytes);
        if reliable_index.is_some() {
            self.in_flight += parts.payload.len();
            let base = self.rto_ms.max(1);
            let cap = self.max_rto_ms.max(base);
            let deadline = now_ms.saturating_add(backoff(base, parts.retries, cap));
            let frame = SentFrame {
                reliability: parts.reliability,
                channel: parts.channel,
                sequencing_index: parts.sequencing_index,
                ordering_index: parts.ordering_index,
                split: parts.split,
                payload: parts.payload,
                retries: parts.retries,
            };
            self.outstanding.insert(
                sequence,
                Outstanding {
                    sent_ms: now_ms,
                    deadline_ms: deadline,
                    frame,
                },
            );
        }
        Ok(())
    }

    fn process_ack(&mut self, now_ms: u64, records: &AckNak) {
        let matched: Vec<u32> = self
            .outstanding
            .keys()
            .copied()
            .filter(|sequence| records.contains(*sequence))
            .collect();
        for sequence in matched {
            if let Some(entry) = self.outstanding.remove(&sequence) {
                self.in_flight = self.in_flight.saturating_sub(entry.frame.payload.len());
                self.on_rtt_sample(now_ms.saturating_sub(entry.sent_ms) as f64);
                self.on_ack();
            }
        }
    }

    fn process_nak(&mut self, records: &AckNak) {
        let matched: Vec<u32> = self
            .outstanding
            .keys()
            .copied()
            .filter(|sequence| records.contains(*sequence))
            .collect();
        for sequence in matched {
            if let Some(mut entry) = self.outstanding.remove(&sequence) {
                self.in_flight = self.in_flight.saturating_sub(entry.frame.payload.len());
                entry.frame.retries = entry.frame.retries.saturating_add(1);
                self.retransmit.push_back(entry.frame);
                self.on_loss();
            }
        }
    }

    fn on_rtt_sample(&mut self, sample: f64) {
        let sample = sample.max(0.0);
        let srtt = match self.srtt {
            Some(srtt) => {
                let next = srtt + 0.05 * (sample - srtt);
                self.rttvar += 0.05 * ((sample - next).abs() - self.rttvar);
                next
            }
            None => {
                self.rttvar = sample;
                sample
            }
        };
        self.srtt = Some(srtt);
        let rto = 2.0 * srtt + 4.0 * self.rttvar + 30.0;
        self.rto_ms = (rto as u64).clamp(1, self.max_rto_ms.max(1));
    }

    fn on_ack(&mut self) {
        let payload = usize::from(self.mtu).saturating_sub(self.datagram_overhead);
        let increment = if self.cwnd < self.ssthresh {
            payload
        } else {
            payload.saturating_mul(payload) / self.cwnd.max(1)
        };
        self.cwnd = (self.cwnd + increment).min(MAX_CONGESTION_WINDOW);
    }

    fn on_loss(&mut self) {
        let payload = usize::from(self.mtu).saturating_sub(self.datagram_overhead);
        self.ssthresh = (self.cwnd / 2).max(payload);
        self.cwnd = self.ssthresh;
    }

    fn allocate_indices(&mut self, reliability: Reliability, channel: u8) -> (u32, u32) {
        let channel = usize::from(channel);
        let mut sequencing = 0;
        if reliability.is_sequenced() {
            sequencing = self.next_sequencing[channel];
            self.next_sequencing[channel] = (sequencing + 1) & SEQUENCE_MASK;
        }
        let mut ordering = sequencing;
        if reliability.uses_ordering_buffer() {
            ordering = self.next_ordering[channel];
            self.next_ordering[channel] = (ordering + 1) & SEQUENCE_MASK;
        }
        (ordering, sequencing)
    }

    fn max_frame_payload(&self, reliability: Reliability, split: bool) -> usize {
        let datagram = usize::from(self.mtu).saturating_sub(self.datagram_overhead);
        datagram
            .saturating_sub(datagram::DATAGRAM_HEADER_LEN)
            .saturating_sub(Frame::header_len(reliability, split))
    }

    /// Sets the IP + UDP overhead subtracted from the MTU.
    ///
    /// The default is the 28-byte IPv4 overhead; an IPv6 peer passes 48. Must
    /// be called before the first send to keep the congestion window in sync.
    pub fn with_datagram_overhead(mut self, overhead: usize) -> Self {
        self.datagram_overhead = overhead;
        let payload = usize::from(self.mtu).saturating_sub(overhead);
        self.cwnd = payload.max(1);
        self.ssthresh = payload.max(MAX_CONGESTION_WINDOW / 2);
        self
    }
}

fn backoff(base_ms: u64, retries: u32, cap_ms: u64) -> u64 {
    let shift = retries.min(16);
    base_ms.saturating_mul(1u64 << shift).min(cap_ms)
}

/// One transport session (one peer).
#[derive(Debug)]
pub struct Session {
    role: Role,
    config: Config,
    state: State,
    local_guid: u64,
    peer_guid: Option<u64>,
    peer_address: Option<Address>,
    server_address: Option<Address>,
    mtu: Option<u16>,
    handshake: Handshake,
    endpoint: Option<ReliabilityEndpoint>,
    last_received_ms: Option<u64>,
    last_ping_sent_ms: Option<u64>,
    connected_emitted: bool,
    closed: bool,
    system_index: u16,
}

impl Session {
    /// Creates a client session towards `server`.
    pub fn new_client(config: Config, client_guid: u64, server: Address) -> Self {
        Self {
            role: Role::Client,
            config,
            state: State::Disconnected,
            local_guid: client_guid,
            peer_guid: None,
            peer_address: None,
            server_address: Some(server),
            mtu: None,
            handshake: Handshake::Idle,
            endpoint: None,
            last_received_ms: None,
            last_ping_sent_ms: None,
            connected_emitted: false,
            closed: false,
            system_index: 0,
        }
    }

    /// Creates a server session for one peer.
    pub fn new_server(config: Config, server_guid: u64) -> Self {
        Self {
            role: Role::Server,
            config,
            state: State::Disconnected,
            local_guid: server_guid,
            peer_guid: None,
            peer_address: None,
            server_address: None,
            mtu: None,
            handshake: Handshake::Idle,
            endpoint: None,
            last_received_ms: None,
            last_ping_sent_ms: None,
            connected_emitted: false,
            closed: false,
            system_index: 0,
        }
    }

    /// The collapsed state.
    pub fn state(&self) -> State {
        self.state
    }

    /// The local GUID.
    pub fn local_guid(&self) -> u64 {
        self.local_guid
    }

    /// The peer GUID once the handshake has revealed it.
    pub fn peer_guid(&self) -> Option<u64> {
        self.peer_guid
    }

    /// The negotiated MTU once the open-connection exchange completes.
    pub fn mtu(&self) -> Option<u16> {
        self.mtu
    }

    /// True when application messages may be sent.
    pub fn is_connected(&self) -> bool {
        self.state == State::Connected
    }

    /// Starts a client handshake by sending the first OCR1 probe.
    pub fn start(&mut self, clock: &dyn Clock) -> Result<Output> {
        if self.role != Role::Client {
            return Err(Error::State("only a client starts a handshake"));
        }
        if self.state != State::Disconnected {
            return Err(Error::State("session already started"));
        }
        let now = clock.now_millis();
        let mut discovery = MtuDiscovery::new();
        let request = discovery.request(self.config.protocol_version)?;
        discovery.record_attempt(self.config.ocr1_attempts_per_mtu);
        let mut out = Output::default();
        out.push_datagram(request.encode(self.config.profile));
        self.handshake = Handshake::ClientOcr1 {
            discovery,
            last_sent_ms: now,
        };
        self.state = State::Connecting;
        self.last_received_ms = Some(now);
        Ok(out)
    }

    /// Feeds one received UDP payload to the session.
    pub fn receive(&mut self, clock: &dyn Clock, wire: &[u8], from: Address) -> Result<Output> {
        if self.closed {
            return Err(Error::Closed("session is closed"));
        }
        if wire.is_empty() {
            return Err(Error::Malformed("empty datagram"));
        }
        let now = clock.now_millis();
        let mut out = Output::default();
        let first = wire[0];
        let treat_connected = match self.state {
            State::Connected => first & datagram::FLAG_VALID != 0,
            State::Connecting => {
                self.role == Role::Server
                    && matches!(self.handshake, Handshake::ServerAwaitIncoming)
                    && first & datagram::FLAG_VALID != 0
            }
            _ => false,
        };
        if first == offline::ID_DISCONNECTION_NOTIFICATION {
            self.handle_offline(now, wire, from, &mut out)?;
        } else if treat_connected {
            if self.state == State::Connecting {
                // New Incoming Connection was lost; a valid connected datagram
                // proves the peer accepted the handshake.
                self.establish(now, &mut out);
            }
            self.receive_connected(now, wire, &mut out)?;
        } else {
            self.handle_offline(now, wire, from, &mut out)?;
        }
        Ok(out)
    }

    /// Queues an application message.
    pub fn send(&mut self, reliability: Reliability, channel: u8, payload: Vec<u8>) -> Result<()> {
        if self.state != State::Connected {
            return Err(Error::State(
                "application messages require a connected session",
            ));
        }
        self.endpoint
            .as_mut()
            .ok_or(Error::State("reliability endpoint is not initialized"))?
            .send(reliability, channel, payload)
    }

    /// Runs timers: handshake retries, retransmissions, keepalives and timeout.
    pub fn poll(&mut self, clock: &dyn Clock) -> Result<Output> {
        let now = clock.now_millis();
        let mut out = Output::default();
        if self.closed {
            return Ok(out);
        }
        if self.connection_timed_out(now) {
            self.close_with(&mut out, DisconnectReason::Timeout);
            return Ok(out);
        }
        self.poll_handshake(now, &mut out)?;
        if self.closed {
            return Ok(out);
        }
        if self.state == State::Connected {
            self.send_keepalive(now)?;
        }
        if let Some(endpoint) = self.endpoint.as_mut() {
            endpoint.poll(now, &mut out.datagrams)?;
        }
        Ok(out)
    }

    /// Closes the session locally, optionally sending a Roblox reason code.
    pub fn close(&mut self, reason: Option<i32>) -> Output {
        let mut out = Output::default();
        if self.closed {
            return out;
        }
        if self.state == State::Connected || self.state == State::Connecting {
            out.push_datagram(offline::encode_disconnect(reason, self.config.profile));
        }
        self.close_with(&mut out, DisconnectReason::Local { reason });
        out
    }

    /// Reaps stale split buffers.
    pub fn reap(&mut self, clock: &dyn Clock) {
        if let Some(endpoint) = self.endpoint.as_mut() {
            endpoint.reassembler.reap(clock.now_millis());
        }
    }

    fn connection_timed_out(&self, now: u64) -> bool {
        if self.state == State::Connected {
            return self
                .last_received_ms
                .is_some_and(|last| now.saturating_sub(last) >= self.config.connection_timeout_ms);
        }
        if self.state == State::Connecting && self.role == Role::Server {
            return self
                .last_received_ms
                .is_some_and(|last| now.saturating_sub(last) >= self.config.handshake_timeout_ms);
        }
        false
    }

    fn close_with(&mut self, out: &mut Output, reason: DisconnectReason) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.state = State::Closing;
        self.handshake = Handshake::Idle;
        self.endpoint = None;
        out.events.push(Event::Disconnected(reason));
    }

    fn establish(&mut self, now: u64, out: &mut Output) {
        if self.state == State::Connected {
            return;
        }
        self.state = State::Connected;
        self.handshake = Handshake::Established;
        self.last_ping_sent_ms = Some(now);
        if !self.connected_emitted {
            self.connected_emitted = true;
            out.events.push(Event::Connected);
        }
    }

    fn ensure_endpoint(&mut self) -> Result<&mut ReliabilityEndpoint> {
        if self.endpoint.is_none() {
            let mtu = self.mtu.ok_or(Error::State("no negotiated MTU"))?;
            let overhead = match self.peer_address {
                Some(Address::V6 { .. }) => offline::IPV6_OVERHEAD as usize,
                _ => offline::IPV4_OVERHEAD as usize,
            };
            self.endpoint = Some(
                ReliabilityEndpoint::new(
                    mtu,
                    self.config.limits,
                    self.config.initial_rto_ms,
                    self.config.max_rto_ms,
                    self.config.ack_delay_ms,
                    self.config.max_send_queue_bytes,
                )?
                .with_datagram_overhead(overhead),
            );
        }
        self.endpoint
            .as_mut()
            .ok_or(Error::State("reliability endpoint is not initialized"))
    }

    fn poll_handshake(&mut self, now: u64, out: &mut Output) -> Result<()> {
        let current = std::mem::replace(&mut self.handshake, Handshake::Idle);
        let retry = self.config.ocr1_retry_ms;
        let timeout = self.config.handshake_timeout_ms;
        let (handshake, action) = match current {
            Handshake::ClientOcr1 {
                mut discovery,
                last_sent_ms,
            } if now.saturating_sub(last_sent_ms) >= retry => {
                let action = if discovery.record_attempt(self.config.ocr1_attempts_per_mtu) {
                    match discovery.request(self.config.protocol_version) {
                        Ok(request) => HandshakeAction::Send(request.encode(self.config.profile)),
                        Err(_) => HandshakeAction::Fail("MTU discovery exhausted"),
                    }
                } else {
                    HandshakeAction::Fail("no reply to the open connection request")
                };
                (
                    Handshake::ClientOcr1 {
                        discovery,
                        last_sent_ms: now,
                    },
                    Some(action),
                )
            }
            Handshake::ClientOcr2 {
                attempts,
                last_sent_ms,
            } if now.saturating_sub(last_sent_ms) >= retry => {
                let attempts = attempts.saturating_add(1);
                let action = if u64::from(attempts).saturating_mul(retry) > timeout {
                    HandshakeAction::Fail("no open connection reply 2")
                } else {
                    match self.build_ocr2() {
                        Ok(request) => HandshakeAction::Send(request.encode(self.config.profile)),
                        Err(_) => HandshakeAction::Fail("no negotiated MTU"),
                    }
                };
                (
                    Handshake::ClientOcr2 {
                        attempts,
                        last_sent_ms: now,
                    },
                    Some(action),
                )
            }
            Handshake::ClientAwaitAccepted {
                attempts,
                last_sent_ms,
            } if now.saturating_sub(last_sent_ms) >= retry => {
                let attempts = attempts.saturating_add(1);
                let action = if u64::from(attempts).saturating_mul(retry) > timeout {
                    HandshakeAction::Fail("no connection request accepted")
                } else {
                    match self.build_connection_request(now) {
                        Ok(request) => HandshakeAction::Send(request.encode(self.config.profile)),
                        Err(_) => HandshakeAction::Fail("no connection request body"),
                    }
                };
                (
                    Handshake::ClientAwaitAccepted {
                        attempts,
                        last_sent_ms: now,
                    },
                    Some(action),
                )
            }
            other => (other, None),
        };
        self.handshake = handshake;
        match action {
            Some(HandshakeAction::Send(datagram)) => {
                out.push_datagram(datagram);
                Ok(())
            }
            Some(HandshakeAction::Fail(reason)) => {
                self.close_with(out, DisconnectReason::HandshakeFailed(reason));
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn build_ocr2(&self) -> Result<OpenConnectionRequest2> {
        let server = self
            .peer_address
            .or(self.server_address)
            .ok_or(Error::State("no server address"))?;
        let mtu = self.mtu.ok_or(Error::State("no negotiated MTU"))?;
        Ok(OpenConnectionRequest2 {
            server,
            mtu,
            client_guid: self.local_guid,
            supported_version: self.config.supported_version,
            capabilities: self.config.capabilities,
        })
    }

    fn build_connection_request(&self, now: u64) -> Result<ConnectionRequest<'_>> {
        Ok(ConnectionRequest {
            client_guid: self.local_guid,
            time: now,
            use_security: false,
            password: &self.config.password,
        })
    }

    fn send_keepalive(&mut self, now: u64) -> Result<()> {
        let Some(last) = self.last_ping_sent_ms else {
            return Ok(());
        };
        if now.saturating_sub(last) < self.config.ping_interval_ms {
            return Ok(());
        }
        self.last_ping_sent_ms = Some(now);
        let mut payload = Vec::with_capacity(9);
        payload.push(roblox::MSG_CONNECTED_PING);
        payload.extend_from_slice(&now.to_be_bytes());
        if let Some(endpoint) = self.endpoint.as_mut() {
            endpoint.send(Reliability::Unreliable, 0, payload)?;
        }
        Ok(())
    }

    fn handle_offline(
        &mut self,
        now: u64,
        wire: &[u8],
        from: Address,
        out: &mut Output,
    ) -> Result<()> {
        let packet = offline::decode_offline(wire, &self.config.limits)?;
        self.last_received_ms = Some(now);
        match self.role {
            Role::Client => self.handle_client_offline(now, packet, from, out),
            Role::Server => self.handle_server_offline(now, packet, from, out),
        }
    }

    fn handle_client_offline(
        &mut self,
        now: u64,
        packet: OfflinePacket<'_>,
        from: Address,
        out: &mut Output,
    ) -> Result<()> {
        match packet {
            OfflinePacket::UnconnectedPong { .. } => Ok(()),
            OfflinePacket::OpenConnectionReply1 {
                server_guid,
                use_security,
                mtu,
            } => {
                if use_security {
                    return Err(Error::UnsupportedSecurity);
                }
                if matches!(self.handshake, Handshake::ClientOcr2 { .. }) {
                    // Duplicate reply; resend OCR2 with the same negotiated MTU.
                    self.peer_address = Some(from);
                    let request = self.build_ocr2()?;
                    out.push_datagram(request.encode(self.config.profile));
                    return Ok(());
                }
                if !matches!(self.handshake, Handshake::ClientOcr1 { .. }) {
                    return Ok(());
                }
                let mtu = if let Handshake::ClientOcr1 { discovery, .. } = &self.handshake {
                    discovery.accept_reply(mtu, self.config.maximum_mtu)?
                } else {
                    mtu
                };
                self.mtu = Some(mtu);
                self.peer_guid = Some(server_guid);
                self.peer_address = Some(from);
                let request = self.build_ocr2()?;
                out.push_datagram(request.encode(self.config.profile));
                self.handshake = Handshake::ClientOcr2 {
                    attempts: 1,
                    last_sent_ms: now,
                };
                Ok(())
            }
            OfflinePacket::OpenConnectionReply2(reply) => {
                if reply.use_security {
                    return Err(Error::UnsupportedSecurity);
                }
                if matches!(self.handshake, Handshake::Established) {
                    return Ok(());
                }
                if reply.mtu < offline::MIN_MTU {
                    return Err(Error::Malformed("negotiated MTU is below 576 bytes"));
                }
                if self.config.maximum_mtu < offline::MIN_MTU {
                    return Err(Error::Malformed(
                        "configured MTU maximum is below 576 bytes",
                    ));
                }
                self.mtu = Some(reply.mtu.min(self.config.maximum_mtu));
                self.peer_guid = Some(reply.server_guid);
                self.peer_address = Some(from);
                self.endpoint = None;
                self.ensure_endpoint()?;
                let request = self.build_connection_request(now)?;
                out.push_datagram(request.encode(self.config.profile));
                self.handshake = Handshake::ClientAwaitAccepted {
                    attempts: 1,
                    last_sent_ms: now,
                };
                Ok(())
            }
            OfflinePacket::ConnectionRequestAccepted(accepted) => {
                if !matches!(self.handshake, Handshake::ClientAwaitAccepted { .. }) {
                    return Ok(());
                }
                self.system_index = accepted.system_index;
                let incoming = NewIncomingConnection {
                    server: self.peer_address.unwrap_or(from),
                    internal: ConnectionRequestAccepted::NULL_INTERNAL,
                    ping_time: accepted.pong_time,
                    pong_time: now,
                };
                out.push_datagram(incoming.encode(self.config.profile));
                self.establish(now, out);
                Ok(())
            }
            OfflinePacket::IncompatibleProtocolVersion {
                protocol_version, ..
            } => {
                self.close_with(
                    out,
                    DisconnectReason::IncompatibleProtocol {
                        server_version: protocol_version,
                    },
                );
                Ok(())
            }
            OfflinePacket::Rejection(rejection) => {
                self.close_with(out, DisconnectReason::Rejected(rejection));
                Ok(())
            }
            OfflinePacket::Disconnect { reason } => {
                self.close_with(out, DisconnectReason::Remote { reason });
                Ok(())
            }
            OfflinePacket::OpenConnectionRequest1 { .. }
            | OfflinePacket::OpenConnectionRequest2(_)
            | OfflinePacket::ConnectionRequest { .. }
            | OfflinePacket::NewIncomingConnection(_) => Ok(()),
            OfflinePacket::UnconnectedPing { .. }
            | OfflinePacket::MtuProbe { .. }
            | OfflinePacket::Pad { .. } => Ok(()),
        }
    }

    fn handle_server_offline(
        &mut self,
        now: u64,
        packet: OfflinePacket<'_>,
        from: Address,
        out: &mut Output,
    ) -> Result<()> {
        match packet {
            OfflinePacket::UnconnectedPing { open, time, .. } => {
                if open && self.config.server.reject.is_some() {
                    return Ok(());
                }
                if self.config.server_id.len() > self.config.limits.max_server_id_bytes {
                    return Err(Error::LimitExceeded {
                        what: "server advertisement string",
                        limit: self.config.limits.max_server_id_bytes,
                    });
                }
                let pong = UnconnectedPong {
                    time,
                    server_guid: self.local_guid,
                    server_id: &self.config.server_id,
                };
                out.push_datagram(pong.encode(self.config.profile)?);
                Ok(())
            }
            OfflinePacket::OpenConnectionRequest1 {
                protocol_version,
                inferred_mtu,
                ..
            } => {
                if self.state != State::Disconnected && self.state != State::Connecting {
                    let rejection = Rejection::AlreadyConnected {
                        server_guid: self.local_guid,
                    };
                    out.push_datagram(rejection.encode(self.config.profile));
                    return Ok(());
                }
                if let Some(rejection) = self.config.server.reject {
                    out.push_datagram(rejection.encode(self.config.profile));
                    self.close_with(out, DisconnectReason::Rejected(rejection));
                    return Ok(());
                }
                if protocol_version != self.config.protocol_version {
                    out.push_datagram(offline::encode_incompatible_protocol(
                        self.config.protocol_version,
                        self.local_guid,
                    ));
                    self.close_with(
                        out,
                        DisconnectReason::IncompatibleProtocol {
                            server_version: self.config.protocol_version,
                        },
                    );
                    return Ok(());
                }
                let mtu = offline::select_mtu(inferred_mtu, self.config.maximum_mtu)?;
                self.mtu = Some(mtu);
                self.peer_address = Some(from);
                let reply = OpenConnectionReply1 {
                    server_guid: self.local_guid,
                    use_security: false,
                    mtu,
                };
                out.push_datagram(reply.encode(self.config.profile));
                if matches!(self.handshake, Handshake::Idle) {
                    self.handshake = Handshake::ServerAwaitOcr2;
                }
                self.state = State::Connecting;
                Ok(())
            }
            OfflinePacket::OpenConnectionRequest2(request) => {
                if !matches!(
                    self.handshake,
                    Handshake::ServerAwaitOcr2
                        | Handshake::ServerAwaitRequest
                        | Handshake::ServerAwaitIncoming
                ) {
                    return Ok(());
                }
                if request.mtu < offline::MIN_MTU {
                    return Err(Error::Malformed("OCR2 MTU below 576 bytes"));
                }
                let mtu = request
                    .mtu
                    .min(self.config.maximum_mtu)
                    .max(offline::MIN_MTU);
                self.mtu = Some(mtu);
                self.peer_guid = Some(request.client_guid);
                self.peer_address = Some(from);
                self.ensure_endpoint()?;
                let reply = OpenConnectionReply2 {
                    server_guid: self.local_guid,
                    client: from,
                    mtu,
                    use_security: false,
                    supported_version: self.config.supported_version,
                    capabilities: self.config.capabilities,
                };
                out.push_datagram(reply.encode(self.config.profile));
                if matches!(self.handshake, Handshake::ServerAwaitOcr2) {
                    self.handshake = Handshake::ServerAwaitRequest;
                }
                Ok(())
            }
            OfflinePacket::ConnectionRequest {
                client_guid,
                time,
                use_security,
                password,
            } => {
                if use_security {
                    return Err(Error::UnsupportedSecurity);
                }
                if !matches!(
                    self.handshake,
                    Handshake::ServerAwaitRequest | Handshake::ServerAwaitIncoming
                ) {
                    return Ok(());
                }
                if let Some(required) = &self.config.server.required_password
                    && password != required.as_slice()
                {
                    let rejection = Rejection::InvalidPassword;
                    out.push_datagram(rejection.encode(self.config.profile));
                    self.close_with(out, DisconnectReason::Rejected(rejection));
                    return Ok(());
                }
                self.peer_guid = Some(client_guid);
                let accepted = ConnectionRequestAccepted {
                    client: from,
                    system_index: self.system_index,
                    internal: ConnectionRequestAccepted::NULL_INTERNAL,
                    ping_time: time,
                    pong_time: now,
                };
                out.push_datagram(accepted.encode(self.config.profile));
                self.handshake = Handshake::ServerAwaitIncoming;
                Ok(())
            }
            OfflinePacket::NewIncomingConnection(_) => {
                if matches!(self.handshake, Handshake::ServerAwaitIncoming) {
                    self.establish(now, out);
                }
                Ok(())
            }
            OfflinePacket::Disconnect { reason } => {
                self.close_with(out, DisconnectReason::Remote { reason });
                Ok(())
            }
            OfflinePacket::IncompatibleProtocolVersion {
                protocol_version, ..
            } => {
                self.close_with(
                    out,
                    DisconnectReason::IncompatibleProtocol {
                        server_version: protocol_version,
                    },
                );
                Ok(())
            }
            OfflinePacket::Rejection(rejection) => {
                self.close_with(out, DisconnectReason::Rejected(rejection));
                Ok(())
            }
            OfflinePacket::UnconnectedPong { .. }
            | OfflinePacket::OpenConnectionReply1 { .. }
            | OfflinePacket::OpenConnectionReply2(_)
            | OfflinePacket::ConnectionRequestAccepted(_) => Ok(()),
            OfflinePacket::MtuProbe { .. } | OfflinePacket::Pad { .. } => Ok(()),
        }
    }

    fn receive_connected(&mut self, now: u64, wire: &[u8], out: &mut Output) -> Result<()> {
        let endpoint = self.ensure_endpoint()?;
        let delivered = endpoint.receive(now, wire)?;
        self.last_received_ms = Some(now);
        for message in delivered {
            self.handle_message(now, message, out)?;
        }
        if let Some(endpoint) = self.endpoint.as_mut() {
            endpoint.poll(now, &mut out.datagrams)?;
        }
        Ok(())
    }

    fn handle_message(
        &mut self,
        now: u64,
        message: IncomingMessage,
        out: &mut Output,
    ) -> Result<()> {
        let payload = message.payload;
        if payload.is_empty() {
            return Err(Error::Malformed("empty application message"));
        }
        match payload[0] {
            roblox::MSG_CONNECTED_PING => {
                if payload.len() != 9 {
                    return Err(Error::Malformed("connected ping must be 9 bytes"));
                }
                let mut reader = crate::wire::Reader::new(&payload[1..]);
                let ping_time = reader.u64_be()?;
                let mut pong = Vec::with_capacity(17);
                pong.push(roblox::MSG_CONNECTED_PONG);
                pong.extend_from_slice(&ping_time.to_be_bytes());
                pong.extend_from_slice(&now.to_be_bytes());
                if let Some(endpoint) = self.endpoint.as_mut() {
                    endpoint.send(Reliability::Unreliable, 0, pong)?;
                }
                Ok(())
            }
            roblox::MSG_CONNECTED_PONG => {
                if payload.len() != 17 {
                    return Err(Error::Malformed("connected pong must be 17 bytes"));
                }
                let mut reader = crate::wire::Reader::new(&payload[1..]);
                let ping_time = reader.u64_be()?;
                let _pong_time = reader.u64_be()?;
                out.events.push(Event::Ping {
                    rtt_ms: now.saturating_sub(ping_time),
                });
                Ok(())
            }
            datagram::FLAG_NAK => Err(Error::Malformed(
                "the transport NAK id must not be dispatched as an application message",
            )),
            offline::ID_MTU_PING_1..=0x53 => {
                if let Some(pong_id) = offline::mtu_pong_id(payload[0]) {
                    let mut pong = Vec::with_capacity(payload.len());
                    pong.push(pong_id);
                    pong.extend_from_slice(&payload[1..]);
                    if let Some(endpoint) = self.endpoint.as_mut() {
                        endpoint.send(Reliability::Unreliable, 0, pong)?;
                    }
                }
                Ok(())
            }
            0x54..=offline::ID_MTU_PONG_3 => Ok(()),
            _ => {
                out.events.push(Event::Message {
                    reliability: message.reliability,
                    channel: message.channel,
                    payload,
                });
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::{LossyLink, ManualClock};

    const MTU: u16 = 1200;

    fn addr(last: u8) -> Address {
        Address::ipv4([127, 0, 0, last], 10000 + u16::from(last))
    }

    struct Net {
        clock: ManualClock,
        client: Session,
        server: Session,
        to_server: LossyLink,
        to_client: LossyLink,
        client_out: Vec<Vec<u8>>,
        server_out: Vec<Vec<u8>>,
        client_events: Vec<Event>,
        server_events: Vec<Event>,
    }

    impl Net {
        fn new(to_server: LossyLink, to_client: LossyLink) -> Self {
            Self {
                clock: ManualClock::new(),
                client: Session::new_client(Config::default(), 0xAAAA, addr(2)),
                server: Session::new_server(Config::default(), 0xBBBB),
                to_server,
                to_client,
                client_out: Vec::new(),
                server_out: Vec::new(),
                client_events: Vec::new(),
                server_events: Vec::new(),
            }
        }

        fn start(&mut self) {
            let out = self.client.start(&self.clock).unwrap();
            self.client_out.extend(out.datagrams);
            self.client_events.extend(out.events);
        }

        fn tick(&mut self, step_ms: u64) {
            let now = self.clock.now_millis();
            for datagram in self.client_out.drain(..) {
                self.to_server.send(now, datagram);
            }
            for datagram in self.server_out.drain(..) {
                self.to_client.send(now, datagram);
            }
            for datagram in self.to_server.deliver(now) {
                let out = self
                    .server
                    .receive(&self.clock, &datagram, addr(1))
                    .unwrap();
                self.server_out.extend(out.datagrams);
                self.server_events.extend(out.events);
            }
            for datagram in self.to_client.deliver(now) {
                let out = self
                    .client
                    .receive(&self.clock, &datagram, addr(2))
                    .unwrap();
                self.client_out.extend(out.datagrams);
                self.client_events.extend(out.events);
            }
            let out = self.client.poll(&self.clock).unwrap();
            self.client_out.extend(out.datagrams);
            self.client_events.extend(out.events);
            let out = self.server.poll(&self.clock).unwrap();
            self.server_out.extend(out.datagrams);
            self.server_events.extend(out.events);
            self.clock.advance(step_ms);
        }

        fn connect(&mut self, max_ticks: usize) -> bool {
            self.start();
            for _ in 0..max_ticks {
                self.tick(5);
                if self.client.is_connected() && self.server.is_connected() {
                    return true;
                }
                if self.client.state() == State::Closing || self.server.state() == State::Closing {
                    return false;
                }
            }
            false
        }

        fn messages(&self) -> impl Iterator<Item = &Vec<u8>> {
            self.server_events.iter().filter_map(|event| match event {
                Event::Message { payload, .. } => Some(payload),
                _ => None,
            })
        }
    }

    #[test]
    fn handshake_reaches_connected() {
        let mut net = Net::new(
            LossyLink::new(1).with_latency(5),
            LossyLink::new(2).with_latency(5),
        );
        assert!(net.connect(500), "handshake did not complete");
        assert_eq!(net.client.state(), State::Connected);
        assert_eq!(net.server.state(), State::Connected);
        assert_eq!(net.client.mtu(), Some(MTU));
        assert_eq!(net.server.mtu(), Some(MTU));
        assert!(
            net.client_events
                .iter()
                .any(|event| matches!(event, Event::Connected))
        );
        assert!(
            net.server_events
                .iter()
                .any(|event| matches!(event, Event::Connected))
        );
    }

    #[test]
    fn ack_processing_updates_rto() {
        let mut endpoint =
            ReliabilityEndpoint::new(MTU, Limits::DEFAULT, 2000, 2000, 0, 1 << 20).unwrap();
        endpoint
            .send(Reliability::ReliableOrdered, 0, b"hello".to_vec())
            .unwrap();
        let mut out = Vec::new();
        endpoint.poll(0, &mut out).unwrap();
        assert_eq!(out.len(), 1);
        let mut receiver =
            ReliabilityEndpoint::new(MTU, Limits::DEFAULT, 2000, 2000, 0, 1 << 20).unwrap();
        let delivered = receiver.receive(5, &out[0]).unwrap();
        assert_eq!(delivered.len(), 1);
        let mut acks = Vec::new();
        receiver.poll(5, &mut acks).unwrap();
        assert_eq!(acks.len(), 1);
        endpoint.receive(10, &acks[0]).unwrap();
        assert_eq!(endpoint.outstanding_datagrams(), 0);
        assert_eq!(endpoint.in_flight(), 0);
        assert!(endpoint.rto_ms() <= 2000);
    }

    #[test]
    fn duplicate_datagram_is_acked_but_delivered_once() {
        let mut sender =
            ReliabilityEndpoint::new(MTU, Limits::DEFAULT, 2000, 2000, 0, 1 << 20).unwrap();
        sender
            .send(Reliability::ReliableOrdered, 0, b"once".to_vec())
            .unwrap();
        let mut out = Vec::new();
        sender.poll(0, &mut out).unwrap();
        let mut receiver =
            ReliabilityEndpoint::new(MTU, Limits::DEFAULT, 2000, 2000, 0, 1 << 20).unwrap();
        assert_eq!(receiver.receive(1, &out[0]).unwrap().len(), 1);
        assert_eq!(receiver.receive(2, &out[0]).unwrap().len(), 0);
        let mut acks = Vec::new();
        receiver.poll(2, &mut acks).unwrap();
        assert_eq!(acks.len(), 1);
    }

    #[test]
    fn splittable_message_is_reassembled() {
        let mut sender =
            ReliabilityEndpoint::new(MTU, Limits::DEFAULT, 2000, 2000, 0, 1 << 20).unwrap();
        let payload: Vec<u8> = (0..4000u32).map(|value| value as u8).collect();
        sender
            .send(Reliability::ReliableOrdered, 3, payload.clone())
            .unwrap();
        let mut receiver =
            ReliabilityEndpoint::new(MTU, Limits::DEFAULT, 2000, 2000, 0, 1 << 20).unwrap();
        let mut delivered = Vec::new();
        let mut now = 0;
        for _ in 0..400 {
            let mut out = Vec::new();
            sender.poll(now, &mut out).unwrap();
            for datagram in out {
                delivered.extend(receiver.receive(now, &datagram).unwrap());
            }
            let mut acks = Vec::new();
            receiver.poll(now, &mut acks).unwrap();
            for ack in acks {
                sender.receive(now, &ack).unwrap();
            }
            if delivered.len() == 1 {
                break;
            }
            now += 5;
        }
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].payload, payload);
        assert_eq!(delivered[0].channel, 3);
    }

    #[test]
    fn simulated_session_delivers_200_messages_in_order_over_lossy_link() {
        let mut net = Net::new(
            LossyLink::new(0x1234)
                .with_latency(15)
                .with_jitter(30)
                .with_drop_percent(10)
                .with_duplicate_percent(5),
            LossyLink::new(0x5678)
                .with_latency(15)
                .with_jitter(30)
                .with_drop_percent(10)
                .with_duplicate_percent(5),
        );
        assert!(net.connect(2_000), "handshake did not complete");

        let total = 200u32;
        for index in 0..total {
            net.client
                .send(
                    Reliability::ReliableOrdered,
                    0,
                    format!("message-{index:03}").into_bytes(),
                )
                .unwrap();
        }

        for _ in 0..20_000 {
            net.tick(5);
            if net.messages().count() == total as usize {
                break;
            }
        }
        assert!(net.to_server.dropped() > 0, "no requests were dropped");
        assert!(net.to_client.dropped() > 0, "no replies were dropped");
        assert!(
            net.to_server.duplicated() + net.to_client.duplicated() > 0,
            "no datagrams were duplicated"
        );
        let received: Vec<Vec<u8>> = net.messages().cloned().collect();
        assert_eq!(received.len(), total as usize);
        for (index, payload) in received.iter().enumerate() {
            assert_eq!(payload, format!("message-{index:03}").as_bytes());
        }
    }

    #[test]
    fn keepalive_timeout_closes() {
        let clock = ManualClock::new();
        let mut session = Session::new_client(Config::default(), 7, addr(1));
        session.state = State::Connected;
        session.last_received_ms = Some(0);
        session.last_ping_sent_ms = Some(0);
        session.mtu = Some(MTU);
        session.endpoint =
            Some(ReliabilityEndpoint::new(MTU, Limits::DEFAULT, 2000, 2000, 0, 1 << 20).unwrap());
        clock.advance(10_001);
        let out = session.poll(&clock).unwrap();
        assert_eq!(session.state(), State::Closing);
        assert!(matches!(
            out.events.as_slice(),
            [Event::Disconnected(DisconnectReason::Timeout)]
        ));
    }

    #[test]
    fn server_rejects_bad_password() {
        let mut server_config = Config::default();
        server_config.server.required_password = Some(b"expected".to_vec());
        let mut server = Session::new_server(server_config, 0xBBBB);
        let mut client = Session::new_client(Config::default(), 0xAAAA, addr(2));
        let clock = ManualClock::new();
        let mut to_server = LossyLink::new(1);
        let mut to_client = LossyLink::new(2);
        let mut client_out = client.start(&clock).unwrap().datagrams;
        let mut server_out = Vec::new();
        for _ in 0..400 {
            for datagram in client_out.drain(..) {
                to_server.send(clock.now_millis(), datagram);
            }
            for datagram in server_out.drain(..) {
                to_client.send(clock.now_millis(), datagram);
            }
            for datagram in to_server.deliver(clock.now_millis()) {
                let out = server.receive(&clock, &datagram, addr(2)).unwrap();
                server_out.extend(out.datagrams);
            }
            for datagram in to_client.deliver(clock.now_millis()) {
                let out = client.receive(&clock, &datagram, addr(1)).unwrap();
                client_out.extend(out.datagrams);
            }
            client_out.extend(client.poll(&clock).unwrap().datagrams);
            server_out.extend(server.poll(&clock).unwrap().datagrams);
            if client.state() == State::Closing {
                break;
            }
            clock.advance(5);
        }
        assert_eq!(client.state(), State::Closing);
    }
}
