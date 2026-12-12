//! QUIC socket adapter that runs every datagram through an [`EdgeEnvelope`].
//!
//! QUIC's datagrams are wrapped in RUPP before they reach the edge and unwrap
//! on the way in (spec `docs/spec/quic-transport.md` §3). The adapter edits
//! the receive buffers in place: [`EdgeEnvelope::unwrap`] must borrow from the
//! datagram it was given, so the inner QUIC packet is already inside the
//! buffer and only needs to move to its front.

use std::fmt;
use std::io::{self, IoSliceMut};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};

use crate::envelope::EdgeEnvelope;

/// [`AsyncUdpSocket`] that applies [`EdgeEnvelope`] to every datagram.
pub(crate) struct EnvelopeSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    envelope: Arc<dyn EdgeEnvelope>,
    /// Scratch buffer reused for outbound wrapping on the single driver task.
    send_scratch: Mutex<Vec<u8>>,
}

impl EnvelopeSocket {
    /// Wrap `inner` so datagrams are enveloped on send and unwrapped on
    /// receive.
    pub(crate) fn new(inner: Arc<dyn AsyncUdpSocket>, envelope: Arc<dyn EdgeEnvelope>) -> Self {
        Self {
            inner,
            envelope,
            send_scratch: Mutex::new(Vec::with_capacity(1500)),
        }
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
        AsyncUdpSocket::create_io_poller(self.inner.clone())
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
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
                    self.inner.try_send(&Transmit {
                        destination: transmit.destination,
                        ecn: transmit.ecn,
                        contents: &scratch,
                        segment_size: None,
                        src_ip: transmit.src_ip,
                    })?;
                }
                Ok(())
            }
            _ => {
                scratch.clear();
                self.envelope.wrap(transmit.contents, &mut scratch);
                self.inner.try_send(&Transmit {
                    destination: transmit.destination,
                    ecn: transmit.ecn,
                    contents: &scratch,
                    segment_size: None,
                    src_ip: transmit.src_ip,
                })
            }
        }
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let received = match self.inner.poll_recv(cx, bufs, meta) {
            Poll::Ready(Ok(received)) => received,
            other => return other,
        };
        for index in 0..received.min(bufs.len()).min(meta.len()) {
            let meta = &mut meta[index];
            if meta.len == 0 {
                continue;
            }
            let buffer: &mut [u8] = &mut bufs[index];
            let mut len = meta.len.min(buffer.len());
            if meta.stride != 0 && meta.stride < len {
                // The Tokio socket never coalesces datagrams, so this only
                // guards against an inner socket that does: keep the first
                // datagram and let QUIC recover the rest.
                log::debug!("rbt-rtcio: dropping coalesced UDP segments beyond the first");
                len = meta.stride;
                meta.len = len;
            }

            let base = buffer.as_ptr() as usize;
            let (offset, inner_len) = match self.envelope.unwrap(&buffer[..len]) {
                Some(inner) => (inner.as_ptr() as usize)
                    .checked_sub(base)
                    .map(|o| (o, inner.len())),
                // No envelope: bare QUIC is accepted defensively (spec §3).
                None => None,
            }
            .unwrap_or((0, len));

            let fits = offset.checked_add(inner_len).is_some_and(|end| end <= len);
            if fits && offset != 0 {
                buffer.copy_within(offset..offset + inner_len, 0);
                meta.len = inner_len;
            } else if fits {
                meta.len = inner_len;
            } else {
                log::debug!("rbx-rtcio: envelope returned bytes outside the datagram");
            }
            meta.stride = meta.len;
        }
        Poll::Ready(Ok(received))
    }

    fn local_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.inner.local_addr()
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

    /// Canned single-datagram socket plus a record of what was sent.
    #[derive(Debug)]
    struct FakeSocket {
        inbound: Vec<u8>,
        sent: Mutex<Vec<Vec<u8>>>,
    }

    impl FakeSocket {
        fn new(inbound: &[u8]) -> Arc<Self> {
            Arc::new(Self {
                inbound: inbound.to_vec(),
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
            let len = self.inbound.len();
            bufs[0][..len].copy_from_slice(&self.inbound);
            meta[0].len = len;
            meta[0].stride = len;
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
