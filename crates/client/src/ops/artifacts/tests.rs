use super::Client;
use crate::error::ClientError;
use protocol::TaskId;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn artifact_server(
    response: &'static [u8],
    stall: bool,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 512];
        let _ = stream.read(&mut request).await;
        let _ = stream.write_all(response).await;
        let _ = stream.flush().await;
        if stall {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    (address, server)
}

#[tokio::test]
async fn artifact_download_idle_timeout_bounds_a_stalled_body_and_redacts_the_url() {
    let (address, server) = artifact_server(
        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhello",
        true,
    )
    .await;
    let client = Client::new(format!("http://{address}"), "token").unwrap();
    let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let started = Instant::now();
    let error = client
        .download_artifact_with_timeout(
            &task_id,
            "art_1",
            &mut tokio::io::sink(),
            Duration::from_millis(50),
        )
        .await
        .expect_err("the body stalls before Content-Length is satisfied");
    assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(!error.to_string().contains(&address.to_string()), "{error}");
    assert!(!error.to_string().contains(task_id.as_str()), "{error}");
    server.abort();
}

#[tokio::test]
async fn artifact_download_transport_errors_never_echo_the_request_url() {
    let (address, server) = artifact_server(
        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhello",
        false,
    )
    .await;
    let client = Client::new(format!("http://{address}"), "token").unwrap();
    let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let error = client
        .download_artifact(&task_id, "art_1", &mut tokio::io::sink())
        .await
        .expect_err("the body ends before Content-Length");
    assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    let text = error.to_string();
    assert!(!text.contains("http://"), "{text}");
    assert!(!text.contains(&address.to_string()), "{text}");
    assert!(!text.contains(task_id.as_str()), "{text}");
    server.abort();
}
