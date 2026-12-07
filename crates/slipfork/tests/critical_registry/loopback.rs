//! Loopback `Distribution v2` registry: the 401 Bearer challenge, the Basic-checked token, bearer-only blobs.

use super::*;

// ---------------------------------------------------------------------------------------------
// Loopback private registry: 401 Bearer challenge, Basic-checked token, bearer-only blobs.
// ---------------------------------------------------------------------------------------------

pub(super) struct Registry {
    pub(super) addr: String,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) state: Arc<Mutex<RegistryState>>,
    pub(super) accept: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub(super) struct RegistryState {
    pub(super) blobs: BTreeMap<(String, String), Vec<u8>>,
    pub(super) manifests: BTreeMap<(String, String), Vec<u8>>,
    pub(super) token_scopes: Vec<Option<String>>,
    pub(super) bearer_paths: Vec<String>,
    pub(super) unauthorized: Vec<String>,
}

impl Registry {
    pub(super) fn start(nonce: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the private registry");
        let addr = listener
            .local_addr()
            .expect("read the private registry address")
            .to_string();
        listener
            .set_nonblocking(true)
            .expect("make the private registry non-blocking");

        let config = b"{}".to_vec();
        let config_digest = registry::sha256_hex(&config);
        let os_release = format!("ID=slipfork-lab\nLAB_NONCE={nonce}\n").into_bytes();
        let marker = format!("marker-{nonce}\n").into_bytes();
        let mut state = RegistryState::default();
        seed(
            &mut state,
            "private/base",
            &["etc"],
            &[("etc/os-release", os_release.as_slice())],
            &config,
            &config_digest,
        );
        seed(
            &mut state,
            "private/tools",
            &[],
            &[("marker", marker.as_slice())],
            &config,
            &config_digest,
        );

        let state = Arc::new(Mutex::new(state));
        let stop = Arc::new(AtomicBool::new(false));
        let accept = {
            let stop = Arc::clone(&stop);
            let state = Arc::clone(&state);
            let realm = format!("http://{addr}/token");
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => serve(stream, &realm, &state),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            })
        };
        Self {
            addr,
            stop,
            state,
            accept: Some(accept),
        }
    }

    pub(super) fn reference(&self, repository: &str) -> String {
        format!("{}/{repository}:latest", self.addr)
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr.as_str());
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
    }
}

pub(super) fn seed(
    state: &mut RegistryState,
    repository: &str,
    directories: &[&str],
    files: &[(&str, &[u8])],
    config: &[u8],
    config_digest: &str,
) {
    let layer = gzip(&tar_layer(directories, files));
    let layer_digest = registry::sha256_hex(&layer);
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": OCI_MANIFEST,
        "config": {
            "mediaType": OCI_CONFIG,
            "digest": config_digest,
            "size": config.len(),
        },
        "layers": [{
            "mediaType": GZIP_LAYER,
            "digest": layer_digest,
            "size": layer.len(),
        }],
    }))
    .expect("encode the manifest");
    state
        .blobs
        .insert((repository.to_owned(), layer_digest), layer);
    state.blobs.insert(
        (repository.to_owned(), config_digest.to_owned()),
        config.to_vec(),
    );
    state
        .manifests
        .insert((repository.to_owned(), "latest".to_owned()), manifest);
}

pub(super) fn serve(mut stream: TcpStream, realm: &str, state: &Mutex<RegistryState>) {
    let Some((line, headers)) = registry::read_head(&mut stream) else {
        return;
    };
    let target = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let path = target.split('?').next().unwrap_or(&target);
    if path == "/token" {
        let expected = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{SECRET}"))
        );
        let scope = target
            .split_once('?')
            .and_then(|(_, query)| {
                query
                    .split('&')
                    .find_map(|part| part.strip_prefix("scope="))
            })
            .map(str::to_owned);
        let mut guard = state.lock().expect("lock the private registry");
        guard.token_scopes.push(scope);
        if headers.get("authorization").map(String::as_str) == Some(expected.as_str()) {
            drop(guard);
            registry::respond(
                &mut stream,
                200,
                "OK",
                &[("Content-Type", "application/json".to_owned())],
                format!("{{\"token\":\"{TOKEN}\"}}").as_bytes(),
            );
        } else {
            drop(guard);
            registry::respond(&mut stream, 401, "Unauthorized", &[], b"");
        }
        return;
    }
    if path == "/v2/" {
        registry::respond(
            &mut stream,
            401,
            "Unauthorized",
            &[(
                "WWW-Authenticate",
                registry::challenge(realm, "lab", "repository:private/base:pull"),
            )],
            b"",
        );
        return;
    }
    let Some(rest) = path.strip_prefix("/v2/") else {
        registry::respond(&mut stream, 404, "Not Found", &[], b"");
        return;
    };
    let Some(repository) = rest
        .split_once("/manifests/")
        .map(|(repository, _)| repository)
        .or_else(|| rest.split_once("/blobs/").map(|(repository, _)| repository))
    else {
        registry::respond(&mut stream, 404, "Not Found", &[], b"");
        return;
    };
    let expected = format!("Bearer {TOKEN}");
    if headers.get("authorization").map(String::as_str) != Some(expected.as_str()) {
        let scope = format!("repository:{repository}:pull");
        state
            .lock()
            .expect("lock the private registry")
            .unauthorized
            .push(path.to_owned());
        registry::respond(
            &mut stream,
            401,
            "Unauthorized",
            &[(
                "WWW-Authenticate",
                registry::challenge(realm, "lab", &scope),
            )],
            b"",
        );
        return;
    }
    state
        .lock()
        .expect("lock the private registry")
        .bearer_paths
        .push(path.to_owned());
    if let Some((repository, reference)) = rest.split_once("/manifests/") {
        let body = state
            .lock()
            .expect("lock the private registry")
            .manifests
            .get(&(repository.to_owned(), reference.to_owned()))
            .cloned();
        match body {
            Some(body) => registry::respond(
                &mut stream,
                200,
                "OK",
                &[
                    ("Content-Type", OCI_MANIFEST.to_owned()),
                    ("Docker-Content-Digest", registry::sha256_hex(&body)),
                ],
                &body,
            ),
            None => registry::respond(&mut stream, 404, "Not Found", &[], b""),
        }
        return;
    }
    if let Some((repository, digest)) = rest.split_once("/blobs/") {
        let blob = state
            .lock()
            .expect("lock the private registry")
            .blobs
            .get(&(repository.to_owned(), digest.to_owned()))
            .cloned();
        match blob {
            Some(blob) => registry::respond(
                &mut stream,
                200,
                "OK",
                &[("Content-Type", "application/octet-stream".to_owned())],
                &blob,
            ),
            None => registry::respond(&mut stream, 404, "Not Found", &[], b""),
        }
        return;
    }
    registry::respond(&mut stream, 404, "Not Found", &[], b"");
}

pub(super) fn tar_layer(directories: &[&str], files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for directory in directories {
        let mut header = tar::Header::new_gnu();
        header
            .set_path(format!("{directory}/"))
            .expect("directory path");
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        header.set_mode(0o755);
        header.set_mtime(0);
        header.set_cksum();
        builder
            .append(&header, std::io::empty())
            .expect("append a directory");
    }
    for (path, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_path(path).expect("file path");
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();
        builder.append(&header, *data).expect("append a file");
    }
    builder.into_inner().expect("tar bytes")
}

pub(super) fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).expect("gzip the layer");
    encoder.finish().expect("finish the gzip layer")
}
