//! QUIC client for the RbxTransport edge (spec `docs/spec/quic-transport.md`).
//!
//! [`RtcioClient::connect`] resolves the edge, binds a UDP socket, wraps every
//! datagram in the caller's [`EdgeEnvelope`], performs a QUIC v1 / TLS 1.3
//! handshake with the certificate pinned by `cert_hashes`, and derives the
//! directional RtcIo session keys with the TLS exporter (§4.5).
//!
//! There is no application handshake frame: once the TLS handshake completes,
//! the first application bytes are a channel stream (rtcio-app §1). The QUIC
//! endpoint and all of its timers run on a dedicated thread with its own
//! current-thread Tokio runtime. The public API is synchronous: reliable
//! writes are queued to that thread, unreliable datagrams go through Quinn's
//! thread-safe connection handle, and inbound messages are delivered by
//! [`RtcioConnection::recv`] already deframed from the stream size prefix
//! (rtcio-app §4).

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use quinn::crypto::rustls::QuicClientConfig;
use quinn::{Endpoint, EndpointConfig, TokioRuntime};
use rustls::pki_types::ServerName;
use tokio::sync::mpsc as tokio_mpsc;

use crate::channel::{CHANNEL_HEADER_LEN, ChannelHeader, MessageFramer};
use crate::config::ClientConfig;
use crate::envelope::EdgeEnvelope;
use crate::error::RtcioError;
use crate::inbound::{InboundReceiver, InboundSender, RecvOutcome, TrySend, inbound_channel};
use crate::socket::EnvelopeSocket;
use crate::tls::PinnedServerCertVerifier;

/// TLS exporter label for the client-to-server RtcIo session key (spec §4.5).
pub const EXPORTER_LABEL_C2S: &[u8] = b"EXPORTER-RBX-session-crypto-c2s";

/// TLS exporter label for the server-to-client RtcIo session key (spec §4.5).
pub const EXPORTER_LABEL_S2C: &[u8] = b"EXPORTER-RBX-session-crypto-s2c";

/// Capacity of the per-channel outbound queue, in messages.
const STREAM_QUEUE: usize = 1024;

/// How long [`RtcioConnection::open_reliable`] waits for Quinn to grant a
/// bidirectional stream.
const OPEN_STREAM_TIMEOUT: Duration = Duration::from_secs(10);

/// Size of the buffer used to receive reliable-stream payload.
const READ_CHUNK: usize = 64 * 1024;

/// Directional 32-byte keys exported from the TLS 1.3 session
/// (quic-transport §4.5, rtcio-app §9.1).
///
/// The exporter is called twice on the same TLS session with an empty context:
/// `c2s` first, then `s2c`. The RtcIo layer installs them in that order into
/// its session crypto, which selects AES-256-GCM with key mode 0 on the client
/// (rtcio-app §9.2). Neither key is ever printed, and `SSLKEYLOGFILE` does not
/// capture the QUIC/TLS session (rtcio-app §10).
#[derive(Clone)]
pub struct ExporterKeys {
    /// `TLS-Exporter("EXPORTER-RBX-session-crypto-c2s", "", 32)`.
    pub c2s: [u8; 32],
    /// `TLS-Exporter("EXPORTER-RBX-session-crypto-s2c", "", 32)`.
    pub s2c: [u8; 32],
}

impl fmt::Debug for ExporterKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExporterKeys")
            .field("c2s", &"<redacted>")
            .field("s2c", &"<redacted>")
            .finish()
    }
}

/// Something the edge sent over the RtcIo connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RtcioEvent {
    /// A QUIC DATAGRAM carrying an unreliable-channel message.
    ///
    /// The payload excludes the seven-byte channel header, which the
    /// transport decoded into `app` and `channel`.
    Datagram {
        /// Application id from the channel header.
        app: u8,
        /// Channel id from the channel header.
        channel: u32,
        /// Bytes after the channel header.
        payload: Vec<u8>,
    },
    /// The peer opened a reliable channel: its seven-byte channel header
    /// arrived. The stream's messages follow as [`RtcioEvent::ReliableData`].
    ChannelOpened {
        /// Application id from the channel header.
        app: u8,
        /// Channel id from the channel header.
        channel: u32,
        /// QUIC stream index (`StreamId::index`) that opened the channel.
        stream: u64,
    },
    /// One complete message from a reliable bidirectional stream.
    ///
    /// The seven-byte channel header and the message's size prefix have
    /// already been consumed (rtcio-app §3, §4), so `data` is exactly the
    /// payload that was sent with
    /// [`ReliableChannel::send`](crate::ReliableChannel::send). The control
    /// channel's id is normalised to
    /// [`CONTROL_CHANNEL_SLOT`](crate::CONTROL_CHANNEL_SLOT).
    ReliableData {
        /// Application id from the channel header.
        app: u8,
        /// Channel id from the channel header.
        channel: u32,
        /// QUIC stream index (`StreamId::index`) carrying the message.
        stream: u64,
        /// Message payload, without its size prefix.
        data: Vec<u8>,
    },
    /// A reliable stream finished (the peer sent FIN or the stream errored).
    ReliableClosed {
        /// Application id from the channel header.
        app: u8,
        /// Channel id from the channel header.
        channel: u32,
        /// QUIC stream index (`StreamId::index`) that finished.
        stream: u64,
    },
    /// The QUIC connection is gone; no further events will arrive.
    ConnectionClosed {
        /// Peer application error code; absent for transport and local errors.
        application_code: Option<u64>,
        /// Quinn's description of the close or transport error.
        reason: String,
    },
}

/// A reliable RtcIo application channel (rtcio-app §3–§4).
///
/// Created by [`RtcioConnection::open_reliable`]. The seven-byte channel
/// header is written before any payload, and every [`ReliableChannel::send`]
/// is framed with the stream size prefix. Writes are queued to the transport
/// thread; inbound messages arrive through [`RtcioConnection::recv`].
#[derive(Debug)]
pub struct ReliableChannel {
    tx: tokio_mpsc::Sender<StreamMsg>,
}

impl ReliableChannel {
    /// Frame `payload` with the stream size prefix and queue it.
    ///
    /// Control and data streams both use the four-byte length the official
    /// client writes (rtcio-app §4, §8.14). This never
    /// blocks: the framed message is copied into a bounded queue of 1024
    /// messages and written by the transport thread. It returns
    /// [`RtcioError::Backpressure`] when that queue is full and
    /// [`RtcioError::ConnectionClosed`] once the stream is gone.
    pub fn send(&self, payload: &[u8]) -> Result<(), RtcioError> {
        let mut message = Vec::with_capacity(payload.len() + 8);
        crate::channel::write_native_message(payload, &mut message);
        self.tx
            .try_send(StreamMsg::Data(message))
            .map_err(send_error)
    }

    /// Finish the stream after every queued payload has been written.
    ///
    /// Dropping the channel also finishes it once the queue drains.
    pub fn finish(&self) -> Result<(), RtcioError> {
        self.tx.try_send(StreamMsg::Finish).map_err(send_error)
    }
}

fn send_error(error: tokio_mpsc::error::TrySendError<StreamMsg>) -> RtcioError {
    match error {
        tokio_mpsc::error::TrySendError::Full(_) => RtcioError::Backpressure,
        tokio_mpsc::error::TrySendError::Closed(_) => {
            RtcioError::ConnectionClosed("reliable channel writer stopped".to_owned())
        }
    }
}

/// Entry point for dialing an RbxTransport edge.
#[derive(Clone, Copy, Debug, Default)]
pub struct RtcioClient;

impl RtcioClient {
    /// Connect to the edge described by `config`, wrapping every datagram in
    /// `envelope`.
    ///
    /// Returns once the QUIC/TLS 1.3 handshake has completed, so
    /// [`RtcioConnection::exporter`] is immediately available. `timeout`
    /// bounds endpoint any handshake stage that can stall (DNS resolution
    /// happens before this function starts its own clock).
    ///
    /// The connection is pinned by `config.cert_hashes` (spec §4.4); a server
    /// certificate whose SHA-256 is not listed is refused with
    /// [`RtcioError::CertificatePinMismatch`].
    pub fn connect(
        config: &ClientConfig,
        envelope: Arc<dyn EdgeEnvelope>,
        timeout: Duration,
    ) -> Result<RtcioConnection, RtcioError> {
        validate_config(config)?;
        if timeout.is_zero() {
            return Err(RtcioError::InvalidConfig(
                "connect timeout must be non-zero".to_owned(),
            ));
        }
        let remote = resolve(config)?;
        let rejection = Arc::new(Mutex::new(None));
        let params = RuntimeParams {
            config: config.clone(),
            envelope,
            remote,
            timeout,
            rejection,
        };

        let (commands, command_rx) = tokio_mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Arc<Shared>, RtcioError>>();
        let thread_commands = commands.clone();
        let thread = std::thread::Builder::new()
            .name("rbx-rtcio".to_owned())
            .spawn(move || {
                let result = run(params, command_rx, ready_tx.clone(), thread_commands);
                if let Err(error) = result {
                    let _ = ready_tx.send(Err(error));
                }
            })
            .map_err(RtcioError::Io)?;

        match ready_rx.recv_timeout(timeout) {
            Ok(Ok(shared)) => Ok(RtcioConnection {
                shared,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = commands.send(Command::Shutdown);
                let _ = thread.join();
                Err(RtcioError::Timeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                Err(RtcioError::ConnectionClosed(
                    "transport thread exited before the handshake completed".to_owned(),
                ))
            }
        }
    }
}

/// A live RtcIo connection to the RbxTransport edge.
///
/// Dropping it shuts the transport thread down and closes the QUIC
/// connection. Use [`RtcioConnection::recv`] from a single consumer; methods
/// are otherwise safe to call from any thread.
pub struct RtcioConnection {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for RtcioConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RtcioConnection")
            .field("remote_address", &self.shared.connection.remote_address())
            .finish_non_exhaustive()
    }
}

impl RtcioConnection {
    /// Open a reliable bidirectional stream and write its seven-byte channel
    /// header (rtcio-app §3).
    ///
    /// `app` is the application id (see the `APP_*` constants; the edge parser
    /// accepts `0..=8`) and `channel` the channel id. The control channel may
    /// be requested as [`CONTROL_CHANNEL_ID`](crate::CONTROL_CHANNEL_ID) or
    /// [`CONTROL_CHANNEL_SLOT`](crate::CONTROL_CHANNEL_SLOT); the wire header
    /// carries the `"ctrl"` id and inbound events report the internal slot.
    /// The returned handle only writes framed messages; inbound messages
    /// surface through [`RtcioConnection::recv`].
    pub fn open_reliable(&self, app: u8, channel: u32) -> Result<ReliableChannel, RtcioError> {
        let (response, answer) = mpsc::channel();
        self.shared
            .commands
            .send(Command::OpenReliable {
                app,
                channel,
                response,
            })
            .map_err(|_| {
                RtcioError::ConnectionClosed("the transport thread is not running".to_owned())
            })?;
        match answer.recv_timeout(OPEN_STREAM_TIMEOUT) {
            Ok(Ok(tx)) => Ok(ReliableChannel { tx }),
            Ok(Err(error)) => Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(RtcioError::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RtcioError::ConnectionClosed(
                "the transport thread stopped while opening a stream".to_owned(),
            )),
        }
    }

    /// Send an unreliable-channel message as one QUIC DATAGRAM.
    ///
    /// The seven-byte channel header precedes `payload` on the wire. The
    /// datagram prefix is still OPEN in the specs (quic-transport §6.3,
    /// rtcio-app §13), so this transport uses the confirmed channel-header
    /// shape until a live capture says otherwise.
    pub fn send_datagram(&self, app: u8, channel: u32, payload: &[u8]) -> Result<(), RtcioError> {
        let header = ChannelHeader::new(app, channel).encode();
        let mut datagram = Vec::with_capacity(header.len() + payload.len());
        datagram.extend_from_slice(&header);
        datagram.extend_from_slice(payload);
        let len = datagram.len();
        let Some(max) = self.shared.connection.max_datagram_size() else {
            return Err(RtcioError::DatagramsUnsupported);
        };
        if len > max {
            return Err(RtcioError::DatagramTooLarge { len, max });
        }
        match self.shared.connection.send_datagram(datagram.into()) {
            Ok(()) => Ok(()),
            Err(quinn::SendDatagramError::UnsupportedByPeer)
            | Err(quinn::SendDatagramError::Disabled) => Err(RtcioError::DatagramsUnsupported),
            Err(quinn::SendDatagramError::TooLarge) => {
                Err(RtcioError::DatagramTooLarge { len, max })
            }
            Err(quinn::SendDatagramError::ConnectionLost(error)) => {
                Err(RtcioError::ConnectionClosed(error.to_string()))
            }
        }
    }

    /// Wait up to `timeout` for the next event.
    ///
    /// Events are delivered in FIFO order from a bounded queue (rtcio-app
    /// §16.3–§16.4). A reliable stream waits for room when the queue is full,
    /// so a slow consumer applies backpressure to the peer; an unreliable
    /// datagram is dropped instead. Channel and connection lifecycle events
    /// are always queued. Returns `Ok(None)` when the timeout elapses and an
    /// error only when the event stream itself is gone. Only one consumer may
    /// call this at a time.
    pub fn recv(&self, timeout: Duration) -> Result<Option<RtcioEvent>, RtcioError> {
        match self.shared.events.recv(timeout) {
            RecvOutcome::Event(event) => Ok(Some(event)),
            RecvOutcome::Timeout => Ok(None),
            RecvOutcome::Closed => Err(RtcioError::ConnectionClosed(
                "the transport event stream ended".to_owned(),
            )),
        }
    }

    /// Derive the directional RtcIo session keys from the TLS session
    /// (spec §4.5).
    ///
    /// The handshake has already completed when [`RtcioClient::connect`]
    /// returns, so this call does not wait; `timeout` is validated but only
    /// rejects non-positive or non-finite values. The exporter runs twice with
    /// an empty context and 32-byte outputs, `c2s` first and `s2c` second
    /// (rtcio-app §9.1); install them in that order with AES-256-GCM and key
    /// mode 0 (rtcio-app §9.2).
    pub fn exporter(&self, timeout: f64) -> Result<ExporterKeys, RtcioError> {
        if !timeout.is_finite() || timeout <= 0.0 {
            return Err(RtcioError::InvalidConfig(
                "exporter timeout must be finite and positive".to_owned(),
            ));
        }
        // rtcio-app.md §9.1: c2s first, then s2c, empty context, 32 bytes each.
        let mut c2s = [0u8; 32];
        let mut s2c = [0u8; 32];
        self.shared
            .connection
            .export_keying_material(&mut c2s, EXPORTER_LABEL_C2S, &[])
            .map_err(|error| RtcioError::Tls(format!("c2s exporter failed: {error:?}")))?;
        self.shared
            .connection
            .export_keying_material(&mut s2c, EXPORTER_LABEL_S2C, &[])
            .map_err(|error| RtcioError::Tls(format!("s2c exporter failed: {error:?}")))?;
        Ok(ExporterKeys { c2s, s2c })
    }
}

impl Drop for RtcioConnection {
    fn drop(&mut self) {
        let _ = self.shared.commands.send(Command::Shutdown);
        // Wake reliable readers waiting for queue room and stop new events
        // before the transport thread is joined.
        self.shared.events.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Shared state between the public handle and the transport thread.
struct Shared {
    commands: tokio_mpsc::UnboundedSender<Command>,
    connection: quinn::Connection,
    events: InboundReceiver,
}

/// Work for the transport thread's command loop.
enum Command {
    OpenReliable {
        app: u8,
        channel: u32,
        response: Sender<Result<tokio_mpsc::Sender<StreamMsg>, RtcioError>>,
    },
    Shutdown,
}

/// A queued reliable-stream write.
#[derive(Debug)]
enum StreamMsg {
    Data(Vec<u8>),
    Finish,
}

/// Everything the transport thread needs to build the endpoint.
struct RuntimeParams {
    config: ClientConfig,
    envelope: Arc<dyn EdgeEnvelope>,
    remote: SocketAddr,
    timeout: Duration,
    rejection: Arc<Mutex<Option<[u8; 32]>>>,
}

/// Body of the dedicated transport thread: build the endpoint, handshake,
/// publish the shared handle, then serve commands until shutdown.
fn run(
    params: RuntimeParams,
    mut commands: tokio_mpsc::UnboundedReceiver<Command>,
    ready: Sender<Result<Arc<Shared>, RtcioError>>,
    command_sender: tokio_mpsc::UnboundedSender<Command>,
) -> Result<(), RtcioError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(RtcioError::Io)?;
    runtime.block_on(async move {
        let endpoint = build_endpoint(&params)?;
        let client_config = build_client_config(&params)?;
        let connecting = endpoint
            .connect_with(client_config, params.remote, &params.config.sni)
            .map_err(|error| RtcioError::Handshake(format!("QUIC connect: {error}")))?;
        let connection = match tokio::time::timeout(params.timeout, connecting).await {
            Ok(Ok(connection)) => connection,
            Ok(Err(error)) => {
                if let Ok(mut slot) = params.rejection.lock()
                    && let Some(presented_sha256) = slot.take()
                {
                    return Err(RtcioError::CertificatePinMismatch { presented_sha256 });
                }
                return Err(RtcioError::Handshake(error.to_string()));
            }
            Err(_elapsed) => return Err(RtcioError::Timeout),
        };

        let (events, event_rx) = inbound_channel();
        tokio::spawn(read_datagrams(connection.clone(), events.clone()));
        tokio::spawn(accept_streams(connection.clone(), events.clone()));
        tokio::spawn(accept_uni_streams(connection.clone(), events.clone()));
        tokio::spawn(watch_closed(connection.clone(), events.clone()));

        let shared = Arc::new(Shared {
            commands: command_sender,
            connection: connection.clone(),
            events: event_rx,
        });
        if ready.send(Ok(shared)).is_err() {
            return Ok(());
        }

        while let Some(command) = commands.recv().await {
            match command {
                Command::Shutdown => break,
                Command::OpenReliable {
                    app,
                    channel,
                    response,
                } => {
                    // Opened in command order so stream ids follow the
                    // caller's channel order, as the edge sees from the
                    // official client (rtcio-app.md §8.14).
                    let result = open_stream(connection.clone(), app, channel).await;
                    let _ = response.send(result);
                }
            }
        }
        drop(events);
        drop(endpoint);
        Ok(())
    })
}

/// Build the UDP endpoint with its socket wrapped in the edge envelope.
fn build_endpoint(params: &RuntimeParams) -> Result<Endpoint, RtcioError> {
    let runtime: Arc<dyn quinn::Runtime> = Arc::new(TokioRuntime);
    let bind = if params.remote.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    let socket = UdpSocket::bind(bind).map_err(RtcioError::Io)?;
    socket.set_nonblocking(true).map_err(RtcioError::Io)?;
    let inner = runtime.wrap_udp_socket(socket).map_err(RtcioError::Io)?;
    let socket = Arc::new(EnvelopeSocket::new(inner, params.envelope.clone()));
    // The official client uses 20-byte connection ids (rtcio-app.md §8.14).
    let mut endpoint_config = EndpointConfig::default();
    endpoint_config.cid_generator(|| Box::new(LongCidGenerator));
    // The official client advertises no `max_udp_payload_size`, i.e. the
    // 65527-byte default (rtcio-app.md §8.14).
    endpoint_config
        .max_udp_payload_size(65527)
        .map_err(|_| RtcioError::InvalidConfig("max_udp_payload_size".to_owned()))?;
    Endpoint::new_with_abstract_socket(endpoint_config, None, socket, runtime)
        .map_err(RtcioError::Io)
}

/// Issues random 20-byte connection ids, the length the official client uses.
struct LongCidGenerator;

/// The official client's connection-id length (rtcio-app.md §8.14).
const CLIENT_CID_LEN: usize = 20;

impl quinn::ConnectionIdGenerator for LongCidGenerator {
    fn generate_cid(&mut self) -> quinn::ConnectionId {
        let mut bytes = [0u8; CLIENT_CID_LEN];
        // A failure leaves zeros, which only weakens unlinkability of this
        // one id.
        let _ = getrandom::fill(&mut bytes);
        quinn::ConnectionId::new(&bytes)
    }

    fn cid_len(&self) -> usize {
        CLIENT_CID_LEN
    }

    fn cid_lifetime(&self) -> Option<Duration> {
        None
    }
}

/// Build the QUIC client configuration: TLS 1.3, pinned leaf, configured ALPN.
fn build_client_config(params: &RuntimeParams) -> Result<quinn::ClientConfig, RtcioError> {
    // The ring provider's classical TLS 1.3 suites match the pinned client; the
    // post-quantum hybrid provider is not part of the RbxTransport edge.
    // rustls 0.23.48 orders its default groups SECP384R1, X25519, SECP256R1 and
    // sends a key share only for the first: the edge then answers a
    // HelloRetryRequest for X25519 and ignores the second ClientHello. The
    // official client's first ClientHello carries an X25519 share
    // (`rtcio-prefix.md` §4), so pin the group order explicitly.
    #[allow(deprecated)]
    let mut provider = rustls::crypto::ring::default_provider();
    provider.kx_groups = vec![
        rustls::crypto::ring::kx_group::X25519,
        rustls::crypto::ring::kx_group::SECP256R1,
        rustls::crypto::ring::kx_group::SECP384R1,
    ];
    let provider = Arc::new(provider);
    let verifier = Arc::new(PinnedServerCertVerifier::new(
        params.config.cert_hashes.clone(),
        provider.clone(),
        params.rejection.clone(),
    ));
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| RtcioError::Tls(format!("TLS 1.3 is unavailable: {error}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    tls.alpn_protocols = vec![params.config.alpn.clone()];
    tls.enable_sni = true;
    let crypto = QuicClientConfig::try_from(tls)
        .map_err(|error| RtcioError::Tls(format!("QUIC client crypto: {error}")))?;
    // RUPP wraps every QUIC datagram with a 31-byte header (spec §3). Keep
    // the whole UDP datagram within the 1452-byte IPv4/IPv6 Ethernet payload
    // so the envelope never pushes a maximum-size QUIC datagram into
    // fragmentation.
    let mut mtu = quinn::MtuDiscoveryConfig::default();
    mtu.upper_bound(1421);
    let mut transport = quinn::TransportConfig::default();
    transport.mtu_discovery_config(Some(mtu));
    // The official client's transport parameters (`rtcio-app.md` §8.14): the
    // server opens a unidirectional stream per outbound burst, so the
    // default 100-stream credit runs out during the join and the server
    // closes with reason 262. No bidirectional streams are offered.
    transport.max_concurrent_uni_streams(quinn::VarInt::from_u32(1024));
    transport.max_concurrent_bidi_streams(quinn::VarInt::from_u32(0));
    transport.stream_receive_window(quinn::VarInt::from_u32(32_000_000));
    transport.receive_window(quinn::VarInt::from_u32(224_010_000));
    transport.max_idle_timeout(Some(quinn::IdleTimeout::from(quinn::VarInt::from_u32(
        20_000,
    ))));
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(Arc::new(transport));
    Ok(config)
}

fn validate_config(config: &ClientConfig) -> Result<(), RtcioError> {
    if config.edge_host.is_empty() {
        return Err(RtcioError::InvalidConfig("edge_host is empty".to_owned()));
    }
    if config.edge_port == 0 {
        return Err(RtcioError::InvalidConfig("edge_port is zero".to_owned()));
    }
    if config.sni.is_empty() {
        return Err(RtcioError::InvalidConfig("sni is empty".to_owned()));
    }
    // The SNI is the qdmux hostname; never echo it, because its first label is
    // a token (spec §2.3).
    if ServerName::try_from(config.sni.clone()).is_err() {
        return Err(RtcioError::InvalidConfig(
            "sni is not a valid TLS server name".to_owned(),
        ));
    }
    if config.cert_hashes.is_empty() {
        return Err(RtcioError::InvalidConfig(
            "cert_hashes is empty; the edge certificate cannot be pinned".to_owned(),
        ));
    }
    if config.alpn.is_empty() {
        return Err(RtcioError::InvalidConfig("alpn is empty".to_owned()));
    }
    Ok(())
}

fn resolve(config: &ClientConfig) -> Result<SocketAddr, RtcioError> {
    (config.edge_host.as_str(), config.edge_port)
        .to_socket_addrs()
        .map_err(RtcioError::Io)?
        .next()
        .ok_or_else(|| RtcioError::InvalidConfig("edge host resolved to no address".to_owned()))
}

/// Opens one client channel.
///
/// The official client writes every channel, `ctrl` included, on a
/// unidirectional stream; the edge answers on unidirectional streams of its
/// own (rtcio-app.md §8.14), so nothing is read back from this one.
async fn open_stream(
    connection: quinn::Connection,
    app: u8,
    channel: u32,
) -> Result<tokio_mpsc::Sender<StreamMsg>, RtcioError> {
    let mut send = connection
        .open_uni()
        .await
        .map_err(|error| RtcioError::Stream(format!("opening a stream: {error}")))?;
    send.write_all(&ChannelHeader::new(app, channel).encode())
        .await
        .map_err(|error| RtcioError::Stream(format!("writing the channel header: {error}")))?;
    let (payload_tx, payload_rx) = tokio_mpsc::channel(STREAM_QUEUE);
    tokio::spawn(write_stream(send, payload_rx));
    Ok(payload_tx)
}

async fn write_stream(mut send: quinn::SendStream, mut payloads: tokio_mpsc::Receiver<StreamMsg>) {
    let mut pacer = Pacer::new();
    while let Some(message) = payloads.recv().await {
        match message {
            StreamMsg::Data(data) => {
                for chunk in data.chunks(pacer.chunk()) {
                    if pacer.rate() > 0 {
                        pacer.wait(chunk.len()).await;
                    }
                    let started = std::time::Instant::now();
                    if send.write_all(chunk).await.is_err() {
                        return;
                    }
                    if std::env::var_os("RUSTBLOX_MATRIX_TXFRAME").is_some() {
                        eprintln!("chunk end={} took={:?}", data.len(), started.elapsed());
                    }
                }
            }
            StreamMsg::Finish => break,
        }
    }
    let _ = send.finish();
}

/// Largest slice handed to [`quinn::SendStream::write_all`] in one call.
///
/// One slice fills one QUIC datagram at the default MTU, so the sender wakes
/// between datagrams instead of emitting a whole congestion window in one
/// burst.
const PACE_CHUNK: usize = 1152;

/// How a reliable stream spaces its writes.
///
/// Quinn 0.11 has no send pacing: a large write is emitted as a full
/// congestion window of back-to-back datagrams. A 10 KB join request becomes
/// eleven MTU datagrams in under a millisecond, which a policed path drops
/// wholesale — and because the tail carries the highest packet numbers, no
/// later acknowledgment can declare it lost, so the loss is never repaired.
/// This pacer spreads the same bytes over time, mirroring the pacing a
/// production QUIC sender applies, and ramps back up so bulk traffic is not
/// held to the join rate.
struct Pacer {
    /// Starting rate for this stream, from the environment or the default.
    base: u64,
    /// Bytes per second for the next write; zero disables pacing.
    rate: u64,
    /// Bytes written on this stream so far, for the ramp.
    sent: u64,
    /// Earliest instant the next write may start.
    next: Option<Instant>,
}

impl Pacer {
    /// Rate pacing starts at, in bytes per second.
    const BASE_RATE: u64 = 32 * 1024;
    /// Bytes of ramp before the rate doubles.
    const RAMP_BYTES: u64 = 4 * 1024;
    /// Rate the ramp stops at, in bytes per second.
    const MAX_RATE: u64 = 4 * 1024 * 1024;

    fn new() -> Self {
        // `RUSTBLOX_RTCIO_PACE_BPS` sets the starting rate; `0` disables
        // pacing entirely.
        let base = std::env::var("RUSTBLOX_RTCIO_PACE_BPS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(Self::BASE_RATE);
        Self {
            base,
            rate: base,
            sent: 0,
            next: None,
        }
    }

    /// Slice size for the current write.
    const fn chunk(&self) -> usize {
        PACE_CHUNK
    }

    /// Current rate in bytes per second.
    const fn rate(&self) -> u64 {
        self.rate
    }

    /// Sleeps until `bytes` more may be written, then accounts them.
    async fn wait(&mut self, bytes: usize) {
        let now = Instant::now();
        let start = self.next.map_or(now, |next| next.max(now));
        if start > now {
            tokio::time::sleep(start - now).await;
        }
        let seconds = bytes as f64 / self.rate as f64;
        self.next = Some(start + Duration::from_secs_f64(seconds));
        self.sent = self.sent.saturating_add(bytes as u64);
        self.rate = Self::ramped_rate(self.base, self.sent);
    }

    /// Rate after `sent` bytes have been written on one stream.
    fn ramped_rate(base: u64, sent: u64) -> u64 {
        let steps = (sent / Self::RAMP_BYTES).min(16);
        base.saturating_mul(1u64 << steps).min(Self::MAX_RATE)
    }
}

async fn read_stream(
    mut recv: quinn::RecvStream,
    app: u8,
    channel: u32,
    stream: u64,
    events: InboundSender,
) {
    let mut framer = MessageFramer::new();
    let mut chunk = vec![0u8; READ_CHUNK];
    let mut first_chunk = true;
    loop {
        match recv.read(&mut chunk).await {
            Ok(Some(count)) if count > 0 => {
                if first_chunk {
                    log::debug!(
                        "rbx-rtcio: reliable stream app={app} channel=0x{channel:08x} \
                         stream={stream} first bytes={}",
                        hex(&chunk[..count])
                    );
                    first_chunk = false;
                }
                framer.push(&chunk[..count]);
                while let Some(message) = framer.next_message() {
                    let data = message.to_vec();
                    // Waiting here leaves the rest of the stream in QUIC's
                    // receive window, so a slow consumer pushes back on the
                    // peer instead of growing this queue without bound.
                    if !events
                        .send_payload(RtcioEvent::ReliableData {
                            app,
                            channel,
                            stream,
                            data,
                        })
                        .await
                    {
                        return;
                    }
                }
                if framer.overflowed() {
                    log::debug!("rbx-rtcio: reliable-stream message exceeds the framing limit");
                    let _ = recv.stop(0u32.into());
                    break;
                }
            }
            Ok(_) => break,
            Err(_) => break,
        }
    }
    let _ = events.send_lifecycle(RtcioEvent::ReliableClosed {
        app,
        channel,
        stream,
    });
}

async fn read_datagrams(connection: quinn::Connection, events: InboundSender) {
    while let Ok(datagram) = connection.read_datagram().await {
        match ChannelHeader::decode_prefix(datagram.as_ref()) {
            Some((header, payload)) => {
                let len = payload.len();
                match events.try_send_datagram(header.app, header.channel, payload) {
                    TrySend::Queued => {}
                    TrySend::Full => log::debug!(
                        "rbx-rtcio: inbound receive queue is full; dropped a {len}-byte DATAGRAM"
                    ),
                    TrySend::Closed => break,
                }
            }
            None => log::debug!(
                "rbx-rtcio: ignoring a {} byte DATAGRAM without an RtcIo channel header",
                datagram.len()
            ),
        }
    }
}

async fn accept_streams(connection: quinn::Connection, events: InboundSender) {
    while let Ok((send, mut recv)) = connection.accept_bi().await {
        let events = events.clone();
        let stream = recv.id().index();
        tokio::spawn(async move {
            let mut header = [0u8; CHANNEL_HEADER_LEN];
            if recv.read_exact(&mut header).await.is_err() {
                return;
            }
            let Some(header) = ChannelHeader::decode(&header) else {
                log::debug!("rbx-rtcio: peer stream without a valid RtcIo channel header");
                return;
            };
            if !events.send_lifecycle(RtcioEvent::ChannelOpened {
                app: header.app,
                channel: header.channel,
                stream,
            }) {
                return;
            }
            read_stream(recv, header.app, header.channel, stream, events).await;
            drop(send);
        });
    }
}

/// Reads server-initiated unidirectional streams.
///
/// The live edge answers each client channel on its own unidirectional
/// stream: the 7-byte RtcIo channel header, then size-prefixed messages. The
/// client-initiated bidirectional stream carries only the client's direction.
async fn accept_uni_streams(connection: quinn::Connection, events: InboundSender) {
    log::debug!("rbx-rtcio: waiting for server uni streams");
    while let Ok(mut recv) = connection.accept_uni().await {
        log::debug!("rbx-rtcio: server uni stream opened");
        // Read the header in the accept loop: the edge can close the
        // connection immediately after opening these streams, and a spawned
        // task may lose the race against the close.
        let mut header = [0u8; CHANNEL_HEADER_LEN];
        if recv.read_exact(&mut header).await.is_err() {
            log::debug!("rbx-rtcio: server uni stream ended before its header");
            continue;
        }
        let stream = recv.id().index();
        let Some(header) = ChannelHeader::decode(&header) else {
            log::debug!(
                "rbx-rtcio: peer uni stream without a valid RtcIo channel header: {}",
                hex(&header)
            );
            continue;
        };
        log::debug!(
            "rbx-rtcio: server uni channel app={} channel=0x{:08x} stream={stream}",
            header.app,
            header.channel
        );
        if !events.send_lifecycle(RtcioEvent::ChannelOpened {
            app: header.app,
            channel: header.channel,
            stream,
        }) {
            return;
        }
        let events = events.clone();
        tokio::spawn(async move {
            read_stream(recv, header.app, header.channel, stream, events).await;
        });
    }
    log::debug!("rbx-rtcio: server uni stream acceptance ended");
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

async fn watch_closed(connection: quinn::Connection, events: InboundSender) {
    let error = connection.closed().await;
    let application_code = match &error {
        quinn::ConnectionError::ApplicationClosed(close) => Some(close.error_code.into_inner()),
        _ => None,
    };
    let detail = describe_close(&error);
    log::warn!("rbx-rtcio: QUIC connection closed: {detail}");
    let _ = events.send_lifecycle(RtcioEvent::ConnectionClosed {
        application_code,
        reason: detail,
    });
}

/// Renders a [`quinn::ConnectionError`] with every wire field.
///
/// The transport form carries an error code, the frame type that tripped it and
/// the peer's reason bytes; the application form carries the peer's
/// application code and reason bytes. Quinn's own `Display` prints the
/// application code, but a transport close only prints its bare number, so the
/// code, its hexadecimal form, the frame and the reason are spelled out here.
fn describe_close(error: &quinn::ConnectionError) -> String {
    use quinn::ConnectionError as E;
    match error {
        E::ConnectionClosed(close) => format!(
            "peer transport close code {} (0x{:x}) frame {} reason {:?}",
            close.error_code,
            u64::from(close.error_code),
            close
                .frame_type
                .map_or_else(|| "none".to_owned(), |frame| frame.to_string()),
            close.reason
        ),
        E::ApplicationClosed(close) => format!(
            "peer application close code {} (0x{:x}) domain 0x{:x} reason-word 0x{:x} \
             reason {:?}",
            close.error_code,
            close.error_code.into_inner(),
            (close.error_code.into_inner() >> 32) as u32,
            close.error_code.into_inner() as u32,
            String::from_utf8_lossy(&close.reason)
        ),
        E::TransportError(transport) => format!(
            "transport error code {} (0x{:x}) frame {} reason {:?}",
            transport.code,
            u64::from(transport.code),
            transport
                .frame
                .map_or_else(|| "none".to_owned(), |frame| frame.to_string()),
            transport.reason
        ),
        E::VersionMismatch => "peer does not implement a supported version".to_owned(),
        E::Reset => "reset by peer".to_owned(),
        E::TimedOut => "timed out".to_owned(),
        E::LocallyClosed => "closed locally".to_owned(),
        E::CidsExhausted => "connection ids exhausted".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Instant;

    #[test]
    fn the_pacer_ramps_its_rate_with_the_bytes_written() {
        assert_eq!(Pacer::ramped_rate(Pacer::BASE_RATE, 0), 32 * 1024);
        assert_eq!(Pacer::ramped_rate(Pacer::BASE_RATE, 4095), 32 * 1024);
        assert_eq!(Pacer::ramped_rate(Pacer::BASE_RATE, 4096), 64 * 1024);
        assert_eq!(Pacer::ramped_rate(Pacer::BASE_RATE, 8192), 128 * 1024);
        assert_eq!(
            Pacer::ramped_rate(Pacer::BASE_RATE, u64::MAX),
            4 * 1024 * 1024
        );
        // An accelerated start keeps its multiplier all the way up.
        assert_eq!(Pacer::ramped_rate(256 * 1024, 0), 256 * 1024);
        assert_eq!(Pacer::ramped_rate(256 * 1024, 4096), 512 * 1024);
        assert_eq!(Pacer::ramped_rate(u64::MAX, 0), Pacer::MAX_RATE);
    }

    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use sha2::{Digest, Sha256};

    use super::*;

    /// Self-signed P-256 test certificate generated for this crate only (not
    /// Roblox material), valid 2026-12-12 to 2036-12-09.
    const TEST_CERT_DER: &[u8] = &[
        0x30, 0x82, 0x01, 0x95, 0x30, 0x82, 0x01, 0x3c, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x14,
        0x50, 0x91, 0x07, 0x68, 0x8f, 0x4f, 0x72, 0xa8, 0x16, 0x6f, 0xae, 0x87, 0x12, 0xb5, 0x54,
        0x80, 0x5c, 0xbd, 0x57, 0xe3, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04,
        0x03, 0x02, 0x30, 0x22, 0x31, 0x20, 0x30, 0x1e, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x17,
        0x72, 0x62, 0x78, 0x2d, 0x72, 0x74, 0x63, 0x69, 0x6f, 0x20, 0x6c, 0x6f, 0x6f, 0x70, 0x62,
        0x61, 0x63, 0x6b, 0x20, 0x74, 0x65, 0x73, 0x74, 0x30, 0x1e, 0x17, 0x0d, 0x32, 0x36, 0x31,
        0x32, 0x31, 0x32, 0x31, 0x39, 0x33, 0x34, 0x33, 0x33, 0x5a, 0x17, 0x0d, 0x33, 0x36, 0x31,
        0x32, 0x30, 0x39, 0x31, 0x39, 0x33, 0x34, 0x33, 0x33, 0x5a, 0x30, 0x22, 0x31, 0x20, 0x30,
        0x1e, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x17, 0x72, 0x62, 0x78, 0x2d, 0x72, 0x74, 0x63,
        0x69, 0x6f, 0x20, 0x6c, 0x6f, 0x6f, 0x70, 0x62, 0x61, 0x63, 0x6b, 0x20, 0x74, 0x65, 0x73,
        0x74, 0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
        0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04, 0xd9, 0xf4,
        0x13, 0xe0, 0x0c, 0x63, 0x0a, 0x5a, 0x34, 0xbb, 0x3f, 0x26, 0x5f, 0x0b, 0x1b, 0x97, 0x89,
        0x68, 0x06, 0xb6, 0x2f, 0x4b, 0x5a, 0xcf, 0x16, 0x85, 0x85, 0x39, 0x99, 0x0d, 0x2a, 0x7e,
        0x73, 0xa6, 0xff, 0x59, 0x7e, 0x18, 0xbb, 0xdd, 0x30, 0xb9, 0x0a, 0x47, 0x84, 0x7b, 0x4e,
        0x3c, 0x55, 0x1d, 0x8e, 0x6a, 0xe4, 0xc5, 0x71, 0x72, 0xeb, 0x1e, 0x5f, 0x57, 0xdc, 0xc8,
        0x53, 0x1c, 0xa3, 0x50, 0x30, 0x4e, 0x30, 0x1d, 0x06, 0x03, 0x55, 0x1d, 0x0e, 0x04, 0x16,
        0x04, 0x14, 0x14, 0x8e, 0xa0, 0x3d, 0x73, 0x1f, 0xce, 0xed, 0x76, 0x48, 0x30, 0x26, 0xdc,
        0xf2, 0x90, 0xbf, 0x73, 0xba, 0xae, 0x90, 0x30, 0x1f, 0x06, 0x03, 0x55, 0x1d, 0x23, 0x04,
        0x18, 0x30, 0x16, 0x80, 0x14, 0x14, 0x8e, 0xa0, 0x3d, 0x73, 0x1f, 0xce, 0xed, 0x76, 0x48,
        0x30, 0x26, 0xdc, 0xf2, 0x90, 0xbf, 0x73, 0xba, 0xae, 0x90, 0x30, 0x0c, 0x06, 0x03, 0x55,
        0x1d, 0x13, 0x01, 0x01, 0xff, 0x04, 0x02, 0x30, 0x00, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86,
        0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x03, 0x47, 0x00, 0x30, 0x44, 0x02, 0x20, 0x35, 0x15,
        0x5a, 0x1d, 0x83, 0x29, 0x30, 0xf3, 0x95, 0xc0, 0x67, 0x1b, 0xf6, 0x26, 0xad, 0xd9, 0x99,
        0xce, 0x07, 0xa1, 0xa1, 0x82, 0x3a, 0x20, 0xe8, 0x92, 0xc5, 0x32, 0xfd, 0x85, 0xe1, 0x53,
        0x02, 0x20, 0x0b, 0xb7, 0x27, 0xbc, 0x00, 0xad, 0xc8, 0x33, 0x5b, 0x32, 0x80, 0xcd, 0x96,
        0x21, 0x25, 0x36, 0xb1, 0x00, 0x26, 0xe4, 0xe8, 0xee, 0x03, 0xa4, 0x13, 0x4e, 0x1f, 0xab,
        0xab, 0xcd, 0x26, 0xb4,
    ];

    /// PKCS#8 private key for [`TEST_CERT_DER`].
    const TEST_KEY_DER: &[u8] = &[
        0x30, 0x81, 0x87, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d,
        0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x6d, 0x30,
        0x6b, 0x02, 0x01, 0x01, 0x04, 0x20, 0x08, 0x0e, 0x5f, 0xd4, 0x53, 0x19, 0xa0, 0xcd, 0x96,
        0xcc, 0x7e, 0xd8, 0xa9, 0x75, 0x75, 0x21, 0x25, 0xd8, 0x40, 0xba, 0xc0, 0x5d, 0x82, 0xfa,
        0xe3, 0x34, 0x48, 0xfd, 0xa6, 0xea, 0xdb, 0x09, 0xa1, 0x44, 0x03, 0x42, 0x00, 0x04, 0xd9,
        0xf4, 0x13, 0xe0, 0x0c, 0x63, 0x0a, 0x5a, 0x34, 0xbb, 0x3f, 0x26, 0x5f, 0x0b, 0x1b, 0x97,
        0x89, 0x68, 0x06, 0xb6, 0x2f, 0x4b, 0x5a, 0xcf, 0x16, 0x85, 0x85, 0x39, 0x99, 0x0d, 0x2a,
        0x7e, 0x73, 0xa6, 0xff, 0x59, 0x7e, 0x18, 0xbb, 0xdd, 0x30, 0xb9, 0x0a, 0x47, 0x84, 0x7b,
        0x4e, 0x3c, 0x55, 0x1d, 0x8e, 0x6a, 0xe4, 0xc5, 0x71, 0x72, 0xeb, 0x1e, 0x5f, 0x57, 0xdc,
        0xc8, 0x53, 0x1c,
    ];

    /// RUPP test double (spec §3 layout, fixed token and endpoint). Only the
    /// prefix is modelled; token acceptance is the live edge's job.
    struct TestEnvelope;

    impl EdgeEnvelope for TestEnvelope {
        fn wrap(&self, inner: &[u8], out: &mut Vec<u8>) {
            out.clear();
            out.extend_from_slice(&[0x01, 0x00, 0x00, 0x1f]);
            out.extend_from_slice(&[0x01, 0x11, 0x01]);
            out.extend_from_slice(&[0x42; 16]);
            out.extend_from_slice(&[0x02, 0x06]);
            out.extend_from_slice(&[10, 206, 17, 140, 0xcc, 0x20]);
            out.extend_from_slice(inner);
        }

        fn unwrap<'q>(&self, datagram: &'q [u8]) -> Option<&'q [u8]> {
            let len = u16::from_be_bytes([*datagram.get(2)?, *datagram.get(3)?]) as usize;
            if datagram.len() > len && len >= 4 && datagram.starts_with(&[0x01, 0x00]) {
                Some(&datagram[len..])
            } else {
                None
            }
        }
    }

    #[derive(Debug)]
    enum ServerEvent {
        Addr(SocketAddr),
        Alpn(Option<Vec<u8>>),
        Exporter {
            c2s: [u8; 32],
            s2c: [u8; 32],
        },
        Datagram(Vec<u8>),
        Stream {
            header: [u8; 7],
            stream_bytes: Vec<u8>,
            messages: Vec<Vec<u8>>,
        },
        HandshakeFailed(String),
    }

    fn test_server_config() -> quinn::ServerConfig {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("TLS 1.3")
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(TEST_CERT_DER.to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(TEST_KEY_DER.to_vec())),
            )
            .expect("test certificate");
        tls.alpn_protocols = vec![b"rbx-rtcio".to_vec()];
        quinn::ServerConfig::with_crypto(Arc::new(
            quinn::crypto::rustls::QuicServerConfig::try_from(tls)
                .expect("QUIC server configuration"),
        ))
    }

    fn test_endpoint(server: Option<quinn::ServerConfig>) -> Endpoint {
        let runtime: Arc<dyn quinn::Runtime> = Arc::new(TokioRuntime);
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind loopback");
        socket.set_nonblocking(true).expect("nonblocking socket");
        let inner = runtime.wrap_udp_socket(socket).expect("wrap UDP socket");
        let socket = Arc::new(EnvelopeSocket::new(inner, Arc::new(TestEnvelope)));
        Endpoint::new_with_abstract_socket(EndpointConfig::default(), server, socket, runtime)
            .expect("loopback endpoint")
    }

    fn test_client_config(addr: SocketAddr, cert_hash: [u8; 32]) -> ClientConfig {
        let mut config = ClientConfig::new(addr.ip().to_string(), addr.port());
        config.token = [0x42; 16];
        config.machine_address = [10, 206, 17, 140];
        config.server_port = 0xcc20;
        config.sni = "localhost".to_owned();
        config.cert_hashes = vec![cert_hash];
        config
    }

    fn spawn_server() -> (
        SocketAddr,
        mpsc::Receiver<ServerEvent>,
        JoinHandle<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (events, event_rx) = mpsc::channel();
        let (stop, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let handle = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("server runtime");
            runtime.block_on(async move {
                let endpoint = test_endpoint(Some(test_server_config()));
                let addr = endpoint.local_addr().expect("server address");
                let _ = events.send(ServerEvent::Addr(addr));
                let Some(incoming) = endpoint.accept().await else {
                    return;
                };
                let connection = match incoming.await {
                    Ok(connection) => connection,
                    Err(error) => {
                        let _ = events.send(ServerEvent::HandshakeFailed(error.to_string()));
                        return;
                    }
                };
                let alpn = connection
                    .handshake_data()
                    .and_then(|data| data.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
                    .and_then(|data| data.protocol);
                let _ = events.send(ServerEvent::Alpn(alpn));
                let mut c2s = [0u8; 32];
                let mut s2c = [0u8; 32];
                connection
                    .export_keying_material(&mut c2s, EXPORTER_LABEL_C2S, &[])
                    .expect("server c2s exporter");
                connection
                    .export_keying_material(&mut s2c, EXPORTER_LABEL_S2C, &[])
                    .expect("server s2c exporter");
                let _ = events.send(ServerEvent::Exporter { c2s, s2c });

                if let Ok(datagram) = connection.read_datagram().await {
                    let _ = events.send(ServerEvent::Datagram(datagram.to_vec()));
                    let _ = connection.send_datagram(datagram);
                }

                if let Ok(mut recv) = connection.accept_uni().await {
                    let mut header = [0u8; CHANNEL_HEADER_LEN];
                    let mut stream_bytes = Vec::new();
                    let mut messages = Vec::new();
                    if recv.read_exact(&mut header).await.is_ok() {
                        let mut buffered = Vec::new();
                        let mut chunk = [0u8; 1024];
                        while messages.len() < 4 {
                            match recv.read(&mut chunk).await {
                                Ok(Some(count)) if count > 0 => {
                                    stream_bytes.extend_from_slice(&chunk[..count]);
                                    buffered.extend_from_slice(&chunk[..count]);
                                    while let Some((message, consumed)) =
                                        crate::channel::read_message(&buffered)
                                    {
                                        let message = message.to_vec();
                                        buffered.drain(..consumed);
                                        messages.push(message);
                                    }
                                }
                                _ => break,
                            }
                        }
                    }
                    let _ = events.send(ServerEvent::Stream {
                        header,
                        stream_bytes,
                        messages,
                    });
                }

                let _ = stop_rx.await;
                connection.close(0u32.into(), b"done");
            });
        });
        let addr = match event_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(ServerEvent::Addr(addr)) => addr,
            other => panic!("loopback server did not start: {other:?}"),
        };
        (addr, event_rx, handle, stop)
    }

    fn wait_for_event(
        connection: &RtcioConnection,
        predicate: impl Fn(&RtcioEvent) -> bool,
    ) -> RtcioEvent {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for an event");
            let event = connection
                .recv(remaining)
                .expect("recv failed")
                .expect("recv timed out");
            if predicate(&event) {
                return event;
            }
        }
    }

    fn next_server_event(events: &mpsc::Receiver<ServerEvent>) -> ServerEvent {
        events
            .recv_timeout(Duration::from_secs(10))
            .expect("server event")
    }

    #[test]
    fn loopback_handshake_channels_datagram_and_exporter() {
        let cert_hash: [u8; 32] = Sha256::digest(TEST_CERT_DER).into();
        let (addr, events, server, stop) = spawn_server();
        let config = test_client_config(addr, cert_hash);
        let connection =
            RtcioClient::connect(&config, Arc::new(TestEnvelope), Duration::from_secs(10))
                .expect("loopback handshake");

        match next_server_event(&events) {
            ServerEvent::Alpn(alpn) => assert_eq!(alpn.as_deref(), Some(&b"rbx-rtcio"[..])),
            other => panic!("expected ALPN report, got {other:?}"),
        }
        let (server_c2s, server_s2c) = match next_server_event(&events) {
            ServerEvent::Exporter { c2s, s2c } => (c2s, s2c),
            other => panic!("expected exporter report, got {other:?}"),
        };
        let keys = connection.exporter(2.0).expect("client exporter");
        assert_eq!(keys.c2s, server_c2s, "c2s exporter disagreement");
        assert_eq!(keys.s2c, server_s2c, "s2c exporter disagreement");
        assert!(format!("{keys:?}").contains("<redacted>"));

        let datagram_header = ChannelHeader::new(crate::APP_REPLICATION, 7);
        connection
            .send_datagram(datagram_header.app, datagram_header.channel, b"ping")
            .expect("send datagram");
        let echoed = wait_for_event(&connection, |event| {
            matches!(
                event,
                RtcioEvent::Datagram {
                    app,
                    channel: 7,
                    payload,
                } if *app == crate::APP_REPLICATION && payload == b"ping"
            )
        });
        assert!(matches!(echoed, RtcioEvent::Datagram { .. }));
        match next_server_event(&events) {
            ServerEvent::Datagram(datagram) => {
                let mut expected = datagram_header.encode().to_vec();
                expected.extend_from_slice(b"ping");
                assert_eq!(datagram, expected, "server saw the wrong datagram bytes");
            }
            other => panic!("expected datagram report, got {other:?}"),
        }

        let channel = connection
            .open_reliable(crate::APP_REPLICATION, 0)
            .expect("open reliable channel");
        let payloads: [&[u8]; 4] = [b"hello", &[0xaa; 63], &[0xbb; 64], &[0xcc; 16_384]];
        for payload in payloads {
            channel.send(payload).expect("queue payload");
        }
        let mut expected_bytes = Vec::new();
        for payload in payloads {
            crate::channel::write_native_message(payload, &mut expected_bytes);
        }
        match next_server_event(&events) {
            ServerEvent::Stream {
                header,
                stream_bytes,
                messages,
            } => {
                assert_eq!(header, [0x06, 0x01, 0x04, 0x00, 0x00, 0x00, 0x00]);
                assert_eq!(
                    stream_bytes, expected_bytes,
                    "wire bytes must be the 7-byte header followed by framed messages"
                );
                assert_eq!(
                    &stream_bytes[..9],
                    &[0x80, 0x00, 0x00, 0x05, b'h', b'e', b'l', b'l', b'o'],
                    "the first message uses the four-byte length form"
                );
                let expected_messages: Vec<Vec<u8>> =
                    payloads.iter().map(|payload| payload.to_vec()).collect();
                assert_eq!(messages, expected_messages);
            }
            other => panic!("expected stream report, got {other:?}"),
        }

        channel.finish().expect("finish channel");

        drop(channel);
        drop(connection);
        stop.send(()).expect("stop server");
        server.join().expect("server thread");
    }

    #[test]
    fn wrong_pin_fails_handshake() {
        let actual: [u8; 32] = Sha256::digest(TEST_CERT_DER).into();
        let (addr, events, server, _stop) = spawn_server();
        let config = test_client_config(addr, [0x5a; 32]);
        let error = RtcioClient::connect(&config, Arc::new(TestEnvelope), Duration::from_secs(10))
            .expect_err("a wrong pin must refuse the handshake");
        match &error {
            RtcioError::CertificatePinMismatch { presented_sha256 } => {
                assert_eq!(*presented_sha256, actual);
            }
            other => panic!("expected a pin mismatch, got {other:?}"),
        }
        assert!(
            error.to_string().to_lowercase().contains("pin"),
            "error must name the pin failure: {error}"
        );
        match next_server_event(&events) {
            ServerEvent::HandshakeFailed(reason) => {
                assert!(!reason.is_empty(), "server close reason should be recorded");
            }
            other => panic!("expected the server handshake to fail, got {other:?}"),
        }
        server.join().expect("server thread");
    }
}
