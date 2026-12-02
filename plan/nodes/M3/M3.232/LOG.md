# Log M3.232

## 2026-12-03T00:07 [conductor]

created (task) Packages: opensuse/tumbleweed leg can't refresh repo-oss, crun missing

## 2026-12-03T00:07 [conductor]

status ready -> active

## 2026-12-03 [lead]

evidence: `zypper refresh` in opensuse/tumbleweed failed once on the runner (`Failed to retrieve new repository metadata`: `…-appdata.xml.gz` listed in repomd.xml but missing on the mirror that download.opensuse.org redirected to); zypper skipped repo-oss (exit 4) and install then reported `nothing provides 'crun'` (failing run 46990386953). Probe run 46992019215 on `ci/m3232-tumbleweed` showed both download.opensuse.org and cdn.opensuse.org 302ing to mirrors, with 3/3 refreshes exiting 0 and `crun` resolving, so the failure is intermittent mirror staleness. Fix: bounded 5-attempt refresh loop with backoff in the opensuse recipe (`.github/workflows/packages.yml`).

## 2026-12-03T00:11 [lead]

status active -> done
