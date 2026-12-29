//! The way to the CloudGO AI Gateway from outside the company's network. The gateway answers in that
//! network, or through the company's VPN: an Outline server, which speaks Shadowsocks. OMP gets a
//! proxy on loopback that leads to the gateway and nowhere else. It connects directly where that
//! works, else through the VPN, and leaves the computer's own network alone.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use md5::{Digest, Md5};
use percent_encoding::percent_decode_str;
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::hkdf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};

use super::lock;

/// How long the gateway gets to answer directly before the VPN is tried.
const DIRECT_WAIT: Duration = Duration::from_secs(2);
const VPN_WAIT: Duration = Duration::from_secs(6);
/// The last try, for a network that is only slow.
const LAST_WAIT: Duration = Duration::from_secs(15);
const CLIENT_WAIT: Duration = Duration::from_secs(30);
/// How long a network that needed the VPN is taken to need it still.
const REMEMBERED: Duration = Duration::from_secs(5 * 60);
/// The most a Shadowsocks chunk carries.
const MAX_CHUNK: usize = 0x3fff;
const TAG: usize = 16;
const EXTENSION: &str = include_str!("cloudgo_vpn.ts");

/// An Outline access key, `ss://…`.
#[derive(Clone)]
pub struct Key {
    host: String,
    port: u16,
    cipher: &'static aead::Algorithm,
    secret: Vec<u8>,
}

impl Key {
    pub fn parse(text: &str) -> Result<Key, String> {
        const WRONG: &str = "Enter the VPN key as you were given it, starting with ss://.";
        let rest = text.trim().strip_prefix("ss://").ok_or(WRONG)?;
        let rest = rest.split('#').next().unwrap_or(rest);
        let decode = |text: &str| {
            let text = percent_decode_str(text).decode_utf8().ok()?.trim_end_matches('=').replace('+', "-").replace('/', "_");
            String::from_utf8(URL_SAFE_NO_PAD.decode(text).ok()?).ok()
        };
        // Older keys are encoded as a whole.
        let whole = if rest.contains('@') { None } else { Some(decode(rest).ok_or(WRONG)?) };
        let (user, server) = whole.as_deref().unwrap_or(rest).rsplit_once('@').ok_or(WRONG)?;
        let user = match (&whole, decode(user)) {
            (None, Some(decoded)) if decoded.contains(':') => decoded,
            (None, _) => percent_decode_str(user).decode_utf8().map_err(|_| WRONG)?.into_owned(),
            (Some(_), _) => user.to_owned(),
        };
        let (method, password) = user.split_once(':').ok_or(WRONG)?;
        let url = url::Url::parse(&format!("ss://{server}")).map_err(|_| WRONG)?;
        if url.query_pairs().any(|(name, value)| name == "plugin" && !value.is_empty()) {
            return Err("This VPN key needs a Shadowsocks plugin, which Zerux does not have.".to_owned());
        }
        let cipher = match method.to_lowercase().as_str() {
            "chacha20-ietf-poly1305" => &aead::CHACHA20_POLY1305,
            "aes-256-gcm" => &aead::AES_256_GCM,
            "aes-128-gcm" => &aead::AES_128_GCM,
            _ => return Err(format!("Zerux does not know the encryption '{method}' of this VPN key.")),
        };
        let host = url.host_str().filter(|host| !host.is_empty()).ok_or(WRONG)?.trim_matches(['[', ']']).to_owned();
        Ok(Key { host, port: url.port().ok_or(WRONG)?, cipher, secret: secret(password, cipher.key_len()) })
    }

    /// The cipher of one direction, whose key comes of `salt`.
    fn cipher(&self, salt: &[u8]) -> Cipher {
        struct Length(usize);
        impl hkdf::KeyType for Length {
            fn len(&self) -> usize {
                self.0
            }
        }
        let mut key = vec![0; self.secret.len()];
        let made = hkdf::Salt::new(hkdf::HKDF_SHA1_FOR_LEGACY_USE_ONLY, salt).extract(&self.secret);
        made.expand(&[b"ss-subkey"], Length(key.len())).and_then(|made| made.fill(&mut key)).expect("the length suits HKDF");
        Cipher { key: LessSafeKey::new(UnboundKey::new(self.cipher, &key).expect("the length is the cipher's")), count: 0 }
    }
}

/// A key of `len` bytes from the password, as OpenSSL's `EVP_BytesToKey` makes it.
fn secret(password: &str, len: usize) -> Vec<u8> {
    let mut made: Vec<u8> = Vec::new();
    let mut last: Vec<u8> = Vec::new();
    while made.len() < len {
        last = Md5::new().chain_update(&last).chain_update(password).finalize().to_vec();
        made.extend(&last);
    }
    made.truncate(len);
    made
}

struct Cipher {
    key: LessSafeKey,
    count: u64,
}

impl Cipher {
    fn nonce(&mut self) -> Nonce {
        let mut nonce = [0; aead::NONCE_LEN];
        nonce[..8].copy_from_slice(&self.count.to_le_bytes());
        self.count += 1;
        Nonce::assume_unique_for_key(nonce)
    }

    /// Adds `data` to `out` as chunks: each its length, then itself, both sealed.
    fn seal(&mut self, data: &[u8], out: &mut Vec<u8>) {
        for chunk in data.chunks(MAX_CHUNK) {
            for part in [&(chunk.len() as u16).to_be_bytes()[..], chunk] {
                let start = out.len();
                out.extend_from_slice(part);
                let nonce = self.nonce();
                let tag = self.key.seal_in_place_separate_tag(nonce, Aad::empty(), &mut out[start..]).expect("a chunk is short");
                out.extend_from_slice(tag.as_ref());
            }
        }
    }

    fn open<'a>(&mut self, sealed: &'a mut [u8]) -> std::io::Result<&'a [u8]> {
        let nonce = self.nonce();
        self.key.open_in_place(nonce, Aad::empty(), sealed).map(|open| &*open).map_err(|_| std::io::Error::other("the VPN server answered with another key"))
    }
}

/// The two directions of a connection to the gateway; `None` for a cipher is a direct one.
struct Sender(OwnedWriteHalf, Option<Cipher>);

impl Sender {
    async fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
        let Some(cipher) = &mut self.1 else { return self.0.write_all(data).await };
        let mut sealed = Vec::with_capacity(data.len() + 4 * TAG);
        cipher.seal(data, &mut sealed);
        self.0.write_all(&sealed).await
    }
}

struct Receiver {
    stream: OwnedReadHalf,
    key: Option<Key>,
    cipher: Option<Cipher>,
}

impl Receiver {
    /// The next piece, empty at the end.
    async fn receive(&mut self, piece: &mut Vec<u8>) -> std::io::Result<()> {
        piece.clear();
        let Some(key) = &self.key else {
            piece.reserve(MAX_CHUNK);
            return self.stream.read_buf(piece).await.map(drop);
        };
        if self.cipher.is_none() {
            let mut salt = vec![0; key.secret.len()];
            self.stream.read_exact(&mut salt).await?;
            self.cipher = Some(key.cipher(&salt));
        }
        let cipher = self.cipher.as_mut().expect("made above");
        let mut length = [0; 2 + TAG];
        // It ends between two chunks, or was cut off.
        if self.stream.read(&mut length[..1]).await? == 0 {
            return Ok(());
        }
        self.stream.read_exact(&mut length[1..]).await?;
        let length = cipher.open(&mut length)?;
        let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
        piece.resize(length + TAG, 0);
        self.stream.read_exact(piece).await?;
        cipher.open(piece)?;
        piece.truncate(length);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Direct,
    Vpn,
}

struct Route {
    host: String,
    port: u16,
    key: Key,
    /// Never goes directly, to try the key.
    only_vpn: bool,
    /// The network that needed the VPN, by this computer's address in it, and when.
    needed: Mutex<Option<(Option<IpAddr>, Instant)>>,
}

/// This computer's address in the network it is in. Nothing is sent.
fn own_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(1, 1, 1, 1), 53)).ok()?;
    socket.local_addr().ok().map(|address| address.ip())
}

impl Route {
    fn ways(&self) -> &'static [(Way, Duration)] {
        const FIRST: [(Way, Duration); 3] = [(Way::Direct, DIRECT_WAIT), (Way::Vpn, VPN_WAIT), (Way::Direct, LAST_WAIT)];
        let needed = lock(&self.needed).is_some_and(|(address, at)| at.elapsed() < REMEMBERED && address == own_address());
        match (self.only_vpn, needed) {
            (true, _) => &FIRST[1..2],
            (_, true) => &FIRST[1..],
            _ => &FIRST,
        }
    }

    /// Connects by `way` and sends `hello`: the connection with the first piece of the answer.
    async fn open(&self, way: Way, hello: &[u8]) -> std::io::Result<(Sender, Receiver, Vec<u8>)> {
        let vpn = (way == Way::Vpn).then_some(&self.key);
        let stream = match vpn {
            Some(key) => TcpStream::connect((key.host.as_str(), key.port)).await?,
            None => TcpStream::connect((self.host.as_str(), self.port)).await?,
        };
        stream.set_nodelay(true)?;
        let (read, mut write) = stream.into_split();
        let sender = match vpn {
            None => {
                write.write_all(hello).await?;
                Sender(write, None)
            }
            Some(key) => {
                let mut sent = vec![0; key.secret.len()];
                getrandom::fill(&mut sent).map_err(std::io::Error::other)?;
                let mut cipher = key.cipher(&sent);
                // Where to go, by name, then what to send there.
                let mut first = vec![3, self.host.len() as u8];
                first.extend(self.host.as_bytes());
                first.extend(self.port.to_be_bytes());
                first.extend(hello);
                cipher.seal(&first, &mut sent);
                write.write_all(&sent).await?;
                Sender(write, Some(cipher))
            }
        };
        let mut receiver = Receiver { stream: read, key: vpn.cloned(), cipher: None };
        let mut answer = Vec::new();
        receiver.receive(&mut answer).await?;
        if answer.is_empty() { Err(std::io::ErrorKind::UnexpectedEof.into()) } else { Ok((sender, receiver, answer)) }
    }

    /// Serves one `CONNECT` of the gateway.
    async fn serve(&self, mut client: TcpStream) -> std::io::Result<()> {
        client.set_nodelay(true)?;
        let asked = tokio::time::timeout(CLIENT_WAIT, head(&mut client)).await??;
        if !asked.starts_with(format!("CONNECT {}:{} ", self.host, self.port).as_bytes()) {
            return client.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n").await;
        }
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
        // A TLS hello starts nothing at the gateway, so it can be sent again another way.
        let hello = tokio::time::timeout(CLIENT_WAIT, hello(&mut client)).await??;
        for (way, wait) in self.ways() {
            let Ok(Ok((mut sender, mut receiver, mut piece))) = tokio::time::timeout(*wait, self.open(*way, &hello)).await else { continue };
            *lock(&self.needed) = (*way == Way::Vpn).then(|| (own_address(), Instant::now()));
            let (mut read, mut write) = client.into_split();
            let up = async {
                let mut data = Vec::with_capacity(MAX_CHUNK);
                while read.read_buf(&mut data).await? > 0 {
                    sender.send(&data).await?;
                    data.clear();
                }
                sender.0.shutdown().await
            };
            let down = async {
                while !piece.is_empty() {
                    write.write_all(&piece).await?;
                    receiver.receive(&mut piece).await?;
                }
                write.shutdown().await
            };
            // The gateway's end ends it; the client may only be done sending.
            return tokio::select! {
                done = down => done,
                Err(error) = up => Err(error),
            };
        }
        Ok(())
    }

    /// The address of a proxy that leads to the gateway.
    async fn start(self) -> std::io::Result<String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let proxy = format!("http://{}", listener.local_addr()?);
        let route = Arc::new(self);
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let route = Arc::clone(&route);
                tokio::spawn(async move { route.serve(client).await });
            }
        });
        Ok(proxy)
    }
}

/// The head of a request, up to its empty line.
async fn head(client: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8192 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        head.push(client.read_u8().await?);
    }
    Ok(head)
}

/// The first TLS record, which may come in pieces.
async fn hello(client: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut record = vec![0; 5];
    client.read_exact(&mut record).await?;
    record.resize(5 + usize::from(u16::from_be_bytes([record[3], record[4]])), 0);
    client.read_exact(&mut record[5..]).await?;
    Ok(record)
}

/// The proxies that run, by the gateway and the key they are for. One stays when the key changes:
/// an OMP may still use it.
#[derive(Default)]
pub struct Proxies(tokio::sync::Mutex<Vec<(String, String, String)>>);

fn key_file(data_dir: &Path) -> PathBuf {
    data_dir.join("providers/cloudgo-vpn-key")
}

/// Keeps the key the user typed, readable for the user only.
pub fn save(data_dir: &Path, key: &str) -> Result<(), String> {
    super::accounts::write_private(&key_file(data_dir), key)
}

/// The host and port of a gateway that a VPN may lead to.
fn target(address: &str) -> Option<(String, u16)> {
    let url = url::Url::parse(address).ok().filter(|url| url.scheme() == "https")?;
    Some((url.host_str()?.to_owned(), url.port_or_known_default()?))
}

async fn start(address: &str, key: &str, only_vpn: bool) -> Result<Option<String>, String> {
    let key = Key::parse(key)?;
    let Some((host, port)) = target(address) else { return Ok(None) };
    let route = Route { host, port, key, only_vpn, needed: Mutex::default() };
    route.start().await.map(Some).map_err(|error| format!("Could not open the way to the gateway: {error}"))
}

/// A proxy that only takes the VPN of `key`, to try it. None for a gateway that needs none.
pub async fn trial(address: &str, key: &str) -> Result<Option<String>, String> {
    start(address, key, true).await
}

impl Proxies {
    /// The proxy to the gateway at `address`, with `typed` or the saved key. None without a key.
    pub async fn get(&self, data_dir: &Path, address: &str, typed: Option<&str>) -> Option<String> {
        let key = match typed {
            Some(key) => key.to_owned(),
            None => tokio::fs::read_to_string(key_file(data_dir)).await.ok()?,
        };
        let mut running = self.0.lock().await;
        if let Some((.., proxy)) = running.iter().find(|(to, with, _)| to == address && *with == key) {
            return Some(proxy.clone());
        }
        let proxy = start(address, &key, false).await.ok().flatten()?;
        running.push((address.to_owned(), key, proxy.clone()));
        Some(proxy)
    }
}

/// The variables and arguments that send an OMP to the gateway at `address` through `proxy`.
pub fn for_omp(data_dir: &Path, address: &str, proxy: &str) -> Option<([(String, String); 3], [String; 2])> {
    let url = url::Url::parse(address).ok()?;
    let host = url.port().map_or_else(|| url.host_str().unwrap_or_default().to_owned(), |port| format!("{}:{port}", url.host_str().unwrap_or_default()));
    let extension = data_dir.join("providers/cloudgo-vpn.ts");
    if std::fs::read_to_string(&extension).ok().as_deref() != Some(EXTENSION) {
        crate::paths::write_atomically(&extension, EXTENSION.as_bytes()).ok()?;
    }
    let env = [("PI_PROXY_CLOUDGO_CC", proxy), ("PI_PROXY_CLOUDGO_CX", proxy), ("ZERUX_GATEWAY_HOST", &host)];
    Some((env.map(|(name, value)| (name.to_owned(), value.to_owned())), ["--extension".to_owned(), extension.to_string_lossy().into_owned()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "a:b@c/ü";

    /// A TLS-like record that asks for `text`.
    fn record(text: &str) -> Vec<u8> {
        let mut record = vec![0x16, 3, 1];
        record.extend((text.len() as u16).to_be_bytes());
        record.extend(text.as_bytes());
        record
    }

    /// A server that answers everything it gets with `name` ahead of it.
    async fn echo(name: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut data = Vec::new();
                    while stream.read_buf(&mut data).await.is_ok_and(|read| read > 0) {
                        stream.write_all(&[name.as_bytes(), &data].concat()).await.unwrap();
                        data.clear();
                    }
                });
            }
        });
        port
    }

    /// A Shadowsocks server: it tells where it was sent, then gives back what it gets.
    async fn vpn(key: Key) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let key = key.clone();
                tokio::spawn(async move {
                    let (read, mut write) = stream.into_split();
                    let mut receiver = Receiver { stream: read, key: Some(key.clone()), cipher: None };
                    let mut piece = Vec::new();
                    // Another key ends the connection, without an answer.
                    receiver.receive(&mut piece).await?;
                    let host = piece[2..2 + usize::from(piece[1])].to_vec();
                    let rest = piece.split_off(2 + host.len() + 2);
                    let salt = vec![7; key.secret.len()];
                    write.write_all(&salt).await?;
                    let mut sender = Sender(write, Some(key.cipher(&salt)));
                    sender.send(&[b"vpn to ", &host[..], b": ", &rest].concat()).await?;
                    while { receiver.receive(&mut piece).await?; !piece.is_empty() } {
                        sender.send(&piece).await?;
                    }
                    std::io::Result::Ok(())
                });
            }
        });
        port
    }

    fn key(password: &str, port: u16) -> Key {
        let user = URL_SAFE_NO_PAD.encode(format!("chacha20-ietf-poly1305:{password}"));
        Key::parse(&format!("ss://{user}@127.0.0.1:{port}/?outline=1#Office")).unwrap()
    }

    async fn closed() -> u16 {
        TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port()
    }

    async fn connect(proxy: &str, target: &str) -> (TcpStream, String) {
        let mut client = TcpStream::connect(proxy.strip_prefix("http://").unwrap()).await.unwrap();
        client.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes()).await.unwrap();
        let head = String::from_utf8(head(&mut client).await.unwrap()).unwrap();
        (client, head)
    }

    /// What comes back for a hello, empty when the connection is closed.
    async fn asks(proxy: &str, port: u16) -> String {
        let (mut client, head) = connect(proxy, &format!("127.0.0.1:{port}")).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let hello = record("hi");
        // In pieces, as a long hello comes.
        client.write_all(&hello[..3]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        client.write_all(&hello[3..]).await.unwrap();
        let mut answer = vec![0; 100];
        let read = client.read(&mut answer).await.unwrap_or(0);
        String::from_utf8_lossy(&answer[..read]).into_owned()
    }

    fn route(port: u16, key: Key) -> Route {
        Route { host: "127.0.0.1".into(), port, key, only_vpn: false, needed: Mutex::default() }
    }

    #[test]
    fn a_key_is_read_in_each_of_its_forms() {
        let plain = format!("aes-256-gcm:{PASSWORD}");
        let encoded = URL_SAFE_NO_PAD.encode(&plain);
        let padded = base64::engine::general_purpose::STANDARD.encode(&plain);
        let forms = [
            format!(" ss://{encoded}@vpn.test:8388/?outline=1#Office%20VPN "),
            format!("ss://{}@vpn.test:8388", padded.replace('=', "%3D")),
            "ss://aes-256-gcm:a%3Ab%40c%2F%C3%BC@vpn.test:8388".to_owned(),
            format!("ss://{}#x", base64::engine::general_purpose::STANDARD.encode(format!("{plain}@vpn.test:8388"))),
        ];
        for form in forms {
            let key = Key::parse(&form).unwrap_or_else(|error| panic!("{form}: {error}"));
            assert_eq!((key.host.as_str(), key.port, &key.secret), ("vpn.test", 8388, &secret(PASSWORD, 32)), "{form}");
        }
        assert_eq!(Key::parse(&format!("ss://{encoded}@[::1]:8388")).unwrap().host, "::1");
        for wrong in ["", "https://vpn.test", "ss://", "ss://vpn.test:8388", "ss://!!@vpn.test:1", "ss://YTpi@vpn.test"] {
            assert!(Key::parse(wrong).is_err(), "{wrong}");
        }
        assert!(Key::parse(&format!("ss://{encoded}@vpn.test:1/?plugin=obfs")).err().unwrap().contains("plugin"));
        assert!(Key::parse("ss://rc4-md5:x@vpn.test:1").err().unwrap().contains("rc4-md5"));
    }

    #[test]
    fn a_password_makes_the_key_openssl_makes() {
        // openssl enc -aes-256-cbc -md md5 -nosalt -P -k foobar
        let hex: String = secret("foobar", 32).iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, "3858f62230ac3c915f300c664312c63f568378529614d22ddb49237d2f60bfdf");
    }

    #[tokio::test]
    async fn the_vpn_is_left_alone_where_the_gateway_answers() {
        let gateway = echo("direct ").await;
        let proxy = route(gateway, key("x", closed().await)).start().await.unwrap();
        assert!(asks(&proxy, gateway).await.starts_with("direct "));
        let (_, refused) = connect(&proxy, "example.com:443").await;
        assert!(refused.starts_with("HTTP/1.1 403"), "it leads nowhere else: {refused}");
    }

    #[tokio::test]
    async fn it_goes_through_the_vpn_where_the_gateway_does_not_answer() {
        let gateway = closed().await;
        let key = key(PASSWORD, 1);
        let port = vpn(key.clone()).await;
        let proxy = route(gateway, Key { port, ..key }).start().await.unwrap();
        for _ in 0..2 {
            assert!(asks(&proxy, gateway).await.starts_with("vpn to 127.0.0.1: "));
        }
        // More than a chunk holds, both ways.
        let (mut client, _) = connect(&proxy, &format!("127.0.0.1:{gateway}")).await;
        client.write_all(&record("hi")).await.unwrap();
        let mut start = vec![0; "vpn to 127.0.0.1: ".len() + 7];
        client.read_exact(&mut start).await.unwrap();
        let long: Vec<u8> = (0..200_000u32).map(|at| at as u8).collect();
        let (mut read, mut write) = client.split();
        let mut back = vec![0; long.len()];
        let (sent, got) = tokio::join!(write.write_all(&long), read.read_exact(&mut back));
        sent.and(got).unwrap();
        assert!(back == long);
    }

    #[tokio::test]
    async fn a_network_that_needed_the_vpn_is_remembered_until_it_changes() {
        let route = route(1, key("x", 1));
        let first = |route: &Route| route.ways()[0].0 == Way::Vpn;
        assert!(!first(&route));
        *lock(&route.needed) = Some((own_address(), Instant::now()));
        assert!(first(&route));
        *lock(&route.needed) = Some((Some(Ipv4Addr::new(192, 0, 2, 1).into()), Instant::now()));
        assert!(!first(&route), "another network is tried directly");
    }

    #[tokio::test]
    async fn a_vpn_that_fails_leaves_the_direct_way() {
        let gateway = echo("direct ").await;
        let port = vpn(key("right", 1)).await;
        let broken = route(gateway, Key { port, ..key("wrong", 1) });
        *lock(&broken.needed) = Some((own_address(), Instant::now()));
        assert!(asks(&broken.start().await.unwrap(), gateway).await.starts_with("direct "));
        // While a key is tried, nothing hides that it does not work.
        let trial = Route { only_vpn: true, ..route(gateway, Key { port, ..key("wrong", 1) }) };
        assert_eq!(asks(&trial.start().await.unwrap(), gateway).await, "");
    }
}
