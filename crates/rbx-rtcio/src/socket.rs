//! QUIC socket adapter that runs every datagram through an [`EdgeEnvelope`].
//!
//! QUIC's datagrams are wrapped in RUPP before they reach the edge and unwrap
//! on the way in (spec `docs/spec/quic-transport.md` §3). The adapter edits
//! the receive buffers in place: [`EdgeEnvelope::unwrap`] must borrow from the
//! datagram it was given, so the inner QUIC packet is already inside the
//! buffer and only needs to move to its front.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::io::{self, IoSliceMut};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};

use crate::envelope::EdgeEnvelope;

/// Inbound datagrams handed to quinn, after unwrapping.
static RX_SEGMENTS_QUEUED: AtomicU64 = AtomicU64::new(0);
/// Inbound datagrams discarded by the adapter.
static RX_SEGMENTS_DROPPED: AtomicU64 = AtomicU64::new(0);

/// Returns the process-wide count of inbound datagrams queued for quinn and
/// the count the adapter dropped, so a silent loss is visible in a probe.
pub fn receive_segment_counters() -> (u64, u64) {
    (
        RX_SEGMENTS_QUEUED.load(Ordering::Relaxed),
        RX_SEGMENTS_DROPPED.load(Ordering::Relaxed),
    )
}

/// Spaces outbound datagrams so no burst exceeds what the edge forwards.
///
/// The edge polices each flow: a run of more than a few back-to-back
/// datagrams loses its tail (measured 4–11, `rtcio-app.md` §8.11), and a
/// client that opens its ten channels in ten tiny packets has every later
/// acknowledgement dropped while the policer recovers (§8.14). A token bucket
/// of [`BURST`] datagrams refilled every [`REFILL`] keeps the official
/// client's burst shape.
#[derive(Debug)]
struct Shaper {
    tokens: f64,
    last: std::time::Instant,
}

/// Datagrams that may leave back to back.
const BURST: f64 = 4.0;
/// Time to earn one more datagram.
const REFILL: std::time::Duration = std::time::Duration::from_micros(1500);

impl Shaper {
    fn new() -> Self {
        Self {
            tokens: BURST,
            last: std::time::Instant::now(),
        }
    }

    fn refill(&mut self) {
        let now = std::time::Instant::now();
        let earned = now.duration_since(self.last).as_secs_f64() / REFILL.as_secs_f64();
        self.tokens = (self.tokens + earned).min(BURST);
        self.last = now;
    }

    /// Takes one datagram's token, or returns how long until one is earned.
    fn take(&mut self) -> Result<(), std::time::Duration> {
        self.refill();
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(())
        } else {
            Err(REFILL.mul_f64(1.0 - self.tokens))
        }
    }
}

/// Wraps the inner poller so a send blocked by the [`Shaper`] resumes once a
/// token is earned.
struct ShapedPoller {
    inner: Pin<Box<dyn UdpPoller>>,
    shaper: Arc<Mutex<Shaper>>,
    sleep: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl fmt::Debug for ShapedPoller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShapedPoller").finish_non_exhaustive()
    }
}

impl UdpPoller for ShapedPoller {
    fn poll_writable(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let wait = {
            let mut shaper = self
                .shaper
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            shaper.refill();
            (shaper.tokens < 1.0).then(|| REFILL.mul_f64(1.0 - shaper.tokens))
        };
        if let Some(wait) = wait {
            let sleep = self
                .sleep
                .get_or_insert_with(|| Box::pin(tokio::time::sleep(wait)));
            if sleep.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            self.sleep = None;
        }
        self.inner.as_mut().poll_writable(cx)
    }
}

/// [`AsyncUdpSocket`] that applies [`EdgeEnvelope`] to every datagram.
pub(crate) struct EnvelopeSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    /// Outbound burst shaping.
    shaper: Arc<Mutex<Shaper>>,
    envelope: Arc<dyn EdgeEnvelope>,
    /// Scratch buffer reused for outbound wrapping on the single driver task.
    send_scratch: Mutex<Vec<u8>>,
    /// Unwrapped datagrams waiting for delivery, in arrival order.
    pending: Mutex<VecDeque<PendingDatagram>>,
    /// Forces one scheduler turn between inbound datagrams.
    yield_once: AtomicBool,
    /// Whether the scheduler turn waits briefly for the stream tasks.
    ///
    /// `RUSTBLOX_RTCIO_DRAIN=1` makes the probe hand the stream readers a
    /// millisecond before quinn sees the next datagram, so a control message
    /// followed by `CONNECTION_CLOSE` in the same batch is not discarded.
    drain: bool,
    /// When the adapter was created, for the datagram trace's timestamps.
    start: std::time::Instant,
    /// Whether every outbound datagram is logged.
    ///
    /// `RUSTBLOX_RTCIO_IO_LOG=1` reports the wire length and destination of
    /// each datagram handed to the kernel, plus every send error. A datagram
    /// that quinn reports as sent but that the edge never acknowledges is
    /// either lost on the path or never left this process, and this knob tells
    /// the two apart.
    log_io: bool,
}

/// One unwrapped inbound datagram waiting for quinn.
struct PendingDatagram {
    data: Vec<u8>,
    meta: RecvMeta,
}

impl EnvelopeSocket {
    /// Wrap `inner` so datagrams are enveloped on send and unwrapped on
    /// receive.
    pub(crate) fn new(inner: Arc<dyn AsyncUdpSocket>, envelope: Arc<dyn EdgeEnvelope>) -> Self {
        Self {
            inner,
            shaper: Arc::new(Mutex::new(Shaper::new())),
            envelope,
            send_scratch: Mutex::new(Vec::with_capacity(1500)),
            pending: Mutex::new(VecDeque::new()),
            yield_once: AtomicBool::new(false),
            drain: std::env::var_os("RUSTBLOX_RTCIO_DRAIN").is_some(),
            log_io: std::env::var_os("RUSTBLOX_RTCIO_IO_LOG").is_some(),
            start: std::time::Instant::now(),
        }
    }

    fn deliver(
        &self,
        datagram: &PendingDatagram,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> usize {
        let buffer: &mut [u8] = &mut bufs[0];
        let len = datagram.data.len().min(buffer.len());
        if len < datagram.data.len() {
            log::debug!(
                "rbx-rtcio: truncating a {} byte datagram to the {}-byte receive buffer",
                datagram.data.len(),
                buffer.len()
            );
            RX_SEGMENTS_DROPPED.fetch_add(1, Ordering::Relaxed);
        }
        log::debug!("rbx-rtcio: rx datagram len={len}");
        buffer[..len].copy_from_slice(&datagram.data[..len]);
        meta[0] = RecvMeta {
            len,
            stride: len,
            ..datagram.meta
        };
        self.yield_once.store(true, Ordering::Release);
        1
    }

    /// Hands one enveloped datagram to the inner socket.
    fn send_one(&self, transmit: &Transmit<'_>, datagram: &[u8]) -> io::Result<()> {
        if self.log_io {
            let head: String = datagram[..datagram.len().min(56)]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            log::debug!(
                "rbx-rtcio: tx datagram t={:.1}ms len={} to={} head={head}",
                self.start.elapsed().as_secs_f64() * 1000.0,
                datagram.len(),
                transmit.destination
            );
        }
        let result = self.inner.try_send(&Transmit {
            destination: transmit.destination,
            ecn: transmit.ecn,
            contents: datagram,
            segment_size: None,
            src_ip: transmit.src_ip,
        });
        if let Err(error) = &result
            && self.log_io
        {
            log::warn!(
                "rbx-rtcio: tx datagram len={} to={} failed: {error}",
                datagram.len(),
                transmit.destination
            );
        }
        result
    }
}

impl fmt::Debug for EnvelopeSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvelopeSocket")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

impl AsyncUdpSocket for EnvelopeSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(ShapedPoller {
            inner: AsyncUdpSocket::create_io_poller(self.inner.clone()),
            shaper: self.shaper.clone(),
            sleep: None,
        })
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        if self
            .shaper
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .is_err()
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let mut scratch = self
            .send_scratch
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match transmit.segment_size {
            // Segmentation offload batches several QUIC datagrams into one
            // write; each one needs its own envelope, so send them separately.
            Some(segment) if segment > 0 && segment < transmit.contents.len() => {
                for datagram in transmit.contents.chunks(segment) {
                    scratch.clear();
                    self.envelope.wrap(datagram, &mut scratch);
                    self.send_one(transmit, &scratch)?;
                }
                Ok(())
            }
            _ => {
                scratch.clear();
                self.envelope.wrap(transmit.contents, &mut scratch);
                self.send_one(transmit, &scratch)
            }
        }
    }

    /// Delivers inbound datagrams one at a time, with one scheduler turn
    /// between them.
    ///
    /// The live edge can send a control message and a QUIC
    /// `CONNECTION_CLOSE` in the same receive batch. If the close is handed to
    /// quinn before the stream tasks run, quinn discards the buffered stream
    /// data and the peer's message is lost. Yielding between datagrams lets
    /// the accept/read tasks drain each stream before the close is processed.
    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        if bufs.is_empty() || meta.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if self.yield_once.swap(false, Ordering::AcqRel) && self.drain {
            let waker = cx.waker().clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                waker.wake();
            });
            return Poll::Pending;
        }
        let next = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front();
        if let Some(datagram) = next {
            return Poll::Ready(Ok(self.deliver(&datagram, bufs, meta)));
        }
        let received = match self.inner.poll_recv(cx, bufs, meta) {
            Poll::Ready(Ok(received)) => received,
            other => return other,
        };
        let mut queued = VecDeque::new();
        for index in 0..received.min(bufs.len()).min(meta.len()) {
            let datagram_meta = meta[index];
            if datagram_meta.len == 0 {
                continue;
            }
            let buffer: &[u8] = &bufs[index];
            let total = datagram_meta.len.min(buffer.len());
            // Quinn's inner socket may use GRO and return several datagrams
            // in one buffer, separated by `stride`. Every segment is a QUIC
            // datagram of its own and must be unwrapped separately; dropping
            // the tail loses frames the edge coalesced into the same read.
            let stride = match datagram_meta.stride {
                stride if stride != 0 && stride < total => stride,
                _ => total,
            };
            let mut start = 0;
            while start < total {
                let end = (start + stride).min(total);
                let segment = &buffer[start..end];
                let base = segment.as_ptr() as usize;
                let (offset, inner_len) = match self.envelope.unwrap(segment) {
                    Some(inner) => (inner.as_ptr() as usize)
                        .checked_sub(base)
                        .map(|offset| (offset, inner.len())),
                    // No envelope: bare QUIC is accepted defensively (spec §3).
                    None => None,
                }
                .unwrap_or((0, segment.len()));
                let fits = offset
                    .checked_add(inner_len)
                    .is_some_and(|end| end <= segment.len());
                if !fits {
                    log::debug!("rbx-rtcio: envelope returned bytes outside the datagram");
                    RX_SEGMENTS_DROPPED.fetch_add(1, Ordering::Relaxed);
                    start = end;
                    continue;
                }
                if inner_len == 0 {
                    log::debug!("rbx-rtcio: envelope produced an empty inner datagram");
                    RX_SEGMENTS_DROPPED.fetch_add(1, Ordering::Relaxed);
                    start = end;
                    continue;
                }
                RX_SEGMENTS_QUEUED.fetch_add(1, Ordering::Relaxed);
                if self.log_io {
                    let head: String = segment[..offset.min(48)]
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect();
                    log::debug!(
                        "rbx-rtcio: rx segment raw={} stride={} total={} header={} inner={} hdr={head}",
                        segment.len(),
                        datagram_meta.stride,
                        total,
                        offset,
                        inner_len
                    );
                }
                queued.push_back(PendingDatagram {
                    data: segment[offset..offset + inner_len].to_vec(),
                    meta: RecvMeta {
                        len: inner_len,
                        stride: inner_len,
                        ..datagram_meta
                    },
                });
                start = end;
            }
        }
        let first = queued.pop_front();
        {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            pending.extend(queued);
        }
        match first {
            Some(datagram) => Poll::Ready(Ok(self.deliver(&datagram, bufs, meta))),
            None => Poll::Ready(Ok(0)),
        }
    }

    fn local_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.inner.local_addr()
    }

    /// The inner socket may coalesce received datagrams (GRO). Quinn sizes
    /// its receive buffer from this count, so it must be the inner socket's:
    /// the trait default of 1 leaves room for one datagram while the kernel
    /// still writes several, cutting the second one short and failing its
    /// decryption (rtcio-app.md §8.14).
    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

#[cfg(test)]
mod tests {
    use std::io::IoSliceMut;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::Mutex;
    use std::task::Waker;

    use super::*;

    /// Canned one-shot socket plus a record of what was sent.
    #[derive(Debug)]
    struct FakeSocket {
        inbound: Vec<u8>,
        stride: usize,
        consumed: Mutex<bool>,
        sent: Mutex<Vec<Vec<u8>>>,
    }

    impl FakeSocket {
        fn new(inbound: &[u8]) -> Arc<Self> {
            Arc::new(Self {
                inbound: inbound.to_vec(),
                stride: inbound.len(),
                consumed: Mutex::new(false),
                sent: Mutex::new(Vec::new()),
            })
        }

        fn with_stride(inbound: &[u8], stride: usize) -> Arc<Self> {
            Arc::new(Self {
                inbound: inbound.to_vec(),
                stride,
                consumed: Mutex::new(false),
                sent: Mutex::new(Vec::new()),
            })
        }
    }

    impl AsyncUdpSocket for FakeSocket {
        fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
            #[derive(Debug)]
            struct Never;
            impl UdpPoller for Never {
                fn poll_writable(
                    self: Pin<&mut Self>,
                    _cx: &mut Context<'_>,
                ) -> Poll<io::Result<()>> {
                    Poll::Pending
                }
            }
            Box::pin(Never)
        }

        fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
            self.sent
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(transmit.contents.to_vec());
            Ok(())
        }

        fn poll_recv(
            &self,
            _cx: &mut Context<'_>,
            bufs: &mut [IoSliceMut<'_>],
            meta: &mut [RecvMeta],
        ) -> Poll<io::Result<usize>> {
            let mut consumed = self
                .consumed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *consumed {
                return Poll::Pending;
            }
            *consumed = true;
            let len = self.inbound.len();
            bufs[0][..len].copy_from_slice(&self.inbound);
            meta[0].len = len;
            meta[0].stride = self.stride;
            meta[0].addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 9));
            Poll::Ready(Ok(1))
        }

        fn local_addr(&self) -> io::Result<SocketAddr> {
            Ok(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        }
    }

    /// Prefix envelope used to prove send wrapping and receive unwrapping.
    struct Prefix;

    impl EdgeEnvelope for Prefix {
        fn wrap(&self, inner: &[u8], out: &mut Vec<u8>) {
            out.clear();
            out.extend_from_slice(&[0xff]);
            out.extend_from_slice(inner);
        }

        fn unwrap<'q>(&self, datagram: &'q [u8]) -> Option<&'q [u8]> {
            datagram.starts_with(&[0xff]).then(|| &datagram[1..])
        }
    }

    /// Envelope that never recognises its own datagrams: the adapter must
    /// pass bare QUIC through unchanged (spec §3).
    struct Bare;

    impl EdgeEnvelope for Bare {
        fn wrap(&self, inner: &[u8], out: &mut Vec<u8>) {
            out.clear();
            out.extend_from_slice(inner);
        }

        fn unwrap<'q>(&self, _datagram: &'q [u8]) -> Option<&'q [u8]> {
            None
        }
    }

    fn receive(datagram: &[u8]) -> Vec<u8> {
        let inner = FakeSocket::new(datagram);
        let adapter = EnvelopeSocket::new(inner, Arc::new(Prefix));
        let mut buffer = [0u8; 64];
        let mut bufs = [IoSliceMut::new(&mut buffer)];
        let mut meta = [RecvMeta::default()];
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match adapter.poll_recv(&mut cx, &mut bufs, &mut meta) {
            Poll::Ready(Ok(1)) => assert_eq!(meta[0].stride, meta[0].len),
            other => panic!("unexpected receive: {other:?}"),
        }
        buffer[..meta[0].len].to_vec()
    }

    #[test]
    fn wraps_outbound_datagrams_and_splits_gso_batches() {
        let inner = FakeSocket::new(b"");
        let adapter = EnvelopeSocket::new(inner.clone(), Arc::new(Prefix));
        let transmit = Transmit {
            destination: SocketAddr::from((Ipv4Addr::LOCALHOST, 1)),
            ecn: None,
            contents: b"one",
            segment_size: None,
            src_ip: None,
        };
        adapter.try_send(&transmit).expect("single send");
        let batched = Transmit {
            contents: b"aaabbbccc",
            segment_size: Some(3),
            ..transmit
        };
        adapter.try_send(&batched).expect("batched send");
        let sent = inner
            .sent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(
            &sent[..],
            &[
                b"\xffone".to_vec(),
                b"\xffaaa".to_vec(),
                b"\xffbbb".to_vec(),
                b"\xffccc".to_vec()
            ]
        );
    }

    #[test]
    fn unwraps_inbound_datagrams_in_place() {
        assert_eq!(receive(b"\xffquic"), b"quic");
    }

    #[test]
    fn unwraps_every_segment_of_a_coalesced_receive() {
        // One recv buffer with three 3-byte datagrams: each must be
        // unwrapped and delivered separately (a dropped tail loses frames).
        let inner = FakeSocket::with_stride(b"\xffaa\xffbb\xffcc", 3);
        let adapter = EnvelopeSocket::new(inner, Arc::new(Prefix));
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let mut segments = Vec::new();
        loop {
            let mut buffer = [0u8; 32];
            let mut bufs = [IoSliceMut::new(&mut buffer)];
            let mut meta = [RecvMeta::default()];
            match adapter.poll_recv(&mut cx, &mut bufs, &mut meta) {
                Poll::Ready(Ok(1)) => {
                    segments.push(buffer[..meta[0].len].to_vec());
                }
                _ => break,
            }
        }
        assert_eq!(
            segments,
            vec![b"aa".to_vec(), b"bb".to_vec(), b"cc".to_vec()]
        );
    }

    #[test]
    fn accepts_bare_quic_when_the_envelope_declines() {
        let inner = FakeSocket::new(b"quic");
        let adapter = EnvelopeSocket::new(inner, Arc::new(Bare));
        let mut buffer = [0u8; 64];
        let mut bufs = [IoSliceMut::new(&mut buffer)];
        let mut meta = [RecvMeta::default()];
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match adapter.poll_recv(&mut cx, &mut bufs, &mut meta) {
            Poll::Ready(Ok(1)) => {}
            other => panic!("unexpected receive: {other:?}"),
        }
        assert_eq!(meta[0].len, 4);
        assert_eq!(&buffer[..meta[0].len], b"quic");
    }
}
