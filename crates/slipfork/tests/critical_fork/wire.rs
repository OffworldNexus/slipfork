//! Wire helpers: hex, the AWS-style signed ingress request, and the demo's expected file list.

use super::*;

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC key");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// Signs one request exactly like an AWS SDK: header auth over the given payload digest.
pub(super) fn signed_headers(
    method: &str,
    path: &str,
    host: &str,
    payload: &str,
) -> Vec<(&'static str, String)> {
    let headers =
        format!("host:{host}\nx-amz-content-sha256:{payload}\nx-amz-date:{S3_AMZ_DATE}\n");
    let signed = "host;x-amz-content-sha256;x-amz-date";
    let canonical = format!("{method}\n{path}\n\n{headers}\n{signed}\n{payload}");
    let scope = format!("{S3_DATE}/{S3_REGION}/s3/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{S3_AMZ_DATE}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let key = hmac(
        &hmac(
            &hmac(
                &hmac(format!("AWS4{S3_SECRET}").as_bytes(), S3_DATE),
                S3_REGION,
            ),
            "s3",
        ),
        "aws4_request",
    );
    let signature = hex(&hmac(&key, &to_sign));
    vec![
        ("x-amz-date", S3_AMZ_DATE.to_owned()),
        ("x-amz-content-sha256", payload.to_owned()),
        (
            "Authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={S3_ACCESS}/{scope}, SignedHeaders={signed}, Signature={signature}"
            ),
        ),
    ]
}

/// Asserts a `200` plus the expected body text from one ingress exchange.
pub(super) fn assert_object(response: &str, body: &str) {
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "expected `200 OK` carrying `{body}`: {response}"
    );
    assert!(response.contains(body), "expected `{body}`: {response}");
}

pub(super) fn demo_files() -> &'static [&'static str] {
    &[
        "Forkfile",
        ".gitignore",
        "README.md",
        "api/.dockerignore",
        "api/Dockerfile",
        "api/pyproject.toml",
        "api/uv.lock",
        "api/app/__init__.py",
        "api/app/db.py",
        "api/app/mail.py",
        "api/app/main.py",
        "api/app/migrate.py",
        "api/app/s3.py",
        "api/app/worker.py",
        "api/app/world.py",
        "front/.dockerignore",
        "front/Dockerfile",
        "front/package.json",
        "front/pnpm-lock.yaml",
        "front/pnpm-workspace.yaml",
        "front/svelte.config.js",
        "front/vite.config.ts",
        "front/src/app.html",
        "front/src/routes/+layout.server.ts",
        "front/src/routes/+page.svelte",
    ]
}
