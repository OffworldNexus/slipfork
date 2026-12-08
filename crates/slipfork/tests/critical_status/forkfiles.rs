//! Fixed `Forkfile` fixtures shared by the status lab journeys.

pub(super) const SUITE_FORKFILE: &str = "# forkfile: 0.1\n\
postgres pg {\n  version 18\n  database app_db\n}\n\
valkey cache\n\
s3 uploads {\n  policy public-read\n  cdn assets-cdn\n}\n\
image box from python:3.13-slim {\n\
\x20 service alpha {\n    port 8101\n    route /alpha\n    run: python3 -m http.server 8101\n  }\n\
\x20 service beta {\n    port 8102\n    route /beta\n    run: python3 -m http.server 8102\n  }\n\
}\n";

pub(super) const HOOK_FORKFILE: &str = "# forkfile: 0.1\n\
postgres pg {\n  version 18\n}\n\
valkey cache\n\
s3 uploads {\n  policy public-read\n  cdn assets-cdn\n}\n\
image box from python:3.13-slim {\n  pre-deploy: sh -c 'echo rolling-tail-1; sleep 1.4; echo rolling-tail-2; : 01234567890123456789012345678901234567890123456789'\n  service worker {\n    run: sleep 3600\n  }\n}\n";

pub(super) const FAIL_FORKFILE: &str = "# forkfile: 0.1\n\
image box from python:3.13-slim {\n  pre-deploy: sh -c 'exit 3'\n  service worker {\n    run: sleep 3600\n  }\n}\n";

/// A portless service must survive the 650ms boot window before dying. Its first launch creates
/// `/tmp/once` and exits 7 after 0.8s, so the first `up` boots; the restart reuses the pod rootfs,
/// sees the marker, and dies in milliseconds, keeping the strict failure verdict deterministic.
pub(super) const DEAD_SERVICE_FORKFILE: &str = "# forkfile: 0.1\n\
image box from python:3.13-slim {\n\
\x20 service web {\n    run: sh -c 'if [ -e /tmp/once ]; then exit 7; fi; touch /tmp/once; sleep 0.8; exit 7'\n  }\n\
}\n";

/// One routed HTTP service, so a moved checkout's URL can be proven through the real ingress.
pub(super) const MOVED_FORKFILE: &str = "# forkfile: 0.1\n\
image box from python:3.13-slim {\n\
\x20 service web {\n    port 8101\n    route /\n    run: python3 -m http.server 8101\n  }\n}\n";

pub(super) const ONE_SERVICE: &str = "# forkfile: 0.1\n\
postgres pg {\n  version 18\n}\n\
valkey cache\n\
s3 uploads {\n  policy public-read\n  cdn assets-cdn\n}\n\
image box from python:3.13-slim {\n\
\x20 service alpha {\n    port 8101\n    route /alpha\n    run: python3 -m http.server 8101\n  }\n\
}\n";

pub(super) const BUILD_FORKFILE: &str = "# forkfile: 0.1\n\
image web . {\n  dockerfile Dockerfile\n\
\x20 service api {\n    port 8103\n    run: python3 -m http.server 8103\n  }\n}\n";

pub(super) const FAIL_SERVICE_FORKFILE: &str = "# forkfile: 0.1\n\
image box from python:3.13-slim {\n\
\x20 service web {\n    port 8104\n    run: sh -c 'echo starting web; echo boom: missing DATABASE_URL >&2; exit 7'\n  }\n}\n";

pub(super) const BRAILLE: &str = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏";
