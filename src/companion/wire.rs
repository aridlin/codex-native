//! Two outbound HTTPS connections meet at a byte relay. An independent
//! TLS 1.3 session terminates on this laptop. The app pins its certificate.
use super::{Action, Saved, deliver};
use crate::{Sender, file_lock::read_private};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};
use std::{
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const HOST: &str = "het.aridlin.pl";
const LIMIT: usize = 12 * 1024 * 1024;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub(super) fn random() -> io::Result<String> {
    let mut buf = [0; 32];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| ErrorKind::Other)?;
    Ok(hex(&buf))
}
pub(super) fn valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn hash(data: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, data).as_ref())
}

pub(super) fn certificate(dir: &Path, create: bool) -> Result<Vec<u8>> {
    let path = dir.join("cert.der");
    let key = dir.join("key.pem");
    if create && !path.exists() {
        let out = Command::new("/usr/bin/openssl")
            .args([
                "req",
                "-new",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-days",
                "3650",
                "-nodes",
                "-subj",
                "/CN=codex-native.invalid",
                "-outform",
                "DER",
                "-keyout",
            ])
            .arg(&key)
            .stdin(Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err("certificate generation failed".into());
        }
        super::save(&path, &out.stdout)?;
    }
    read_private(&path, 4096)?.ok_or("missing certificate".into())
}

pub(super) struct Identity {
    host: String,
    outer: Arc<ClientConfig>,
    inner: Arc<ServerConfig>,
}
impl Identity {
    pub(super) fn load(dir: &Path, cert: Vec<u8>) -> Result<Self> {
        let auth = read_private(&dir.parent().ok_or("config")?.join("host.env"), 256)?
            .ok_or("missing host")?;
        let host = std::str::from_utf8(&auth)?
            .trim()
            .strip_prefix("CODEX_RELAY_HOST=")
            .filter(|s| valid(s))
            .ok_or("host")?
            .to_owned();
        let data = read_private(&dir.join("key.pem"), 4096)?.ok_or("missing key")?;
        use rustls::pki_types::pem::PemObject;
        let key = PrivatePkcs8KeyDer::from_pem_slice(&data)?;
        // Match the existing native client. ureq enables rustls/custom-provider,
        // so automatic process-wide provider selection is unavailable.
        #[allow(
            deprecated,
            reason = "ring is the provider packaged for this application"
        )]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let inner = ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(cert)], key.into())?;
        let mut outer = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(RootCertStore::from_iter(
                webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
            ))
            .with_no_client_auth();
        outer.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            host,
            outer: Arc::new(outer),
            inner: Arc::new(inner),
        })
    }
}
#[derive(Default)]
pub(super) struct Stop {
    stopped: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}
impl Stop {
    pub(super) fn cancel(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(s) = self.socket.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
    fn cancelled(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}
pub(super) struct Worker {
    pub identity: Identity,
    pub pair: Saved,
    pub stop: Arc<Stop>,
    pub tx: Sender,
    pub epoch: u64,
}

fn receive(io: &mut impl Read) -> Result<Value> {
    let mut n = [0; 4];
    io.read_exact(&mut n)?;
    let len = u32::from_be_bytes(n) as usize;
    if !(1..=LIMIT).contains(&len) {
        return Err("frame length".into());
    }
    let mut bytes = vec![0; len];
    io.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}
fn send(io: &mut impl Write, v: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(v)?;
    if bytes.len() > LIMIT {
        return Err("frame length".into());
    }
    io.write_all(&(bytes.len() as u32).to_be_bytes())?;
    io.write_all(&bytes)?;
    io.flush()?;
    Ok(())
}

impl Worker {
    pub(super) fn start(self) {
        thread::spawn(move || {
            while !self.stop.cancelled() && !self.tx.is_closed() {
                let _ = self.run();
                self.stop.socket.lock().unwrap().take();
                if self.stop.cancelled() {
                    break;
                }
                deliver(&self.tx, Action::Status(self.epoch, "Reconnecting…"));
                thread::sleep(Duration::from_secs(2));
            }
        });
    }
    fn run(&self) -> Result<()> {
        let mut sockets = (HOST, 443).to_socket_addrs()?;
        let tcp = sockets
            .find_map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(7)).ok())
            .ok_or("connect")?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(Duration::from_secs(15)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(15)))?;
        *self.stop.socket.lock().unwrap() = Some(tcp.try_clone()?);
        if self.stop.cancelled() {
            return Ok(());
        }
        let mut relay = StreamOwned::new(
            ClientConnection::new(self.identity.outer.clone(), HOST.try_into()?)?,
            tcp,
        );
        let req = format!(
            "GET /codex-native/v1/connect HTTP/1.1\r\nHost: {HOST}\r\nConnection: Upgrade\r\nUpgrade: codex-pair-v1\r\nX-Side: desktop\r\nX-Channel: {}\r\nAuthorization: Bearer {}\r\n\r\n",
            self.pair.channel, self.identity.host
        );
        relay.write_all(req.as_bytes())?;
        relay.flush()?;
        let mut header = Vec::new();
        let mut one = [0];
        while !header.ends_with(b"\r\n\r\n") {
            if header.len() >= 8192 {
                return Err("invalid headers".into());
            }
            relay.read_exact(&mut one)?;
            header.push(one[0]);
        }
        let status = std::str::from_utf8(&header)?.to_ascii_lowercase();
        if !status.starts_with("http/1.1 101 ")
            || !status.contains("\r\nupgrade: codex-pair-v1\r\n")
        {
            return Err("upgrade".into());
        }
        deliver(
            &self.tx,
            Action::Status(self.epoch, "Online · waiting for phone"),
        );
        relay
            .sock
            .set_read_timeout(Some(Duration::from_secs(100)))?;
        relay.read_exact(&mut one)?;
        if one != [1] {
            return Err("unavailable".into());
        }
        relay.sock.set_read_timeout(Some(Duration::from_secs(16)))?;
        let mut peer = StreamOwned::new(ServerConnection::new(self.identity.inner.clone())?, relay);
        let hello = receive(&mut peer)?;
        let token = hello["token"]
            .as_str()
            .filter(|s| valid(s))
            .ok_or("token")?;
        if hello["op"] != "hello" {
            return Err("protocol".into());
        }
        let proof = hash(token.as_bytes());
        if self.pair.proof.is_empty() {
            let invite = hello["invite"].as_str().ok_or("invite")?;
            if !valid(invite) || hash(invite.as_bytes()) != self.pair.invitation {
                return Err("invalid invite".into());
            }
            deliver(&self.tx, Action::Confirm(self.epoch, proof));
            send(&mut peer, &json!({"pending":true}))?;
            return Ok(());
        }
        if self.pair.proof != proof {
            send(&mut peer, &json!({"denied":true}))?;
            return Ok(());
        }
        deliver(&self.tx, Action::Status(self.epoch, "Phone connected"));
        send(&mut peer, &json!({"paired":true}))?;
        let mut previous = None;
        while !self.stop.cancelled() {
            let request = receive(&mut peer)?;
            let snapshot = request["op"] == "state" && request["incremental"] == true;
            let (response, rx) = mpsc::sync_channel(1);
            deliver(&self.tx, Action::Request(self.epoch, request, response));
            let out = rx.recv_timeout(Duration::from_secs(10))?;
            if self.stop.cancelled() {
                break;
            }
            // The phone asks every second while visible. Avoid retransmitting
            // the entire transcript on an idle mobile data connection.
            if snapshot {
                let current = hash(&serde_json::to_vec(&out)?);
                if previous.as_ref() == Some(&current) {
                    send(&mut peer, &json!({"unchanged":true}))?;
                    continue;
                }
                previous = Some(current);
            } else {
                previous = None
            }
            send(&mut peer, &out)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_json_frames() {
        let mut out = vec![];
        let body = json!({"op":"state","page":"example"});
        send(&mut out, &body).unwrap();
        assert_eq!(receive(&mut out.as_slice()).unwrap(), body);
        for bad in [
            &[][..],
            &[0, 0, 0, 0],
            &[255, 255, 255, 255],
            &[0, 0, 0, 2, 123],
        ] {
            assert!(receive(&mut &bad[..]).is_err());
        }
    }
}
