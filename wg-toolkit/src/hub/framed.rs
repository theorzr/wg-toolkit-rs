//! A TCP stream of the protocol's messages, never blocking, for both sides of a link: what
//! came of a message is kept until the rest does, and what couldn't be sent yet until it
//! can.

use std::time::{Duration, Instant};
use std::io::{self, Read, Write};
use std::net::Shutdown;

use mio::{Interest, Registry, Token};
use mio::event::Source;
use mio::net::TcpStream;

use super::protocol::Message;


/// How many bytes are read at once at most. Our choice.
const READ_SIZE: usize = 16 * 1024;
/// How many bytes may wait to be sent before the link is closed, the other side reading too
/// slowly. Our choice, far above what a cluster exchanges in a second.
const OUTPUT_MAX: usize = 16 * 1024 * 1024;
/// How long bytes may wait, the other side reading nothing, before the link is closed. Our
/// choice: longer than an app is ever held up by its work, and no other waits for it.
const SEND_WAIT: Duration = Duration::from_secs(5);

/// A TCP stream of messages, see the module's documentation.
#[derive(Debug)]
pub struct FramedStream {
    /// The stream.
    stream: TcpStream,
    /// What was received and not read yet, starting with a message's length.
    input: Vec<u8>,
    /// What waits to be sent.
    output: Vec<u8>,
    /// Since when nothing more could be sent, while something waits.
    blocked_since: Option<Instant>,
}

impl FramedStream {

    /// The messages of this connected stream.
    pub fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            input: Vec::new(),
            output: Vec::new(),
            blocked_since: None,
        })
    }

    /// Send a message. Failing closes the stream, as part of a message may have been sent.
    ///
    /// It never blocks: what can't be sent now is kept, and must be by [`Self::flush`], once
    /// the [`mio::Poll`] the stream is registered with tells that more can be.
    pub fn send(&mut self, message: &Message) -> io::Result<()> {

        if self.output.len() >= OUTPUT_MAX {
            self.close();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "too much waits to be sent"));
        }

        self.output.extend_from_slice(&message.encode());
        self.flush()

    }

    /// Send what waits to be, as much as can be now. Failing, or nothing having been sent
    /// for [`SEND_WAIT`], closes the stream.
    ///
    /// It never blocks. It must be called each time the [`mio::Poll`] the stream is
    /// registered with wakes, and now and then anyway, for [`SEND_WAIT`] to be looked at.
    pub fn flush(&mut self) -> io::Result<()> {
        self.write_output().inspect_err(|_| self.close())
    }

    /// Write what waits to be sent, until the system takes no more, without blocking.
    fn write_output(&mut self) -> io::Result<()> {

        let mut written = 0;
        let blocked = loop {
            if written == self.output.len() {
                break false;
            }
            match self.stream.write(&self.output[written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => written += count,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break true,
                Err(e) => return Err(e),
            }
        };

        self.output.drain(..written);
        if !blocked {
            self.blocked_since = None;
        } else if written != 0 || self.blocked_since.is_none() {
            self.blocked_since = Some(Instant::now());
        } else if self.blocked_since.is_some_and(|since| since.elapsed() >= SEND_WAIT) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the other side reads nothing"));
        }

        Ok(())

    }

    /// The next message received, none until the rest of it comes. It fails with
    /// [`io::ErrorKind::InvalidData`] for a message that can't be read, the next one still
    /// can be, and otherwise once the stream is closed.
    ///
    /// It never blocks. It must be called until it gives none before waiting on the
    /// [`mio::Poll`] the stream is registered with, which only tells of bytes coming, not of
    /// those left unread.
    pub fn receive(&mut self) -> io::Result<Option<Message>> {
        loop {

            if let Some(frame_end) = self.frame_end() {
                let message = Message::decode(&self.input[4..frame_end]);
                self.input.drain(..frame_end);
                return message.map(Some);
            }

            let mut bytes = [0; READ_SIZE];
            match self.stream.read(&mut bytes) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(count) => self.input.extend_from_slice(&bytes[..count]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
            }

        }
    }

    /// Where the first message received ends, its length in front included, if it is whole.
    fn frame_end(&self) -> Option<usize> {
        let len = self.input.first_chunk::<4>()?;
        let end = 4 + u32::from_le_bytes(*len) as usize;
        (self.input.len() >= end).then_some(end)
    }

    /// Close the stream, what waits to be sent lost: receiving then fails once what already
    /// came is read.
    pub fn close(&mut self) {
        self.output.clear();
        let _ = self.stream.shutdown(Shutdown::Both);
    }

}

/// It is registered to be told when more can be sent too, whatever it is registered for.
impl Source for FramedStream {

    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.stream.register(registry, token, interests | Interest::WRITABLE)
    }

    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.stream.reregister(registry, token, interests | Interest::WRITABLE)
    }

    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
        self.stream.deregister(registry)
    }

}


#[cfg(test)]
mod tests {

    use std::net::{self, TcpListener};
    use std::thread;

    use crate::hub::HostedId;

    use super::*;

    /// A framed stream, and the other side of it, plain and blocking.
    fn framed() -> (FramedStream, net::TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        stream.set_nonblocking(true).unwrap();
        let framed = FramedStream::new(TcpStream::from_std(stream)).unwrap();
        (framed, listener.accept().unwrap().0)
    }

    /// A call saying this many bytes.
    fn call(len: usize) -> Message {
        Message::Call { id: HostedId::Client(1), data: vec![5; len] }
    }

    /// The next thing received, waited for.
    fn received(framed: &mut FramedStream) -> io::Result<Message> {
        for _ in 0..5000 {
            if let Some(message) = framed.receive()? {
                return Ok(message);
            }
            thread::sleep(Duration::from_millis(1));
        }
        panic!("nothing received");
    }

    /// Messages are read whole, however they were cut on their way, an unreadable one
    /// skipped, up to the last before the stream closes.
    #[test]
    fn cut_messages() {

        let (mut framed, mut other) = framed();
        assert_eq!(framed.receive().unwrap(), None);

        let bytes = call(3).encode();
        for byte in &bytes[..bytes.len() - 1] {
            other.write_all(&[*byte]).unwrap();
            assert_eq!(framed.receive().unwrap(), None);
        }

        let mut rest = vec![bytes[bytes.len() - 1]];
        rest.extend([1, 0, 0, 0, 250]);
        rest.extend(call(100_000).encode());
        other.write_all(&rest).unwrap();
        drop(other);

        assert_eq!(received(&mut framed).unwrap(), call(3));
        assert_eq!(received(&mut framed).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(received(&mut framed).unwrap(), call(100_000));
        assert_eq!(received(&mut framed).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);

    }

    /// What the system doesn't take at once is sent later, whole and in order.
    #[test]
    fn slow_reader() {

        let (mut framed, mut other) = framed();
        let message = call(1 << 20);
        for _ in 0..10 {
            framed.send(&message).unwrap();
        }
        assert!(!framed.output.is_empty());

        let expected = message.encode().repeat(10);
        let mut bytes = vec![0; expected.len()];
        let reader = thread::spawn(move || {
            other.read_exact(&mut bytes).unwrap();
            bytes
        });
        while !framed.output.is_empty() {
            framed.flush().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(reader.join().unwrap() == expected);

    }

    /// Nothing sent for [`SEND_WAIT`], or too much waiting, closes the stream.
    #[test]
    fn unread() {

        let (mut framed, _other) = self::framed();
        assert!((0..100).any(|_| framed.send(&call(1 << 20)).is_err()));
        assert!(framed.send(&call(1)).is_err());

        let (mut framed, _other) = self::framed();
        for _ in 0..10 {
            framed.send(&call(1 << 20)).unwrap();
        }
        framed.flush().unwrap();
        framed.blocked_since = Some(Instant::now() - SEND_WAIT);
        assert_eq!(framed.flush().unwrap_err().kind(), io::ErrorKind::TimedOut);

    }

}
