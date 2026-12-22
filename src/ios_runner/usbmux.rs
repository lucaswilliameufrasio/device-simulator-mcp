//! Minimal client for the usbmuxd service that ships with macOS. It opens a
//! byte stream to a loopback port of one cabled device, like `iproxy` does.
use std::io::Cursor;

use anyhow::Context;
use plist::{Dictionary, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const HEADER_BYTES: u32 = 16;
const MAX_MESSAGE_BYTES: u32 = 1024 * 1024;
const PLIST_VERSION: u32 = 1;
const PLIST_MESSAGE: u32 = 8;
const CONNECTION_REFUSED: u64 = 3;

fn message(kind: &str) -> Dictionary {
    let mut message = Dictionary::new();
    message.insert("MessageType".to_owned(), kind.into());
    message.insert("ProgName".to_owned(), "device-simulator-mcp".into());
    message.insert(
        "ClientVersionString".to_owned(),
        "device-simulator-mcp".into(),
    );
    message
}

async fn exchange(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    message: Dictionary,
) -> anyhow::Result<Value> {
    let mut body = Vec::new();
    Value::Dictionary(message).to_writer_xml(&mut body)?;
    let mut packet = Vec::with_capacity(body.len() + HEADER_BYTES as usize);
    let length = HEADER_BYTES + u32::try_from(body.len())?;
    for field in [length, PLIST_VERSION, PLIST_MESSAGE, 1] {
        packet.extend_from_slice(&field.to_le_bytes());
    }
    packet.extend_from_slice(&body);
    stream.write_all(&packet).await?;

    // Read exactly one message: later bytes already belong to the device stream.
    let length = stream.read_u32_le().await?;
    anyhow::ensure!(
        (HEADER_BYTES..=MAX_MESSAGE_BYTES).contains(&length),
        "usbmuxd returned an invalid message length"
    );
    let mut rest = vec![0; length as usize - 4];
    stream.read_exact(&mut rest).await?;
    Value::from_reader(Cursor::new(&rest[HEADER_BYTES as usize - 4..]))
        .context("usbmuxd returned an invalid message")
}

fn cabled_device_id(response: &Value, udid: &str) -> Option<u64> {
    let devices = response.as_dictionary()?.get("DeviceList")?.as_array()?;
    devices.iter().find_map(|device| {
        let device = device.as_dictionary()?;
        let properties = device.get("Properties")?.as_dictionary()?;
        let text = |key| properties.get(key).and_then(Value::as_string);
        (text("ConnectionType") == Some("USB")
            && text("SerialNumber").is_some_and(|serial| serial.eq_ignore_ascii_case(udid)))
        .then(|| device.get("DeviceID")?.as_unsigned_integer())
        .flatten()
    })
}

/// `Ok(false)` means nothing listens on that device port yet.
fn connect_result(response: &Value) -> anyhow::Result<bool> {
    let number = response
        .as_dictionary()
        .and_then(|fields| fields.get("Number"))
        .and_then(Value::as_unsigned_integer)
        .context("usbmuxd returned no connection result")?;
    match number {
        0 => Ok(true),
        CONNECTION_REFUSED => Ok(false),
        code => anyhow::bail!("usbmuxd could not reach the iPhone (code {code})"),
    }
}

async fn connect_through<S, F>(
    mut open: impl FnMut() -> F,
    udid: &str,
    port: u16,
) -> anyhow::Result<Option<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: Future<Output = std::io::Result<S>>,
{
    let unavailable = "usbmuxd is unavailable; physical iPhones require macOS";
    let mut stream = open().await.context(unavailable)?;
    let devices = exchange(&mut stream, message("ListDevices")).await?;
    let device_id = cabled_device_id(&devices, udid).ok_or_else(|| {
        anyhow::anyhow!(
            "the iPhone is not connected by USB cable; connect and unlock it, or set IOS_RUNNER_TRANSPORT=xcode for a slower wireless session"
        )
    })?;
    let mut stream = open().await.context(unavailable)?;
    let mut request = message("Connect");
    request.insert("DeviceID".to_owned(), device_id.into());
    // The service expects the port in network byte order.
    request.insert("PortNumber".to_owned(), u64::from(port.to_be()).into());
    let response = exchange(&mut stream, request).await?;
    Ok(connect_result(&response)?.then_some(stream))
}

#[cfg(unix)]
pub(super) async fn connect(
    udid: &str,
    port: u16,
) -> anyhow::Result<Option<tokio::net::UnixStream>> {
    let connection = connect_through(
        || tokio::net::UnixStream::connect("/var/run/usbmuxd"),
        udid,
        port,
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), connection)
        .await
        .context("usbmuxd did not answer in time")?
}

#[cfg(not(unix))]
pub(super) async fn connect(
    _udid: &str,
    _port: u16,
) -> anyhow::Result<Option<tokio::net::TcpStream>> {
    anyhow::bail!("physical iPhones require macOS")
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    use super::*;

    fn dictionary(fields: Vec<(&str, Value)>) -> Value {
        Value::Dictionary(
            fields
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    fn device(id: u64, serial: &str, connection: &str) -> Value {
        dictionary(vec![
            ("DeviceID", id.into()),
            (
                "Properties",
                dictionary(vec![
                    ("SerialNumber", serial.into()),
                    ("ConnectionType", connection.into()),
                ]),
            ),
        ])
    }

    async fn read_message(stream: &mut tokio::io::DuplexStream) -> Value {
        let length = stream.read_u32_le().await.unwrap() as usize;
        let mut rest = vec![0; length - 4];
        stream.read_exact(&mut rest).await.unwrap();
        plist::from_bytes(&rest[12..]).unwrap()
    }

    async fn write_message(stream: &mut tokio::io::DuplexStream, value: Value) {
        let mut body = Vec::new();
        value.to_writer_xml(&mut body).unwrap();
        let mut packet = Vec::new();
        for field in [body.len() as u32 + 16, 1, 8, 1] {
            packet.extend_from_slice(&field.to_le_bytes());
        }
        packet.extend_from_slice(&body);
        stream.write_all(&packet).await.unwrap();
    }

    async fn scenario(result: u64, udid: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let (list_client, mut list_server) = tokio::io::duplex(8192);
        let (connect_client, mut connect_server) = tokio::io::duplex(8192);
        let clients = Arc::new(Mutex::new(VecDeque::from([list_client, connect_client])));
        tokio::spawn(async move {
            let request = read_message(&mut list_server).await;
            assert_eq!(
                request.as_dictionary().unwrap()["MessageType"].as_string(),
                Some("ListDevices")
            );
            let devices = Value::Array(vec![
                device(4, "PHONE-1", "Network"),
                device(9, "PHONE-1", "USB"),
                device(5, "PHONE-2", "USB"),
            ]);
            write_message(&mut list_server, dictionary(vec![("DeviceList", devices)])).await;
            let request = read_message(&mut connect_server).await;
            let request = request.as_dictionary().unwrap();
            assert_eq!(request["DeviceID"].as_unsigned_integer(), Some(9));
            assert_eq!(
                request["PortNumber"].as_unsigned_integer(),
                Some(u64::from(39_173_u16.to_be()))
            );
            write_message(
                &mut connect_server,
                dictionary(vec![("Number", result.into())]),
            )
            .await;
            let _ = connect_server.write_all(b"device").await;
        });
        let stream = connect_through(
            || {
                let client = clients.lock().unwrap().pop_front().unwrap();
                async { Ok(client) }
            },
            udid,
            39_173,
        )
        .await?;
        let Some(mut stream) = stream else {
            return Ok(None);
        };
        let mut bytes = vec![0; 6];
        stream.read_exact(&mut bytes).await?;
        Ok(Some(bytes))
    }

    #[tokio::test]
    async fn connects_to_the_cabled_device_without_consuming_its_stream() {
        assert_eq!(scenario(0, "phone-1").await.unwrap().unwrap(), b"device");
    }

    #[tokio::test]
    async fn separates_a_closed_port_from_real_failures() {
        assert!(scenario(3, "PHONE-1").await.unwrap().is_none());
        assert!(scenario(2, "PHONE-1").await.is_err());
        let error = scenario(0, "PHONE-3").await.unwrap_err().to_string();
        assert!(error.contains("USB cable"));
    }
}
