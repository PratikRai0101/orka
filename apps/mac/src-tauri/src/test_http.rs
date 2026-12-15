//! A real HTTP service for tests, on every platform.
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One real HTTP exchange per expected request. A repeated request or a
/// changed request body fails at the transport boundary.
pub(crate) async fn serve(listener: TcpListener, expected: Vec<(&'static str, Value, u16, Value)>) {
    for (route, expected_body, status, response) in expected {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let (line, actual) = read_request(&mut socket).await;
        assert_eq!(line, route);
        assert_eq!(actual, expected_body);
        respond(socket, status, &response).await;
    }
}

/// Reads one request: its method and path, and its JSON body or null.
pub(crate) async fn read_request(socket: &mut BufReader<TcpStream>) -> (String, Value) {
    let (route, headers) = read_head(socket).await;
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .map_or(0, |(_, value)| value.parse().unwrap());
    let mut bytes = vec![0; length];
    socket.read_exact(&mut bytes).await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (route, body)
}

/// Reads a request's method and path, and its headers with lowercase names.
pub(crate) async fn read_head(
    socket: &mut BufReader<TcpStream>,
) -> (String, Vec<(String, String)>) {
    let mut line = String::new();
    socket.read_line(&mut line).await.unwrap();
    let route = line.trim_end().trim_end_matches(" HTTP/1.1").to_owned();
    let mut headers = Vec::new();
    loop {
        line.clear();
        assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    (route, headers)
}

pub(crate) async fn respond(mut socket: BufReader<TcpStream>, status: u16, response: &Value) {
    let body = response.to_string();
    socket.write_all(format!("HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
}
