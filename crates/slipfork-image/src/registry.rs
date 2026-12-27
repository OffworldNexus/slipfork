//! OCI Distribution v2 registry client: auth challenges, tokens, manifests and blobs.

use std::io::{self, Read};
use std::time::Duration;

use base64::Engine as _;

use crate::Architecture;
use crate::credentials::{RegistryCredentials, is_loopback};
use crate::digest;
use crate::error::{Error, Result};
use crate::manifest::{Document, ImageManifest};
use crate::reference::{ImageReference, canonical_host};
use crate::step_log::StepLog;

mod auth;
mod retry;

use auth::{Bearer, Challenge, fetch_token_body, login_probe, may_retry, token_url};
use retry::Failure;

const MANIFEST_ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json";

/// Scheme of the base URLs the composition root injects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RegistryScheme {
    /// Production registries.
    #[default]
    Https,
    /// Loopback reference registries in the lab.
    Http,
}

/// Registry credentials; `Debug` never prints the password.
#[derive(Clone)]
pub enum Credentials {
    /// Public pulls.
    Anonymous,
    /// HTTP basic auth against the token endpoint.
    Basic {
        /// Username.
        username: String,
        /// Password or access token.
        password: String,
    },
}

impl Credentials {
    /// Builds basic-auth credentials.
    #[must_use]
    pub fn basic(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self::Basic {
            username: username.into(),
            password: password.into(),
        }
    }
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Anonymous => f.write_str("Anonymous"),
            Self::Basic { username, .. } => f
                .debug_struct("Basic")
                .field("username", username)
                .field("password", &"[REDACTED]")
                .finish(),
        }
    }
}

impl Credentials {
    fn header(&self) -> Option<String> {
        match self {
            Self::Anonymous => None,
            Self::Basic { username, password } => Some(format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"))
            )),
        }
    }
}

/// The registry's shared timeout and TLS configuration: 15 s connect and 300 s read timeouts,
/// workspace TLS, redirects followed. A fresh agent is built per call — there is no singleton.
/// Registry pulls and `ADD <http(s)://…>` downloads both configure `ureq` this way.
pub(crate) fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(300))
        .build()
}

/// HTTPS client for one injected registry scheme.
pub struct RegistryClient {
    agent: ureq::Agent,
    credentials: RegistryCredentials,
    user_agent: String,
    scheme: RegistryScheme,
}

impl RegistryClient {
    /// Builds the client; no socket opens until a session runs.
    #[must_use]
    pub fn new(credentials: RegistryCredentials, user_agent: impl Into<String>) -> Self {
        Self {
            agent: agent(),
            credentials,
            user_agent: user_agent.into(),
            scheme: RegistryScheme::Https,
        }
    }

    /// Uses `scheme` for every base URL (loopback lab registries speak plain HTTP).
    #[must_use]
    pub fn with_scheme(mut self, scheme: RegistryScheme) -> Self {
        self.scheme = scheme;
        self
    }

    /// Opens a per-reference session that caches the bearer token.
    pub fn session<'a>(&'a self, reference: &'a ImageReference) -> RegistrySession<'a> {
        RegistrySession {
            client: self,
            reference,
            token: None,
            probed: false,
        }
    }

    /// The credentials that apply to `registry`'s host, anonymous when none are stored.
    #[must_use]
    pub fn credentials_for(&self, registry: &str) -> Credentials {
        self.credentials.credentials_for(registry)
    }

    /// Verifies `registry` accepts the injected credentials without pulling an image.
    ///
    /// Discovery is unauthenticated: `200` means the registry serves anonymous reads; a Bearer
    /// challenge mints a token for its `realm` and `service` with **no** scope (ghcr's placeholder
    /// `repository:user/image:pull` is never requested). A refusal is one typed error whose
    /// `next:` names the remedy.
    pub fn login(&self, registry: &str) -> Result<()> {
        let registry = canonical_host(registry);
        if registry.is_empty() {
            return Err(Error::InvalidRegistry { registry });
        }
        let authorization = self.credentials_for(&registry).header();
        let url = format!("{}/v2/", self.base(&registry));
        login_probe(
            &self.agent,
            &self.user_agent,
            &url,
            authorization.as_deref(),
            &registry,
        )
    }

    fn base(&self, registry: &str) -> String {
        let scheme = if self.scheme == RegistryScheme::Http || is_loopback(registry) {
            "http"
        } else {
            "https"
        };
        format!("{scheme}://{registry}")
    }
}

/// One pull against one reference: a bearer token is cached until a challenge asks for another.
pub struct RegistrySession<'a> {
    client: &'a RegistryClient,
    reference: &'a ImageReference,
    token: Option<Bearer>,
    probed: bool,
}

impl RegistrySession<'_> {
    /// Resolves `reference` to the manifest for the injected architecture. The no-reporting entry
    /// point: a retry wait is not printed, so builds call [`manifest_logged`](Self::manifest_logged).
    pub fn manifest(&mut self, architecture: Architecture) -> Result<ResolvedManifest> {
        self.manifest_logged(architecture, &mut StepLog::discard())
    }

    /// As [`manifest`](Self::manifest), reporting every transient retry wait on `log`.
    pub fn manifest_logged(
        &mut self,
        architecture: Architecture,
        log: &mut StepLog<'_>,
    ) -> Result<ResolvedManifest> {
        self.probe(log)?;
        let url = self.manifest_url(self.reference.reference());
        let body = self.document(&url, log)?;
        let computed = digest::sha256(&body);
        if let Some(expected) = self.reference.digest() {
            if expected != computed {
                return Err(mismatch("manifest", expected, &computed));
            }
        }
        match Document::parse(&body, &url)? {
            Document::Manifest(manifest) => Ok(ResolvedManifest {
                digest: computed,
                manifest,
            }),
            Document::Index(index) => {
                let selected =
                    index
                        .select(architecture)
                        .ok_or_else(|| Error::NoMatchingPlatform {
                            wanted: format!("linux/{}", architecture.oci()),
                            available: index.available(),
                        })?;
                self.resolve_child(&selected.digest, log)
            }
        }
    }

    /// Streams one layer blob; the caller verifies the digest as it unpacks. The no-reporting entry
    /// point: a retry wait is not printed, so builds call [`blob_logged`](Self::blob_logged).
    pub fn blob(&mut self, digest: &str) -> Result<Box<dyn Read + Send + Sync + 'static>> {
        self.blob_logged(digest, &mut StepLog::discard())
    }

    /// As [`blob`](Self::blob), reporting every transient retry wait on `log`. Only the request
    /// and its response head are retried: a body that drops while it streams is not resumed here.
    pub fn blob_logged(
        &mut self,
        digest: &str,
        log: &mut StepLog<'_>,
    ) -> Result<Box<dyn Read + Send + Sync + 'static>> {
        self.probe(log)?;
        let url = format!(
            "{}/v2/{}/blobs/{digest}",
            self.client.base(self.reference.registry()),
            self.reference.repository()
        );
        let response = self.exchange(&url, None, log, Ok::<_, io::Error>)?;
        Ok(response.into_reader())
    }

    fn resolve_child(&mut self, digest: &str, log: &mut StepLog<'_>) -> Result<ResolvedManifest> {
        let url = self.manifest_url(digest);
        let body = self.document(&url, log)?;
        let computed = digest::sha256(&body);
        if computed != digest {
            return Err(mismatch("manifest", digest, &computed));
        }
        match Document::parse(&body, &url)? {
            Document::Manifest(manifest) => Ok(ResolvedManifest {
                digest: computed,
                manifest,
            }),
            Document::Index(_) => Err(Error::NestedIndex { url }),
        }
    }

    /// The `/v2/` ping is discovery only: it never mints or caches a token.
    ///
    /// ghcr.io advertises a placeholder scope (`repository:user/image:pull`) that does not name
    /// the requested repository, and its token endpoint answers `403` for it. So the ping is sent
    /// unauthenticated and a `401` means "the endpoint exists and is the registry"; the scoped
    /// manifest challenge mints the pull token on the first real request.
    fn probe(&mut self, log: &mut StepLog<'_>) -> Result<()> {
        if self.probed {
            return Ok(());
        }
        let url = format!("{}/v2/", self.client.base(self.reference.registry()));
        let outcome = retry::run(log, || {
            self.send(&url, None)
                .map_err(|err| retry::exchange_failure(&url, *err))
        });
        match outcome {
            Ok(response) => drop(response),
            Err(Failure::Challenge(_)) => {}
            Err(failure) => return Err(failure.into_error()),
        }
        self.probed = true;
        Ok(())
    }

    fn manifest_url(&self, reference: &str) -> String {
        format!(
            "{}/v2/{}/manifests/{reference}",
            self.client.base(self.reference.registry()),
            self.reference.repository()
        )
    }

    /// Reads a document body and checks `Docker-Content-Digest` when the registry sends one.
    fn document(&mut self, url: &str, log: &mut StepLog<'_>) -> Result<Vec<u8>> {
        let (declared, body) = self.exchange(url, Some(MANIFEST_ACCEPT), log, |response| {
            let declared = response.header("Docker-Content-Digest").map(str::to_owned);
            let mut body = Vec::new();
            response.into_reader().read_to_end(&mut body)?;
            Ok((declared, body))
        })?;
        if let Some(expected) = declared {
            let computed = digest::sha256(&body);
            if expected != computed {
                return Err(mismatch("manifest", &expected, &computed));
            }
        }
        Ok(body)
    }

    /// One authorized `GET`. A transient failure retries the exchange (see [`retry::run`]); `finish`
    /// reads the body inside that retry, so a body dropped mid-read retries with its request. A
    /// `401` re-mints the token once, as before: a second `401` with the same terms is terminal.
    fn exchange<T>(
        &mut self,
        url: &str,
        accept: Option<&str>,
        log: &mut StepLog<'_>,
        finish: impl Fn(ureq::Response) -> io::Result<T>,
    ) -> Result<T> {
        let mut retried = false;
        loop {
            let outcome = retry::run(log, || {
                let response = self
                    .send(url, accept)
                    .map_err(|err| retry::exchange_failure(url, *err))?;
                finish(response).map_err(|err| retry::io_failure(url, err))
            });
            match outcome {
                Ok(value) => return Ok(value),
                Err(Failure::Challenge(header)) => {
                    let header = header.unwrap_or_default();
                    // ghcr advertises a placeholder scope on the `/v2/` ping, so the ping is
                    // never authorized; the scoped manifest challenge mints the pull token.
                    let challenge = Challenge::parse(&header).ok_or(Error::Challenge { header })?;
                    if !may_retry(retried, self.token.as_ref(), &challenge) {
                        return Err(self.unauthorized());
                    }
                    let value = self.fetch_token(&challenge, log)?;
                    self.token = Some(Bearer::minted_for(&challenge, value));
                    retried = true;
                }
                Err(failure) => return Err(failure.into_error()),
            }
        }
    }

    fn send(
        &self,
        url: &str,
        accept: Option<&str>,
    ) -> std::result::Result<ureq::Response, Box<ureq::Error>> {
        let mut request = self
            .client
            .agent
            .get(url)
            .set("User-Agent", &self.client.user_agent);
        if let Some(accept) = accept {
            request = request.set("Accept", accept);
        }
        if let Some(token) = &self.token {
            request = request.set("Authorization", &format!("Bearer {}", token.value));
        }
        request.call().map_err(Box::new)
    }

    fn fetch_token(&self, challenge: &Challenge, log: &mut StepLog<'_>) -> Result<String> {
        let credentials = self.client.credentials_for(self.reference.registry());
        let authorization = credentials.header();
        let url = token_url(challenge);
        retry::run(log, || {
            fetch_token_body(
                &self.client.agent,
                &url,
                &self.client.user_agent,
                authorization.as_deref(),
            )
        })
        .map_err(Failure::into_error)
    }

    fn unauthorized(&self) -> Error {
        Error::Unauthorized {
            registry: self.reference.registry().to_owned(),
            repository: self.reference.repository().to_owned(),
        }
    }
}

/// The per-architecture manifest plus the digest that names its cache subvolume.
#[derive(Debug)]
pub struct ResolvedManifest {
    /// `sha256:<hex>` of the manifest body.
    pub digest: String,
    /// Parsed manifest with the ordered layers.
    pub manifest: ImageManifest,
}

fn mismatch(subject: &str, expected: &str, actual: &str) -> Error {
    Error::DigestMismatch {
        subject: subject.to_owned(),
        expected: expected.to_owned(),
        actual: actual.to_owned(),
    }
}

#[cfg(test)]
mod tests;
