// SPDX-License-Identifier: AGPL-3.0-or-later
//! The network side: pairing, and the thread that records and sends.

use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use tracing::{debug, info, warn};

use crate::capture::Source;
use crate::proto::{self, DeviceKey, ErrorCode, Kind, Pairing, Session, Status};

const RESEND: Duration = Duration::from_millis(500);
/// How long the user has to click Allow on the Mac.
const ALLOW_LIMIT: Duration = Duration::from_secs(60);
const PROOF_LIMIT: Duration = Duration::from_secs(10);
/// No WELCOME for this long: say that the helper does not answer (and keep trying).
const NO_ANSWER: Duration = Duration::from_secs(3);
/// No STATUS for this long: start a new session.
const STATUS_LIMIT: Duration = Duration::from_secs(3);

/// Why pairing failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairError {
    /// The typed code is not 8 characters of the code's alphabet.
    BadCode,
    /// The helper did not answer.
    NoAnswer,
    /// The user did not click Allow in time.
    NotAllowed,
    /// The user said no.
    Refused,
    /// The helper has no pairing open for us (another one is, or the code ended).
    NotNow,
    /// The code was wrong: it can be typed again.
    WrongCode,
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for PairError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PairError::BadCode => f.write_str("The code has 8 letters and digits."),
            PairError::NoAnswer => f.write_str("No answer from Remote Mic on the Mac. Is it running?"),
            PairError::NotAllowed => f.write_str("Nobody clicked Allow on the Mac. Try again."),
            PairError::Refused => f.write_str("The Mac said no (Deny)."),
            PairError::NotNow => f.write_str("The pairing ended on the Mac. Start it again."),
            PairError::WrongCode => f.write_str("Wrong code. Type the code that the Mac shows."),
            PairError::Cancelled => f.write_str("Pairing cancelled."),
            PairError::Failed(why) => write!(f, "Pairing failed: {why}"),
        }
    }
}

impl std::error::Error for PairError {}

/// A socket to the helper. Not connected: a Mac with two addresses in one network can answer from the other one
/// (seen 2026-12-10: asked at .192, answered from .190), and a connected socket drops that answer. So any address
/// is taken, from the helper's port. That weakens nothing: UDP source addresses can be forged anyway, and every
/// answer is checked by its content.
struct HelperSocket {
    socket: UdpSocket,
    helper: SocketAddr,
}

impl HelperSocket {
    fn send(&self, packet: &[u8]) -> std::io::Result<usize> {
        self.socket.send_to(packet, self.helper)
    }

    /// One datagram from the helper's port. Others are dropped (returned as `WouldBlock` when none is left).
    fn recv(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let (n, from) = self.socket.recv_from(buf)?;
            if from.port() == self.helper.port() {
                if from.ip() != self.helper.ip() {
                    debug!("mic: answer from {from} (asked {})", self.helper);
                }
                return Ok(n);
            }
        }
    }
}

impl std::ops::Deref for HelperSocket {
    type Target = UdpSocket;
    fn deref(&self) -> &UdpSocket {
        &self.socket
    }
}

fn open(helper: SocketAddr) -> Result<HelperSocket> {
    let any = if helper.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(any).context("opening a UDP socket")?;
    Ok(HelperSocket { socket, helper })
}

/// Sends `packet` every 500 ms until `answer` takes a reply, or `deadline`, or `stop`.
fn ask<T>(socket: &HelperSocket, packet: &[u8], deadline: Instant, stop: &AtomicBool,
    mut answer: impl FnMut(Kind, &[u8]) -> Option<T>) -> Option<T> {
    let mut buf = [0u8; 2048];
    let mut sent: Option<Instant> = None;
    let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
    while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
        if sent.is_none_or(|t| t.elapsed() >= RESEND) {
            if let Err(e) = socket.send(packet) {
                debug!("mic: send: {e}");
            }
            sent = Some(Instant::now());
        }
        match socket.recv(&mut buf) {
            Ok(n) => {
                if let Some(out) = proto::parse(&buf[..n]).and_then(|(k, body)| answer(k, body)) {
                    return Some(out);
                }
            }
            // A refused port shows up as an error here: keep trying, the helper may be starting.
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    None
}

/// A pairing the user allowed on the Mac: the Mac now shows a code to type.
pub struct PendingPair {
    socket: HelperSocket,
    pairing: Pairing,
    challenge: Vec<u8>,
}

/// Step 1 of pairing with the helper at `helper`: asks, and waits until the user clicks Allow on the Mac (up to
/// 60 s, or until `cancel`). `name` is what the Mac shows. Blocks: call it off the XR thread.
pub fn request_pairing(helper: SocketAddr, name: &str, cancel: &AtomicBool) -> Result<PendingPair, PairError> {
    let failed = |e: anyhow::Error| PairError::Failed(format!("{e:#}"));
    let socket = open(helper).map_err(failed)?;
    let pairing = Pairing::new(name).map_err(failed)?;
    let hello = pairing.hello();
    let started = Instant::now();
    let mut heard: Option<Instant> = None;
    while !cancel.load(Ordering::Relaxed) {
        // One answer (or none) per round.
        let answer = ask(&socket, &hello, Instant::now() + RESEND, cancel, |kind, body| match kind {
            Kind::PairChallenge if body.len() >= 32 && pairing.waiting(&body[..32]) => Some(Ok(Some(body.to_vec()))),
            Kind::PairWait if pairing.waiting(body) => Some(Ok(None)),
            Kind::Error => pairing.error(body).map(Err),
            _ => None,
        });
        match answer {
            Some(Ok(Some(challenge))) => return Ok(PendingPair { socket, pairing, challenge }),
            Some(Ok(None)) => {
                heard = Some(Instant::now());
                // The helper answers at once: do not ask again before the resend time.
                std::thread::sleep(RESEND);
            }
            Some(Err(ErrorCode::Refused)) => return Err(PairError::Refused),
            Some(Err(_)) => return Err(PairError::NotNow),
            None => {}
        }
        if started.elapsed() >= ALLOW_LIMIT {
            return Err(PairError::NotAllowed);
        }
        if heard.unwrap_or(started).elapsed() >= Duration::from_secs(5) {
            return Err(PairError::NoAnswer);
        }
    }
    Err(PairError::Cancelled)
}

impl PendingPair {
    /// Step 2: the code the Mac shows, as typed. After [`PairError::WrongCode`] or [`PairError::BadCode`] it can be
    /// tried again. The returned key is secret: keep it sealed. Blocks for a second or more: call it off the XR
    /// thread.
    pub fn confirm(&self, code: &str) -> Result<DeviceKey, PairError> {
        let code = proto::normalize_code(code).ok_or(PairError::BadCode)?;
        let proof = self.pairing.proof(&self.challenge, &code)
            .ok_or_else(|| PairError::Failed("bad answer from the Mac".into()))?;
        // An old answer (about an earlier code) must not count: drop what waits in the socket.
        let _ = self.socket.set_nonblocking(true);
        while self.socket.recv(&mut [0u8; 2048]).is_ok() {}
        let _ = self.socket.set_nonblocking(false);
        let never = AtomicBool::new(false);
        let result = ask(&self.socket, &proof.packet, Instant::now() + PROOF_LIMIT, &never, |kind, body| match kind {
            Kind::PairOk => self.pairing.finish(&proof, body).map(Ok),
            Kind::Error => self.pairing.error(body).map(Err),
            _ => None,
        });
        match result {
            None => Err(PairError::NoAnswer),
            Some(Err(ErrorCode::WrongCode)) => Err(PairError::WrongCode),
            Some(Err(ErrorCode::Refused)) => Err(PairError::Refused),
            Some(Err(_)) => Err(PairError::NotNow),
            Some(Ok(key)) => Ok(key),
        }
    }
}

/// How the sending goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    /// The helper does not answer (still trying).
    NoAnswer,
    /// Another device uses the helper's microphone.
    Busy,
    /// The helper does not know us: pair again.
    UnknownDevice,
    /// The sound arrives; what the helper reports.
    Live(Status),
    /// The microphone cannot be recorded.
    CaptureFailed(String),
}

/// Starts recording, when a session is up.
pub type SourceFactory = Box<dyn FnMut() -> Result<Box<dyn Source>> + Send>;

/// Records and sends until dropped. The microphone is recorded only while the helper answers.
pub struct MicSender {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<LinkState>>,
    thread: Option<JoinHandle<()>>,
}

impl MicSender {
    pub fn start(helper: SocketAddr, key: DeviceKey, source: SourceFactory) -> Result<Self> {
        let socket = open(helper)?;
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(LinkState::Connecting));
        let (s, t) = (stop.clone(), state.clone());
        let thread = std::thread::Builder::new().name("mic-sender".into()).spawn(move || {
            Link { socket, key, source, stop: s, state: t }.run();
        })?;
        Ok(Self { stop, state, thread: Some(thread) })
    }

    pub fn state(&self) -> LinkState {
        self.state.lock().clone()
    }
}

impl Drop for MicSender {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Link {
    socket: HelperSocket,
    key: DeviceKey,
    source: SourceFactory,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<LinkState>>,
}

impl Link {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Changes the shown state, and logs a change of kind.
    fn set(&self, new: LinkState) {
        let mut state = self.state.lock();
        if std::mem::discriminant(&*state) != std::mem::discriminant(&new) {
            match &new {
                LinkState::Connecting => info!("mic: connecting to Remote Mic"),
                LinkState::NoAnswer => warn!("mic: no answer from Remote Mic on the Mac"),
                LinkState::Busy => warn!("mic: another device uses the Mac's remote microphone"),
                LinkState::UnknownDevice => warn!("mic: Remote Mic does not know this pairing"),
                LinkState::Live(s) => info!("mic: live (virtual microphone ready: {})", s.mic_ready),
                LinkState::CaptureFailed(why) => warn!("mic: cannot record: {why}"),
            }
        }
        *state = new;
    }

    fn pause(&self, time: Duration) {
        let end = Instant::now() + time;
        while !self.stopped() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A new session, or why not.
    fn connect(&mut self) -> Option<Session> {
        let client_random = proto::random::<16>().ok()?;
        let hello = proto::hello(&self.key, &client_random);
        let started = Instant::now();
        while !self.stopped() {
            // Short rounds, so a stop is seen quickly.
            let answer = ask(&self.socket, &hello, Instant::now() + RESEND, &self.stop, |kind, body| match kind {
                Kind::Welcome => Session::from_welcome(&self.key, &client_random, body).map(Ok),
                Kind::Error => proto::error(body, &self.key.device_id).map(Err),
                _ => None,
            });
            match answer {
                Some(Ok(session)) => return Some(session),
                Some(Err(ErrorCode::Busy)) => {
                    self.set(LinkState::Busy);
                    self.pause(Duration::from_secs(2));
                    return None;
                }
                Some(Err(_)) => {
                    self.set(LinkState::UnknownDevice);
                    self.pause(Duration::from_secs(5));
                    return None;
                }
                None if started.elapsed() >= NO_ANSWER => self.set(LinkState::NoAnswer),
                None => {}
            }
        }
        None
    }

    /// Sends until stopped or the session is lost.
    fn send(&mut self, mut session: Session) {
        let mut source = match (self.source)() {
            Ok(s) => s,
            Err(e) => {
                self.set(LinkState::CaptureFailed(format!("{e:#}")));
                self.pause(Duration::from_secs(3));
                return;
            }
        };
        let _ = self.socket.set_nonblocking(true);
        let mut buf = [0u8; 2048];
        let mut seq = 0u64;
        let mut heard = Instant::now();
        let mut send_failed = false;
        while !self.stopped() {
            match source.frame(Duration::from_millis(100)) {
                Ok(Some(frame)) => {
                    if let Err(e) = self.socket.send(&session.audio(seq, &frame))
                        && !std::mem::replace(&mut send_failed, true)
                    {
                        debug!("mic: send: {e}");
                    }
                    seq += 1;
                }
                Ok(None) => {}
                Err(e) => {
                    self.set(LinkState::CaptureFailed(format!("{e:#}")));
                    drop(source);
                    self.pause(Duration::from_secs(3));
                    break;
                }
            }
            loop {
                match self.socket.recv(&mut buf) {
                    Ok(n) => match proto::parse(&buf[..n]) {
                        Some((Kind::Status, body)) => {
                            if let Some(status) = session.status(body) {
                                heard = Instant::now();
                                self.set(LinkState::Live(status));
                            }
                        }
                        Some((Kind::Error, body)) => {
                            // Not authenticated: only a reason to show if the status stops too.
                            if proto::error(body, &self.key.device_id) == Some(ErrorCode::Busy)
                                && heard.elapsed() > Duration::from_secs(1)
                            {
                                self.set(LinkState::Busy);
                            }
                        }
                        _ => {}
                    },
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            if heard.elapsed() >= STATUS_LIMIT {
                if !matches!(*self.state.lock(), LinkState::Busy) {
                    self.set(LinkState::Connecting);
                }
                break;
            }
        }
        let _ = self.socket.set_nonblocking(false);
        if self.stopped() {
            for _ in 0..3 {
                let _ = self.socket.send(&session.bye(seq));
            }
        }
    }

    fn run(mut self) {
        while !self.stopped() {
            if let Some(session) = self.connect() {
                self.send(session);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A port that nothing answers on.
    fn silent() -> (UdpSocket, SocketAddr) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap();
        (socket, addr)
    }

    #[test]
    fn pairing_gives_up_without_an_answer_and_can_be_cancelled() {
        let (_keep, addr) = silent();
        let cancel = AtomicBool::new(true);
        assert_eq!(request_pairing(addr, "test", &cancel).err(), Some(PairError::Cancelled));
        let start = Instant::now();
        assert_eq!(request_pairing(addr, "test", &AtomicBool::new(false)).err(), Some(PairError::NoAnswer));
        assert!(start.elapsed() < Duration::from_secs(7));
    }

    /// The helper answers from another address of the same machine (a Mac with two addresses).
    #[cfg(target_os = "linux")]
    #[test]
    fn an_answer_from_another_address_counts() {
        let asked = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = asked.local_addr().unwrap().port();
        let other = UdpSocket::bind(("127.0.0.2", port)).unwrap();
        let fake = std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let (n, client) = asked.recv_from(&mut buf).unwrap();
            assert!(n >= 8 + 32);
            // ERROR "refused" about this client_pub, sent from the other address.
            let mut error = b"RMIC\x01\x0f\x00\x00\x05".to_vec();
            error.extend_from_slice(&buf[8..8 + 16]);
            for _ in 0..3 {
                other.send_to(&error, client).unwrap();
            }
        });
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        assert_eq!(request_pairing(addr, "test", &AtomicBool::new(false)).err(), Some(PairError::Refused));
        fake.join().unwrap();
    }

    #[test]
    fn without_an_answer_the_microphone_stays_off() {
        let (_keep, addr) = silent();
        let recorded = Arc::new(AtomicBool::new(false));
        let r = recorded.clone();
        let key = DeviceKey::from_bytes(&[7; DeviceKey::LEN]).unwrap();
        let sender = MicSender::start(addr, key, Box::new(move || {
            r.store(true, Ordering::Relaxed);
            Ok(Box::new(crate::Tone::new(440.0, 0.1)) as Box<dyn Source>)
        }))
        .unwrap();
        std::thread::sleep(NO_ANSWER + Duration::from_millis(700));
        assert_eq!(sender.state(), LinkState::NoAnswer);
        let stop = Instant::now();
        drop(sender);
        assert!(stop.elapsed() < Duration::from_secs(1), "stops quickly");
        assert!(!recorded.load(Ordering::Relaxed));
    }
}
