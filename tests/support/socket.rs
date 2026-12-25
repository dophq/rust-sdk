//! Servers on a real socket, for what a fake transport can't show.

use std::{
  io::{Read, Write},
  net::{SocketAddr, TcpListener, TcpStream},
  sync::{Arc, Mutex},
  thread,
};

/// Answers each connection with what `respond` returns for the request text.
/// An empty answer closes the connection. It runs until the test process ends.
pub struct Server {
  pub address: SocketAddr,
  requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
  pub fn start(respond: impl Fn(&str) -> String + Send + 'static) -> Self {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    thread::spawn(move || {
      for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        let request = read_head(&mut stream);
        let response = respond(&request);
        seen.lock().unwrap().push(request);
        // A client that stops reading early is part of some tests.
        let _ = stream.write_all(response.as_bytes());
      }
    });
    Self { address, requests }
  }

  pub fn url(&self) -> String {
    format!("http://{}", self.address)
  }

  pub fn requests(&self) -> Vec<String> {
    self.requests.lock().unwrap().clone()
  }
}

fn read_head(stream: &mut TcpStream) -> String {
  let mut head = Vec::new();
  let mut byte = [0];
  // The first byte of a TLS handshake. It has no blank line to wait for.
  while !head.starts_with(&[22])
    && !head.ends_with(b"\r\n\r\n")
    && stream.read(&mut byte).unwrap_or(0) == 1
  {
    head.push(byte[0]);
  }
  if head.starts_with(&[22]) {
    // Windows resets a connection that is closed with bytes left unread, and the
    // client then loses the answer. Take the whole handshake message.
    let mut header = [0; 4];
    stream.read_exact(&mut header).unwrap();
    let length = u16::from_be_bytes([header[2], header[3]]);
    stream
      .read_exact(&mut vec![0; usize::from(length)])
      .unwrap();
  }
  String::from_utf8_lossy(&head).into_owned()
}

/// An HTTP/1.1 response with a body, and any extra header lines.
pub fn http(
  status: &str,
  headers: &str,
  body: &str,
) -> String {
  format!(
    "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n{headers}\r\n{body}",
    body.len()
  )
}
