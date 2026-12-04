# Log M3.259

## 2026-12-04T12:52 [conductor]

created (task) Home and README comparison table: add an OrbStack column

## 2026-12-04T12:52 [conductor]

status ready -> active

## 2026-12-04T12:53 [lead]

OrbStack column, verified on OrbStack's own docs (one source per cell):
- Files belong to you (not root): not stated. https://docs.orbstack.dev/faq#orbstack-folder (only 'read-write access to data in containers, images, volumes'); bind-mount ownership not stated at https://docs.orbstack.dev/docker/file-sharing
- DB and bucket boot with the app: partly. https://docs.orbstack.dev/docker/ ('fully compatible with Docker Compose'); Postgres example https://docs.orbstack.dev/docker/domains#ports; no S3 bucket store stated in the sitemap pages
- Fork of the whole stack with data: partly. Volume clone is copy-on-write: https://docs.orbstack.dev/docker/file-sharing#cloning-backup-restore ('Clones are copy-on-write'); machine clone copies data on demand: https://docs.orbstack.dev/machines/ ; no whole-stack fork described
- Two projects, no port fights: partly. Per-container and per-Compose-service domains: https://docs.orbstack.dev/docker/domains ('container-name.orb.local', 'service.project.orb.local'); host-port behaviour not stated: https://docs.orbstack.dev/docker/network#port-forwarding
- No Docker daemon: no. https://docs.orbstack.dev/architecture#docker ('A Docker engine runs alongside Linux machines in the OrbStack VM')
- macOS or Windows laptop: no for Windows, macOS 14+ only. https://docs.orbstack.dev/faq#macos-version ('we only support macOS 14.0 and newer'); https://docs.orbstack.dev/compare/docker-desktop ('Windows support ❌')
- Licence note: https://orbstack.dev/pricing ('Personal, non-commercial use /bin/bash'; 'Business & commercial use  per user per month'); trial https://docs.orbstack.dev/licensing#trial
- Self-claimed figures, not in the table: idle CPU https://docs.orbstack.dev/efficiency ('around 0.1% CPU when idle'); benchmarks dated late August 2023 https://docs.orbstack.dev/benchmarks; comparison page dated January 2025 https://docs.orbstack.dev/compare/docker-desktop
- Open source: no. https://docs.orbstack.dev/faq#open-source ('closed-source product')

## 2026-12-04T12:55 [lead]

status active -> done
